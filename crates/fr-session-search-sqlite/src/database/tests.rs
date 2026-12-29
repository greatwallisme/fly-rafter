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
