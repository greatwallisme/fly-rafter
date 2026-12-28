//! The SQL text of the SQLite session store, embedded verbatim from
//! `resources/sql/` (dsh `session-persistence-sqlite` schema v3 and its
//! store, derived, cold, and upgrade statements).

/// `resources/sql/cold/archive-by-session.sql`.
pub const SQL_COLD_ARCHIVE_BY_SESSION: &str =
    include_str!("../../resources/sql/cold/archive-by-session.sql");

/// `resources/sql/cold/candidates.sql`.
pub const SQL_COLD_CANDIDATES: &str = include_str!("../../resources/sql/cold/candidates.sql");

/// `resources/sql/cold/evict.sql`.
pub const SQL_COLD_EVICT: &str = include_str!("../../resources/sql/cold/evict.sql");

/// `resources/sql/cold/forget.sql`.
pub const SQL_COLD_FORGET: &str = include_str!("../../resources/sql/cold/forget.sql");

/// `resources/sql/cold/record.sql`.
pub const SQL_COLD_RECORD: &str = include_str!("../../resources/sql/cold/record.sql");

/// `resources/sql/cold/restore.sql`.
pub const SQL_COLD_RESTORE: &str = include_str!("../../resources/sql/cold/restore.sql");

/// `resources/sql/cold/touch.sql`.
pub const SQL_COLD_TOUCH: &str = include_str!("../../resources/sql/cold/touch.sql");

/// `resources/sql/derived/advance-cursor.sql`.
pub const SQL_DERIVED_ADVANCE_CURSOR: &str =
    include_str!("../../resources/sql/derived/advance-cursor.sql");

/// `resources/sql/derived/create-registry.sql`.
pub const SQL_DERIVED_CREATE_REGISTRY: &str =
    include_str!("../../resources/sql/derived/create-registry.sql");

/// `resources/sql/derived/events-after.sql`.
pub const SQL_DERIVED_EVENTS_AFTER: &str =
    include_str!("../../resources/sql/derived/events-after.sql");

/// `resources/sql/derived/mark-unmaintained-behind.sql`.
pub const SQL_DERIVED_MARK_UNMAINTAINED_BEHIND: &str =
    include_str!("../../resources/sql/derived/mark-unmaintained-behind.sql");

/// `resources/sql/derived/record-derivation.sql`.
pub const SQL_DERIVED_RECORD_DERIVATION: &str =
    include_str!("../../resources/sql/derived/record-derivation.sql");

/// `resources/sql/derived/registered-versions.sql`.
pub const SQL_DERIVED_REGISTERED_VERSIONS: &str =
    include_str!("../../resources/sql/derived/registered-versions.sql");

/// `resources/sql/derived/session-tools.sql`.
pub const SQL_DERIVED_SESSION_TOOLS: &str =
    include_str!("../../resources/sql/derived/session-tools.sql");

/// `resources/sql/derived/tables-behind.sql`.
pub const SQL_DERIVED_TABLES_BEHIND: &str =
    include_str!("../../resources/sql/derived/tables-behind.sql");

/// `resources/sql/schema/v1.sql`.
pub const SQL_SCHEMA_V1: &str = include_str!("../../resources/sql/schema/v1.sql");

/// `resources/sql/schema/v2.sql`.
pub const SQL_SCHEMA_V2: &str = include_str!("../../resources/sql/schema/v2.sql");

/// `resources/sql/schema/v3.sql`.
pub const SQL_SCHEMA_V3: &str = include_str!("../../resources/sql/schema/v3.sql");

/// `resources/sql/store/analyze.sql`.
pub const SQL_STORE_ANALYZE: &str = include_str!("../../resources/sql/store/analyze.sql");

/// `resources/sql/store/any-event.sql`.
pub const SQL_STORE_ANY_EVENT: &str = include_str!("../../resources/sql/store/any-event.sql");

/// `resources/sql/store/checkpoint.sql`.
pub const SQL_STORE_CHECKPOINT: &str = include_str!("../../resources/sql/store/checkpoint.sql");

/// `resources/sql/store/events-in-range.sql`.
pub const SQL_STORE_EVENTS_IN_RANGE: &str =
    include_str!("../../resources/sql/store/events-in-range.sql");

/// `resources/sql/store/fork-attachment.sql`.
pub const SQL_STORE_FORK_ATTACHMENT: &str =
    include_str!("../../resources/sql/store/fork-attachment.sql");

/// `resources/sql/store/has-statistics.sql`.
pub const SQL_STORE_HAS_STATISTICS: &str =
    include_str!("../../resources/sql/store/has-statistics.sql");

/// `resources/sql/store/insert-event.sql`.
pub const SQL_STORE_INSERT_EVENT: &str = include_str!("../../resources/sql/store/insert-event.sql");

/// `resources/sql/store/insert-segment.sql`.
pub const SQL_STORE_INSERT_SEGMENT: &str =
    include_str!("../../resources/sql/store/insert-segment.sql");

