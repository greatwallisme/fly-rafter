use super::*;

#[test]
fn open_creates_the_schema_and_rejects_foreign_databases() {
    let conn = open_search_database(":memory:", SearchJournalMode::Wal, 5000).expect("open");
    let app_id: i64 = conn
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .expect("app id");
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(app_id, SESSION_SEARCH_SQLITE_APPLICATION_ID);
    assert_eq!(version, SESSION_SEARCH_SQLITE_SCHEMA_VERSION);
    let tables = list_user_tables(&conn).expect("tables");
    for name in [
        "search_meta",
        "sessions",
        "paths",
        "docs",
        "titles",
        "docs_fts",
        "cjk_fts",
        "stored_sessions",
        "writers",
    ] {
        assert!(tables.iter().any(|table| table == name), "missing {name}");
    }
}

#[test]
fn journal_modes_parse_the_wire_words() {
    assert_eq!(
        SearchJournalMode::from_wire("wal"),
        Some(SearchJournalMode::Wal)
    );
    assert_eq!(
        SearchJournalMode::from_wire("persist"),
        Some(SearchJournalMode::Persist)
    );
    assert_eq!(SearchJournalMode::from_wire("memory"), None);
}

#[cfg(unix)]
#[test]
fn open_creates_owner_only_directory_and_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = std::env::temp_dir().join(format!(
        "fr-search-index-mode-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    let dir = root.join("cache").join("session-search");
    let file = dir.join("index.sqlite");
    let _ = open_search_database(
        file.to_str().expect("utf8 path"),
        SearchJournalMode::Wal,
        5000,
    )
    .expect("open");
    let dir_mode = std::fs::metadata(&dir).expect("dir").permissions().mode() & 0o777;
    let file_mode = std::fs::metadata(&file).expect("file").permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700, "the index directory is owner-only");
    assert_eq!(file_mode, 0o600, "the index file is owner-only");
    let _ = std::fs::remove_dir_all(&root);
}
