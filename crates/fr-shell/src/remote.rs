// Rust guideline compliant 2026-12-19
//! The remote subprocess bridge for the `execution-backend: ssh` fr-shell
//! row.
//!
//! It covers executor spawns, observed output mirrors and bounded control
//! wait over the granted `'subprocess-ssh'` provider face (PRD 19.2 entry
//! 141).

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::time::Duration;

use serde_json::{Value, json};

use crate::subprocess::{
    ManagedProcess, Outcome, OutputMode, OutputRead, OutputSource, SpawnSpec, StdinMode,
};
use fr_wire::services::subprocess_ssh as face;

/// One synchronous cross-plugin call into the remote subprocess provider.
pub trait RemoteSubprocess: Send + Sync {
    /// Calls one `'subprocess-ssh'` method with a JSON payload.
    ///
    /// # Errors
    ///
    /// Returns the provider/transport failure text.
    fn call(&self, method: u32, payload: &Value) -> Result<Value, String>;
}

#[derive(Debug, Default)]
struct MirrorState {
    tail: Vec<u8>,
    total: u64,
    base: u64,
    spill_path: Option<String>,
    sealed: bool,
}

/// One provider read reply, including the raw tail when the provider
/// supplies it (byte offsets stay exact across invalid UTF-8).
#[derive(Debug, serde::Deserialize)]
struct MirrorRead {
    text: String,
    next_offset: u64,
    #[serde(default)]
    lossy: bool,
    #[serde(default)]
    spill_path: Option<String>,
    #[serde(default)]
    tail_base64: Option<String>,
    #[serde(default)]
    tail_base: Option<u64>,
}

/// A bounded local mirror of the remote collected output (snapshot
/// coordinates preserved: absolute total bytes and tail base).
#[derive(Debug)]
struct RemoteOutput {
    state: Mutex<MirrorState>,
}

impl RemoteOutput {
    fn new() -> Self {
        Self {
            state: Mutex::new(MirrorState::default()),
        }
    }

    fn update(&self, read: &MirrorRead) {
        let fallback = || {
            (
                read.text.as_bytes().to_vec(),
                read.next_offset.saturating_sub(read.text.len() as u64),
            )
        };
        let (tail, base) = match (&read.tail_base64, read.tail_base) {
            (Some(encoded), Some(base)) => fr_wire::base64::decode_base64(encoded)
                .map_or_else(|_| fallback(), |bytes| (bytes, base)),
            _ if read.lossy => (read.text.as_bytes().to_vec(), 0),
            _ => fallback(),
        };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.tail = tail;
        state.total = read.next_offset;
        state.base = base.min(state.total);
        state.spill_path.clone_from(&read.spill_path);
    }

    fn seal(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sealed = true;
    }
}

impl OutputSource for RemoteOutput {
    fn read_from(&self, from: u64) -> OutputRead {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if from < state.base {
            return OutputRead {
                text: String::from_utf8_lossy(&state.tail).into_owned(),
                next_offset: state.total,
                lossy: true,
                spill_path: state.spill_path.clone(),
            };
        }
        let skip = usize::try_from(from - state.base).unwrap_or(usize::MAX);
        let slice = if skip >= state.tail.len() {
            &[][..]
        } else {
            &state.tail[skip..]
        };
        OutputRead {
            text: String::from_utf8_lossy(slice).into_owned(),
            next_offset: state.total,
            lossy: false,
            spill_path: state.spill_path.clone(),
        }
    }
}

/// One remote process handle: a monitor thread polls the provider's
/// bounded wait slices while mirroring the collected streams.
struct RemoteProcess {
    state: Mutex<Option<Result<Outcome, String>>>,
    ready: Condvar,
    termination_started: Mutex<bool>,
    handle: String,
    requester: Arc<dyn RemoteSubprocess>,
}

impl std::fmt::Debug for RemoteProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteProcess")
            .field("handle", &self.handle)
            .finish_non_exhaustive()
    }
}

impl ManagedProcess for RemoteProcess {
    fn done(&self) -> Result<Outcome, String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(result) = state.as_ref() {
                return result.clone();
            }
            let (next, _timeout) = self
                .ready
                .wait_timeout(state, Duration::from_millis(50))
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
        }
    }

    fn terminate(&self) {
        let mut started = self
            .termination_started
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *started {
            return;
        }
        *started = true;
        drop(started);
        let requester = Arc::clone(&self.requester);
        let handle = self.handle.clone();
        let _ignored = std::thread::Builder::new()
            .name("fr-shell-remote-terminate".to_owned())
            .spawn(move || {
                let _ = requester.call(face::METHOD_TERMINATE, &json!({ "handle": handle }));
            });
    }
}

fn output_payload(mode: &OutputMode) -> Value {
    match mode {
        OutputMode::Inherit | OutputMode::Pipe => json!("inherit"),
        OutputMode::Collect(collect) => {
            let mut object = json!({ "max_bytes": collect.max_bytes });
            if let Some(spill) = &collect.spill {
                object["spill"] = json!({ "max_bytes": spill.max_bytes });
            }
            object
        }
    }
}

fn stdin_payload(mode: &StdinMode) -> Value {
    match mode {
        StdinMode::Ignore => json!("ignore"),
        StdinMode::Data(data) => json!({ "data": data }),
        StdinMode::Stream => json!({ "stream": true }),
    }
}

/// The managed handle plus the two observed output mirrors returned by
/// [`spawn_remote`].
pub type RemoteSpawn = (
    Arc<dyn ManagedProcess>,
    Arc<dyn OutputSource>,
    Arc<dyn OutputSource>,
);