/// `resources/sql/store/insert-session.sql`.
pub const SQL_STORE_INSERT_SESSION: &str =
    include_str!("../../resources/sql/store/insert-session.sql");

/// `resources/sql/store/object-names.sql`.
pub const SQL_STORE_OBJECT_NAMES: &str = include_str!("../../resources/sql/store/object-names.sql");

/// `resources/sql/store/reoptimize.sql`.
pub const SQL_STORE_REOPTIMIZE: &str = include_str!("../../resources/sql/store/reoptimize.sql");

/// `resources/sql/store/segment-ancestors.sql`.
pub const SQL_STORE_SEGMENT_ANCESTORS: &str =
    include_str!("../../resources/sql/store/segment-ancestors.sql");

/// `resources/sql/store/segment-by-id.sql`.
pub const SQL_STORE_SEGMENT_BY_ID: &str =
    include_str!("../../resources/sql/store/segment-by-id.sql");

/// `resources/sql/store/session-by-id.sql`.
pub const SQL_STORE_SESSION_BY_ID: &str =
    include_str!("../../resources/sql/store/session-by-id.sql");

/// `resources/sql/store/sessions.sql`.
pub const SQL_STORE_SESSIONS: &str = include_str!("../../resources/sql/store/sessions.sql");

/// `resources/sql/store/table-names.sql`.
pub const SQL_STORE_TABLE_NAMES: &str = include_str!("../../resources/sql/store/table-names.sql");

/// `resources/sql/store/vacuum.sql`.
pub const SQL_STORE_VACUUM: &str = include_str!("../../resources/sql/store/vacuum.sql");

/// `resources/sql/upgrade/1-to-2/create-frames-set-aside.sql`.
pub const SQL_UPGRADE_1_TO_2_CREATE_FRAMES_SET_ASIDE: &str =
    include_str!("../../resources/sql/upgrade/1-to-2/create-frames-set-aside.sql");

/// `resources/sql/upgrade/1-to-2/drop-v1-tables.sql`.
pub const SQL_UPGRADE_1_TO_2_DROP_V1_TABLES: &str =
    include_str!("../../resources/sql/upgrade/1-to-2/drop-v1-tables.sql");

/// `resources/sql/upgrade/1-to-2/frames-by-segment.sql`.
pub const SQL_UPGRADE_1_TO_2_FRAMES_BY_SEGMENT: &str =
    include_str!("../../resources/sql/upgrade/1-to-2/frames-by-segment.sql");

/// `resources/sql/upgrade/1-to-2/insert-event.sql`.
pub const SQL_UPGRADE_1_TO_2_INSERT_EVENT: &str =
    include_str!("../../resources/sql/upgrade/1-to-2/insert-event.sql");

/// `resources/sql/upgrade/1-to-2/insert-segment.sql`.
pub const SQL_UPGRADE_1_TO_2_INSERT_SEGMENT: &str =
    include_str!("../../resources/sql/upgrade/1-to-2/insert-segment.sql");

/// `resources/sql/upgrade/1-to-2/insert-sessions.sql`.
pub const SQL_UPGRADE_1_TO_2_INSERT_SESSIONS: &str =
    include_str!("../../resources/sql/upgrade/1-to-2/insert-sessions.sql");

/// `resources/sql/upgrade/1-to-2/orphan-frames.sql`.
pub const SQL_UPGRADE_1_TO_2_ORPHAN_FRAMES: &str =
    include_str!("../../resources/sql/upgrade/1-to-2/orphan-frames.sql");

/// `resources/sql/upgrade/1-to-2/retire-v1-objects.sql`.
pub const SQL_UPGRADE_1_TO_2_RETIRE_V1_OBJECTS: &str =
    include_str!("../../resources/sql/upgrade/1-to-2/retire-v1-objects.sql");

/// `resources/sql/upgrade/1-to-2/segments-parents-first.sql`.
pub const SQL_UPGRADE_1_TO_2_SEGMENTS_PARENTS_FIRST: &str =
    include_str!("../../resources/sql/upgrade/1-to-2/segments-parents-first.sql");

/// `resources/sql/upgrade/1-to-2/set-aside-frames.sql`.
pub const SQL_UPGRADE_1_TO_2_SET_ASIDE_FRAMES: &str =
    include_str!("../../resources/sql/upgrade/1-to-2/set-aside-frames.sql");

/// `resources/sql/upgrade/1-to-2/table-names.sql`.
pub const SQL_UPGRADE_1_TO_2_TABLE_NAMES: &str =
    include_str!("../../resources/sql/upgrade/1-to-2/table-names.sql");

/// `resources/sql/upgrade/2-to-3/add-cold-storage.sql`.
pub const SQL_UPGRADE_2_TO_3_ADD_COLD_STORAGE: &str =
    include_str!("../../resources/sql/upgrade/2-to-3/add-cold-storage.sql");

/// `resources/sql/upgrade/2-to-3/table-names.sql`.
pub const SQL_UPGRADE_2_TO_3_TABLE_NAMES: &str =
    include_str!("../../resources/sql/upgrade/2-to-3/table-names.sql");
