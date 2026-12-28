//! `fr sessions export` / `fr sessions import` CLI: canonical JSONL export
//! and import over the real host binary, with the source file retained.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use fr_session::EventVocabulary;
use fr_session_data::{SessionDataCreateOptions, SessionDataService};
use fr_session_data_persisted::PersistedSessionDataService;
use fr_wire::content::RawObject;
use fr_wire::event::{
    SessionEvent, SessionEventData, SessionHeader, TurnEndData, TurnEndReason, TurnEndReasonKind,
    TurnStartData,
};
use fr_wire::ids::{SessionId, SessionSeq};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "fr-sessions-cli-{tag}-{nanos}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fr_binary() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/fr");
    assert!(
        path.exists(),
        "the fr binary is missing; run `cargo build --workspace` first"
    );
    path
}

fn header(id: &str) -> SessionHeader {
    SessionHeader {
        version: 4,
        id: SessionId::new(id),
        created_at: 1_000,
        cwd: Some("/workspace".to_owned()),
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: None,
    }
}

fn turn_start(seq: u64) -> SessionEvent {
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: 1_000 + i64::try_from(seq).expect("seq fits i64"),
        data: SessionEventData::TurnStart(TurnStartData {
            turn: 1,
            extra: RawObject::new(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

fn turn_end(seq: u64) -> SessionEvent {
    SessionEvent {
        seq: SessionSeq::new(seq).expect("seq"),
        time: 1_000 + i64::try_from(seq).expect("seq fits i64"),
        data: SessionEventData::TurnEnd(TurnEndData {
            turn: 1,
            reason: TurnEndReason::Known(TurnEndReasonKind::Completed),
            extra: RawObject::new(),
        }),
        ignorable: None,
        surface_op: None,
        source_event_seqs: None,
    }
}

fn seed_session(root: &Path, id: &str) {
    let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| 1_000);
    let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_| {});
    let service = PersistedSessionDataService::new(root, EventVocabulary::core(), clock, warn)
        .expect("provider");
    let mut data = service
        .create(
            header(id),
            SessionDataCreateOptions {
                seed: vec![turn_start(0), turn_end(1)],
                inherited_event_count: 0,
                parent_source: None,
            },
        )
        .expect("create");
    data.flush().expect("flush");
    data.close().expect("close");
}

#[test]
fn sessions_export_and_import_round_trip_and_retain_the_source() {
    let source_root = TempDir::new("source");
    seed_session(source_root.path(), "cli-session");
    let output = Command::new(fr_binary())
        .args(["sessions", "export", "cli-session"])
        .env("FR_SESSIONS_ROOT", source_root.path())
        .output()
        .expect("run fr sessions export");
    assert!(
        output.status.success(),
        "export failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let exported = String::from_utf8(output.stdout).expect("utf-8 export");
    assert!(exported.contains("\"id\":\"cli-session\""), "{exported}");
    assert!(exported.contains("\"turn/start\""), "{exported}");

    let file = source_root.path().join("exported.jsonl");
    std::fs::write(&file, exported.as_bytes()).expect("write export file");
    let target_root = TempDir::new("target");
    let output = Command::new(fr_binary())
        .args(["sessions", "import", file.to_str().expect("path")])
        .env("FR_SESSIONS_ROOT", target_root.path())
        .output()
        .expect("run fr sessions import");
    assert!(
        output.status.success(),
        "import failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let imported = String::from_utf8(output.stdout).expect("utf-8 import");
    assert_eq!(imported.trim(), "cli-session");
    // The source file is retained.
    assert!(file.exists(), "the import source file must be retained");
    // The imported session exports back to the same canonical text.
    let output = Command::new(fr_binary())
        .args(["sessions", "export", "cli-session"])
        .env("FR_SESSIONS_ROOT", target_root.path())
        .output()
        .expect("re-export");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8"),
        exported,
        "export -> import -> export is byte-identical"
    );
}

#[test]
fn sessions_export_of_an_absent_session_fails() {
    let root = TempDir::new("absent");
    let output = Command::new(fr_binary())
        .args(["sessions", "export", "missing"])
        .env("FR_SESSIONS_ROOT", root.path())
        .output()
        .expect("run fr sessions export");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not found"), "{stderr}");
}