fn terminate_and_dispose(requester: &Arc<dyn RemoteSubprocess>, handle: &str) {
    let _ignored = requester.call(face::METHOD_TERMINATE, &json!({ "handle": handle }));
    let _ignored = requester.call(face::METHOD_DISPOSE, &json!({ "handle": handle }));
}

/// Spawns one remote process through the provider, returning its managed
/// handle and observed stdio mirrors.
///
/// # Errors
///
/// Returns the provider's spawn refusal text.
pub fn spawn_remote(
    requester: Arc<dyn RemoteSubprocess>,
    spec: &SpawnSpec,
) -> Result<RemoteSpawn, String> {
    let env: Option<HashMap<String, Option<String>>> = spec.env.clone();
    let payload = json!({
        "argv": spec.argv,
        "cwd": spec.cwd,
        "stdio": {
            "stdin": stdin_payload(&spec.stdio.stdin),
            "stdout": output_payload(&spec.stdio.stdout),
            "stderr": output_payload(&spec.stdio.stderr),
        },
        "grace_ms": spec.grace_ms,
        "env": env,
    });
    let reply = requester.call(face::METHOD_SPAWN, &payload)?;
    let handle = reply
        .get("handle")
        .and_then(Value::as_str)
        .ok_or_else(|| "subprocess-ssh spawn reply requires handle".to_owned())?
        .to_owned();
    let stdout = Arc::new(RemoteOutput::new());
    let stderr = Arc::new(RemoteOutput::new());
    let process = Arc::new(RemoteProcess {
        state: Mutex::new(None),
        ready: Condvar::new(),
        termination_started: Mutex::new(false),
        handle: handle.clone(),
        requester: Arc::clone(&requester),
    });
    let (sender, receiver) = mpsc::channel::<()>();
    let monitor_process = Arc::clone(&process);
    let monitor_stdout = Arc::clone(&stdout);
    let monitor_stderr = Arc::clone(&stderr);
    let monitor_handle = handle.clone();
    let cleanup_requester = Arc::clone(&requester);
    let cleanup_handle = handle;
    let spawn = std::thread::Builder::new()
        .name("fr-shell-remote-monitor".to_owned())
        .spawn(move || {
            let poll_outputs = |stdout: &RemoteOutput, stderr: &RemoteOutput| {
                for (name, output) in [("stdout", stdout), ("stderr", stderr)] {
                    if let Ok(reply) = requester.call(
                        face::METHOD_READ,
                        &json!({
                            "handle": monitor_handle,
                            "stream": name,
                            "from": 0,
                            "raw": true,
                        }),
                    ) && let Ok(read) = serde_json::from_value::<MirrorRead>(reply)
                    {
                        output.update(&read);
                    }
                }
            };
            let result = loop {
                poll_outputs(&monitor_stdout, &monitor_stderr);
                let wait = requester.call(
                    face::METHOD_WAIT,
                    &json!({ "handle": monitor_handle, "timeout_ms": 20.0 }),
                );
                match wait {
                    Ok(reply) => {
                        if reply.get("settled").and_then(Value::as_bool) == Some(true) {
                            poll_outputs(&monitor_stdout, &monitor_stderr);
                            let outcome = Outcome {
                                exit_code: reply
                                    .get("exit_code")
                                    .and_then(Value::as_i64)
                                    .and_then(|code| i32::try_from(code).ok()),
                                signal: reply
                                    .get("signal")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                            };
                            break Ok(outcome);
                        }
                    }
                    Err(error) => break Err(error),
                }
            };
            monitor_stdout.seal();
            monitor_stderr.seal();
            {
                let mut state = monitor_process
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                *state = Some(result);
            }
            monitor_process.ready.notify_all();
            let _ignored = sender.send(());
        });
    if let Err(error) = spawn {
        terminate_and_dispose(&cleanup_requester, &cleanup_handle);
        return Err(format!(
            "remote subprocess monitor thread spawn failed: {error}"
        ));
    }
    drop(receiver);
    Ok((process, stdout, stderr))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_wire::base64::encode_base64;

    #[test]
    fn mirror_preserves_byte_offsets_across_invalid_utf8() {
        let output = RemoteOutput::new();
        let raw = vec![0xff_u8, 0xfe, 0x41];
        output.update(&MirrorRead {
            text: String::from_utf8_lossy(&raw).into_owned(),
            next_offset: raw.len() as u64,
            lossy: false,
            spill_path: None,
            tail_base64: Some(encode_base64(&raw)),
            tail_base: Some(0),
        });
        let full = output.read_from(0);
        assert_eq!(full.text, String::from_utf8_lossy(&raw));
        assert_eq!(full.next_offset, raw.len() as u64);
        assert!(!full.lossy);
        let at_end = output.read_from(raw.len() as u64);
        assert_eq!(at_end.text, "");
        assert_eq!(at_end.next_offset, raw.len() as u64);

        // A tail whose base slid forward reports the dropped prefix lossily.
        output.update(&MirrorRead {
            text: "A".to_owned(),
            next_offset: 5,
            lossy: false,
            spill_path: None,
            tail_base64: Some(encode_base64(b"A")),
            tail_base: Some(4),
        });
        let lossy = output.read_from(0);
        assert_eq!(lossy.text, "A");
        assert!(lossy.lossy);
        assert_eq!(lossy.next_offset, 5);
    }
}
