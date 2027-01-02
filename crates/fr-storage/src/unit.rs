//! One opened JSON unit.
//!
//! `single` layout is one document at `<root>/<name>.json` (the dsh
//! `storage-json` `single-unit.ts`); `per-record` layout is a directory
//! with one version-stamped document per record at
//! `<root>/<name>/<table>/<key>.json` plus `global.json` (the dsh
//! `per-record-unit.ts`).
//!
//! The single unit's in-memory state is authoritative; every write
//! primitive mutates it and republishes the whole file atomically. The
//! per-record unit is stateless: the directory is the medium, the domain
//! layer owns the live memory, and each write is one durable file
//! operation. Write ordering belongs to the caller (the domain layer's
//! write chain) in both layouts.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use serde_json::{Map, Value};

use crate::atomic::write_atomic;
use crate::error::{FrStorageError, FrStorageErrorCode};
use crate::format::{UnitState, key_is_safe, parse_record, serialize, serialize_record};

/// The medium layout of one unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// One whole-unit document at `<root>/<name>.json`.
    #[default]
    Single,
    /// One document per record under `<root>/<name>/<table>/<key>.json`.
    PerRecord,
}

impl Layout {
    /// Parses the wire spelling (`single` / `per-record`).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "single" => Some(Self::Single),
            "per-record" => Some(Self::PerRecord),
            _ => None,
        }
    }

    /// The wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::PerRecord => "per-record",
        }
    }
}

/// Static identity and shape of one unit (the dsh `KvUnitDescriptor`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitDescriptor {
    /// Unit name; must match the unit name pattern (also the file segment).
    pub name: String,
    /// Unit format version; stamped on the medium at first materialization.
    pub version: u32,
    /// Declared table names.
    pub tables: Vec<String>,
    /// Whether this unit carries the global singleton slot.
    pub has_global: bool,
    /// The medium layout.
    pub layout: Layout,
    /// Predecessor versions the per-record reader also accepts.
    pub compatible_versions: Vec<u32>,
}

/// The backend face of one opened unit: snapshot reads plus per-record
/// durable writes over one JSON document.
#[derive(Debug)]
pub struct SingleJsonUnit {
    descriptor: UnitDescriptor,
    path: PathBuf,
    /// Authoritative in-memory state behind a mutex.
    state: Mutex<UnitState>,
    /// Closure stamp; every call after it rejects with `closed`.
    closed: std::sync::atomic::AtomicBool,
}

impl SingleJsonUnit {
    /// Opens (loads or lazily creates) one unit under `root`:
    /// `<root>/<name>.json`. A missing file reads as an empty unit whose
    /// materialization defers to the first write.
    ///
    /// # Errors
    ///
    /// Propagates read errors other than the missing file and any parse
    /// rejection (`malformed-medium`/`version-mismatch`).
    pub fn open(descriptor: UnitDescriptor, root: &Path) -> Result<Self, FrStorageError> {
        let path = root.join(format!("{}.json", descriptor.name));
        let text = match fr_fs_util::read_to_string_bounded(
            &path,
            fr_fs_util::CONFIG_LIMIT,
            "storage unit read",
        ) {
            Ok(text) => Some(text),
            Err(error) if error.is_not_found() => None,
            Err(error) => {
                return Err(FrStorageError::malformed_medium(format!(
                    "unit '{}': read failed: {error}",
                    descriptor.name
                )));
            }
        };
        let state = match text {
            None => UnitState {
                version: descriptor.version,
                global: None,
                tables: descriptor
                    .tables
                    .iter()
                    .cloned()
                    .map(|table| (table, Map::new()))
                    .collect(),
            },
            Some(ref text) => crate::format::parse_compatible(
                text,
                &descriptor.name,
                descriptor.version,
                &descriptor.compatible_versions,
                &descriptor.tables,
            )?,
        };
        Ok(Self {
            descriptor,
            path,
            state: Mutex::new(state),
            closed: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Reads the full current snapshot.
    ///
    /// # Errors
    ///
    /// Rejects a closed unit with `closed`.
    pub fn load_all(&self) -> Result<(Map<String, Value>, Option<Value>), FrStorageError> {
        let state = self.guard()?;
        let tables = state
            .tables
            .iter()
            .map(|(table, records)| (table.clone(), Value::Object(records.clone())))
            .collect();
        Ok((tables, state.global.clone()))
    }

    /// Upserts one record durably (overwrite semantics).
    ///
    /// # Errors
    ///
    /// Rejects a closed unit and an undeclared table; a failed publish
    /// rolls the memory change back before propagating.
    pub fn put_record(&self, table: &str, key: &str, value: Value) -> Result<(), FrStorageError> {
        let (previous, body) = {
            let mut state = self.guard()?;
            let previous = {
                let records = self.records(&mut state, table)?;
                records.insert(key.to_owned(), value)
            };
            let body = serialize(&self.descriptor.name, &state);
            drop(state);
            (previous, body)
        };
        if let Err(error) = self.publish(&body) {
            self.rollback_put(table, key, previous)?;
            return Err(error);
        }
        Ok(())
    }

    /// Rolls one failed put back under a fresh state lock.
    fn rollback_put(
        &self,
        table: &str,
        key: &str,
        previous: Option<Value>,
    ) -> Result<(), FrStorageError> {
        let mut state = self.guard()?;
        {
            let records = self.records(&mut state, table)?;
            match previous {
                Some(previous) => {
                    records.insert(key.to_owned(), previous);
                }
                None => {
                    records.remove(key);
                }
            }
        }
        drop(state);
        Ok(())
    }

    /// Deletes one record durably (idempotent on a missing key).
    ///
    /// # Errors
    ///
    /// Rejects a closed unit and an undeclared table; a failed publish
    /// rolls the memory change back before propagating.
    pub fn delete_record(&self, table: &str, key: &str) -> Result<(), FrStorageError> {
        self.delete_records(table, &[key.to_owned()])?;
        Ok(())
    }

    /// Deletes a batch of records durably in one atomic publish: absent
    /// keys are ignored, duplicates count once, and a failed publish
    /// restores every removed entry before propagating. Returns the
    /// number of present records removed.
    ///
    /// # Errors
    ///
    /// Rejects a closed unit and an undeclared table; a failed publish
    /// rolls the memory change back before propagating.
    pub fn delete_records(&self, table: &str, keys: &[String]) -> Result<usize, FrStorageError> {
        let (removed, body) = {
            let mut state = self.guard()?;
            let mut removed: Vec<(String, Value)> = Vec::new();
            {
                let records = self.records(&mut state, table)?;
                for key in keys {
                    if let Some(previous) = records.remove(key) {
                        removed.push((key.clone(), previous));
                    }
                }
            }
            if removed.is_empty() {
                return Ok(0);
            }
            let body = serialize(&self.descriptor.name, &state);
            drop(state);
            (removed, body)
        };
        if let Err(error) = self.publish(&body) {
            self.rollback_delete_many(table, &removed)?;
            return Err(error);
        }
        Ok(removed.len())
    }

    /// Rolls one failed batch delete back under a fresh state lock.
    fn rollback_delete_many(
        &self,
        table: &str,
        removed: &[(String, Value)],
    ) -> Result<(), FrStorageError> {
        let mut state = self.guard()?;
        {
            let records = self.records(&mut state, table)?;
            for (key, previous) in removed {
                records.insert(key.clone(), previous.clone());
            }
        }
        drop(state);
        Ok(())
    }

    /// Writes the global singleton durably (declared slots only).
    ///
    /// # Errors
    ///
    /// Rejects a closed unit, a descriptor without the global slot, and a
    /// failed publish (which rolls the memory change back first).
    pub fn set_global(&self, value: Value) -> Result<(), FrStorageError> {
        let (previous, body) = {
            let mut state = self.guard()?;
            if !self.descriptor.has_global {
                return Err(FrStorageError::new(
                    FrStorageErrorCode::MissingKey,
                    format!(
                        "unit '{}' does not declare a global slot",
                        self.descriptor.name
                    ),
                ));
            }
            let previous = state.global.replace(value);
            let body = serialize(&self.descriptor.name, &state);
            drop(state);
            (previous, body)
        };
        if let Err(error) = self.publish(&body) {
            let mut state = self.guard()?;
            state.global = previous;
            drop(state);
            return Err(error);
        }
        Ok(())
    }

    /// Drains the unit and releases it (idempotent).
    ///
    /// The dsh unit drains in-flight publishes before releasing; the
    /// synchronous fr unit publishes inline under the state lock, so the
    /// close takes the lock once and stamps closure (reads and writes
    /// reject from here; the dsh drain semantics collapse because fr
    /// publishes are synchronous).
    pub fn close(&self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl SingleJsonUnit {
    /// Locks the state, rejecting reads and writes after closure.
    fn guard(&self) -> Result<MutexGuard<'_, UnitState>, FrStorageError> {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(FrStorageError::closed(format!(
                "unit '{}' is closed",
                self.descriptor.name
            )));
        }
        self.state.lock().map_err(|error| {
            FrStorageError::new(
                FrStorageErrorCode::MalformedMedium,
                format!(
                    "unit '{}' state lock poisoned: {error}",
                    self.descriptor.name
                ),
            )
        })
    }

    /// Resolves one declared table's record map under the state lock.
    fn records<'a>(
        &self,
        state: &'a mut UnitState,
        table: &str,
    ) -> Result<&'a mut Map<String, Value>, FrStorageError> {
        state.tables.get_mut(table).ok_or_else(|| {
            FrStorageError::new(
                FrStorageErrorCode::MissingKey,
                format!(
                    "unit '{}' does not declare table '{table}'",
                    self.descriptor.name
                ),
            )
        })
    }

    /// The unit descriptor (identity and declared shape).
    #[must_use]
    pub const fn descriptor(&self) -> &UnitDescriptor {
        &self.descriptor
    }

    /// Whether the descriptor declares the global slot.
    #[must_use]
    pub const fn declared_global(&self) -> bool {
        self.descriptor.has_global
    }

    /// Publishes one serialized unit body atomically to the unit file.
    fn publish(&self, body: &str) -> Result<(), FrStorageError> {
        write_atomic(&self.path, body).map_err(|error| {
            FrStorageError::malformed_medium(format!(
                "unit '{}' publish failed: {error}",
                self.descriptor.name
            ))
        })
    }
}

/// One opened JSON unit in `per-record` layout.
///
/// The directory is the medium, so this unit holds no state of its own.
/// `load_all` re-reads the tree; every write is one durable file
/// operation. The domain layer owns the live memory and serializes
/// writes, so a failed write leaves both the file and the domain's
/// memory untouched.
#[derive(Debug)]
pub struct PerRecordJsonUnit {
    descriptor: UnitDescriptor,
    dir: PathBuf,
    closed: AtomicBool,
}

impl PerRecordJsonUnit {
    /// Opens one unit under `root`: `<root>/<name>/`. Opening touches
    /// nothing on the medium; a missing directory reads as empty until
    /// the first write.
    ///
    /// # Errors
    ///
    /// Rejects a descriptor whose name or declared table is unsafe as a
    /// path segment.
    pub fn open(descriptor: UnitDescriptor, root: &Path) -> Result<Self, FrStorageError> {
        if !crate::format::unit_name_ok(&descriptor.name) {
            return Err(FrStorageError::malformed_medium(format!(
                "per-record unit '{}' has an unsafe name",
                descriptor.name
            )));
        }
        for table in &descriptor.tables {
            if !crate::format::unit_name_ok(table) {
                return Err(FrStorageError::malformed_medium(format!(
                    "unit '{}' declares unsafe table '{table}'",
                    descriptor.name
                )));
            }
        }
        Ok(Self {
            dir: root.join(&descriptor.name),
            descriptor,
            closed: AtomicBool::new(false),
        })
    }

    /// Re-reads the tree into a whole-unit snapshot. Malformed or
    /// foreign-version record documents read as absent.
    ///
    /// # Errors
    ///
    /// Rejects a closed unit and a non-ENOENT directory read failure.
    pub fn load_all(&self) -> Result<(Map<String, Value>, Option<Value>), FrStorageError> {
        self.guard()?;
        let versions = self.accepted_versions();
        let mut tables = Map::new();
        for table in &self.descriptor.tables {
            let mut records = Map::new();
            let table_dir = self.dir.join(table);
            match std::fs::read_dir(&table_dir) {
                Ok(entries) => {
                    for entry in entries {
                        let entry = entry.map_err(|error| self.medium_error(&table_dir, &error))?;
                        let name = entry.file_name();
                        let Some(name) = name.to_str() else {
                            continue;
                        };
                        let Some(key) = name.strip_suffix(".json") else {
                            continue;
                        };
                        if !key_is_safe(key) {
                            continue;
                        }
                        let path = entry.path();
                        let Ok(text) = fr_fs_util::read_to_string_bounded(
                            &path,
                            fr_fs_util::CONFIG_LIMIT,
                            "storage unit read",
                        ) else {
                            continue;
                        };
                        if let Some(value) = parse_record(&text, &versions) {
                            records.insert(key.to_owned(), value);
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(self.medium_error(&table_dir, &error)),
            }
            tables.insert(table.clone(), Value::Object(records));
        }
        let global = if self.descriptor.has_global {
            let path = self.dir.join("global.json");
            match fr_fs_util::read_to_string_bounded(
                &path,
                fr_fs_util::CONFIG_LIMIT,
                "storage unit read",
            ) {
                Ok(text) => parse_record(&text, &versions),
                Err(error) if error.is_not_found() => None,
                Err(error) => return Err(self.medium_error(&path, &error.into_io())),
            }
        } else {
            None
        };
        Ok((tables, global))
    }

    /// Upserts one record durably: one atomically replaced document.
    ///
    /// # Errors
    ///
    /// Rejects a closed unit, an undeclared table, a key that is not
    /// path-safe, and the durable publish failure.
    pub fn put_record(&self, table: &str, key: &str, value: Value) -> Result<(), FrStorageError> {
        self.guard()?;
        self.table_dir(table)?;
        if !key_is_safe(key) {
            return Err(FrStorageError::new(
                FrStorageErrorCode::InvalidRecord,
                format!(
                    "unit '{}': per-record key '{key}' is not path-safe",
                    self.descriptor.name
                ),
            ));
        }
        let path = self.dir.join(table).join(format!("{key}.json"));
        self.create_parent(&path)?;
        let body = serialize_record(self.descriptor.version, value);
        write_atomic(&path, &body).map_err(|error| self.medium_error(&path, &error))
    }

    /// Deletes one record durably (idempotent on a missing key).
    ///
    /// # Errors
    ///
    /// Rejects a closed unit, an undeclared table, an unsafe key, and a
    /// delete failure other than a missing file.
    pub fn delete_record(&self, table: &str, key: &str) -> Result<(), FrStorageError> {
        self.delete_records(table, &[key.to_owned()])?;
        Ok(())
    }

    /// Deletes a batch of records as one staged batch: every key is
    /// validated before any file moves, documents are renamed out of the
    /// readable set first (a staging failure restores the moved
    /// documents), and only after the whole batch is staged are the
    /// staged copies unlinked. Returns the number of present records
    /// removed.
    ///
    /// # Errors
    ///
    /// Rejects a closed unit, an undeclared table, an unsafe key, and a
    /// staging or cleanup failure.
    pub fn delete_records(&self, table: &str, keys: &[String]) -> Result<usize, FrStorageError> {
        self.guard()?;
        self.table_dir(table)?;
        let mut unique: Vec<&str> = Vec::new();
        for key in keys {
            if !key_is_safe(key) {
                return Err(FrStorageError::new(
                    FrStorageErrorCode::InvalidRecord,
                    format!(
                        "unit '{}': per-record key '{key}' is not path-safe",
                        self.descriptor.name
                    ),
                ));
            }
            if !unique.contains(&key.as_str()) {
                unique.push(key);
            }
        }
        let dir = self.dir.join(table);
        let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
        for key in &unique {
            let from = dir.join(format!("{key}.json"));
            let to = dir.join(format!("{key}.json.deleting"));
            match std::fs::rename(&from, &to) {
                Ok(()) => staged.push((from, to)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    for (from, to) in staged.iter().rev() {
                        let _ = std::fs::rename(to, from);
                    }
                    return Err(self.medium_error(&from, &error));
                }
            }
        }
        let count = staged.len();
        // The renames already removed the batch from the readable set;
        // unlinking is cleanup, and a failed unlink leaves an unreadable
        // residue rather than an entry (the dsh per-record batch arm).
        for (_, to) in &staged {
            let _ignored = std::fs::remove_file(to);
        }
        Ok(count)
    }

    /// Writes the global singleton durably (`global.json`).
    ///
    /// # Errors
    ///
    /// Rejects a closed unit, a descriptor without the global slot, and
    /// the durable publish failure.
    pub fn set_global(&self, value: Value) -> Result<(), FrStorageError> {
        self.guard()?;
        if !self.descriptor.has_global {
            return Err(FrStorageError::new(
                FrStorageErrorCode::MissingKey,
                format!(
                    "unit '{}' does not declare a global slot",
                    self.descriptor.name
                ),
            ));
        }
        let path = self.dir.join("global.json");
        self.create_parent(&path)?;
        let body = serialize_record(self.descriptor.version, value);
        write_atomic(&path, &body).map_err(|error| self.medium_error(&path, &error))
    }

    /// Stamps closure; reads and writes reject from here.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    /// The unit descriptor (identity and declared shape).
    #[must_use]
    pub const fn descriptor(&self) -> &UnitDescriptor {
        &self.descriptor
    }

    /// Whether the descriptor declares the global slot.
    #[must_use]
    pub const fn declared_global(&self) -> bool {
        self.descriptor.has_global
    }

    fn accepted_versions(&self) -> Vec<u32> {
        let mut versions = vec![self.descriptor.version];
        versions.extend(self.descriptor.compatible_versions.iter().copied());
        versions
    }

    fn guard(&self) -> Result<(), FrStorageError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(FrStorageError::closed(format!(
                "unit '{}' is closed",
                self.descriptor.name
            )));
        }
        Ok(())
    }

    fn table_dir(&self, table: &str) -> Result<PathBuf, FrStorageError> {
        if !self.descriptor.tables.iter().any(|name| name == table) {
            return Err(FrStorageError::new(
                FrStorageErrorCode::MissingKey,
                format!(
                    "unit '{}' does not declare table '{table}'",
                    self.descriptor.name
                ),
            ));
        }
        Ok(self.dir.join(table))
    }

    fn create_parent(&self, path: &Path) -> Result<(), FrStorageError> {
        let Some(parent) = path.parent() else {
            return Err(FrStorageError::malformed_medium(format!(
                "unit '{}' path '{}' has no parent directory",
                self.descriptor.name,
                path.display()
            )));
        };
        create_dir_all_owner_only(parent).map_err(|error| {
            FrStorageError::malformed_medium(format!(
                "unit '{}' cannot create '{}': {error}",
                self.descriptor.name,
                parent.display()
            ))
        })
    }

    fn medium_error(&self, path: &Path, error: &std::io::Error) -> FrStorageError {
        FrStorageError::malformed_medium(format!(
            "unit '{}' path '{}': {error}",
            self.descriptor.name,
            path.display()
        ))
    }
}

/// `mkdir -p` where every directory this call creates is born `0700`
/// (the dsh `mkdir(dir, { recursive: true, mode: 0o700 })`).
///
/// The mode is handed to `mkdir` itself: `create_dir_all` would publish
/// each level under `0777 & ~umask` and leave a window before a
/// follow-up `chmod`, which would also retarget a symlink swapped in
/// between the two calls. Existing directories are left alone.
///
/// # Errors
///
/// The mkdir refusal other than `EEXIST`.
fn create_dir_all_owner_only(dir: &Path) -> std::io::Result<()> {
    let mut current = dir.to_path_buf();
    let mut missing: Vec<PathBuf> = Vec::new();
    while !current.exists() {
        missing.push(current.clone());
        if !current.pop() {
            break;
        }
    }
    for component in missing.into_iter().rev() {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&component) {
            // Two racers can pass the existence probe together; the
            // loser eats `EEXIST`, which `mkdir -p` already tolerates.
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// One opened unit over either medium layout (the domain layer's unit
/// face).
#[derive(Debug)]
pub enum JsonUnit {
    /// The whole-unit document layout.
    Single(SingleJsonUnit),
    /// The one-document-per-record layout.
    PerRecord(PerRecordJsonUnit),
}

impl JsonUnit {
    /// Opens one unit under `root` in the descriptor's declared layout.
    ///
    /// # Errors
    ///
    /// Propagates the selected layout's open refusal.
    pub fn open(descriptor: UnitDescriptor, root: &Path) -> Result<Self, FrStorageError> {
        match descriptor.layout {
            Layout::Single => SingleJsonUnit::open(descriptor, root).map(Self::Single),
            Layout::PerRecord => PerRecordJsonUnit::open(descriptor, root).map(Self::PerRecord),
        }
    }

    /// Reads the whole-unit snapshot.
    ///
    /// # Errors
    ///
    /// Propagates the selected layout's read refusal.
    pub fn load_all(&self) -> Result<(Map<String, Value>, Option<Value>), FrStorageError> {
        match self {
            Self::Single(unit) => unit.load_all(),
            Self::PerRecord(unit) => unit.load_all(),
        }
    }

    /// Upserts one record durably.
    ///
    /// # Errors
    ///
    /// Propagates the selected layout's write refusal.
    pub fn put_record(&self, table: &str, key: &str, value: Value) -> Result<(), FrStorageError> {
        match self {
            Self::Single(unit) => unit.put_record(table, key, value),
            Self::PerRecord(unit) => unit.put_record(table, key, value),
        }
    }

    /// Deletes one record durably.
    ///
    /// # Errors
    ///
    /// Propagates the selected layout's delete refusal.
    pub fn delete_record(&self, table: &str, key: &str) -> Result<(), FrStorageError> {
        match self {
            Self::Single(unit) => unit.delete_record(table, key),
            Self::PerRecord(unit) => unit.delete_record(table, key),
        }
    }

    /// Deletes a batch of records durably.
    ///
    /// # Errors
    ///
    /// Propagates the selected layout's batch delete refusal.
    pub fn delete_records(&self, table: &str, keys: &[String]) -> Result<usize, FrStorageError> {
        match self {
            Self::Single(unit) => unit.delete_records(table, keys),
            Self::PerRecord(unit) => unit.delete_records(table, keys),
        }
    }

    /// Writes the global singleton durably.
    ///
    /// # Errors
    ///
    /// Propagates the selected layout's write refusal.
    pub fn set_global(&self, value: Value) -> Result<(), FrStorageError> {
        match self {
            Self::Single(unit) => unit.set_global(value),
            Self::PerRecord(unit) => unit.set_global(value),
        }
    }

    /// Stamps closure.
    pub fn close(&self) {
        match self {
            Self::Single(unit) => unit.close(),
            Self::PerRecord(unit) => unit.close(),
        }
    }

    /// The unit descriptor (identity and declared shape).
    #[must_use]
    pub const fn descriptor(&self) -> &UnitDescriptor {
        match self {
            Self::Single(unit) => unit.descriptor(),
            Self::PerRecord(unit) => unit.descriptor(),
        }
    }

    /// Whether the descriptor declares the global slot.
    #[must_use]
    pub const fn declared_global(&self) -> bool {
        match self {
            Self::Single(unit) => unit.declared_global(),
            Self::PerRecord(unit) => unit.declared_global(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A scratch root that removes itself on drop — panic paths included
    /// (temp-dir hygiene is the test's own duty).
    struct ScratchRoot(PathBuf);

    impl std::ops::Deref for ScratchRoot {
        type Target = PathBuf;

        fn deref(&self) -> &PathBuf {
            &self.0
        }
    }

    impl AsRef<std::path::Path> for ScratchRoot {
        fn as_ref(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for ScratchRoot {
        fn drop(&mut self) {
            let _ignored = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch_root(tag: &str) -> ScratchRoot {
        let root =
            std::env::temp_dir().join(format!("fr-storage-unit-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
        ScratchRoot(root)
    }

    fn descriptor(name: &str) -> UnitDescriptor {
        UnitDescriptor {
            name: name.to_owned(),
            version: 1,
            tables: vec!["tasks".to_owned()],
            has_global: false,
            layout: Layout::Single,
            compatible_versions: Vec::new(),
        }
    }

    fn per_record_descriptor(name: &str) -> UnitDescriptor {
        UnitDescriptor {
            name: name.to_owned(),
            version: 7,
            tables: vec!["sessions".to_owned()],
            has_global: false,
            layout: Layout::PerRecord,
            compatible_versions: vec![3, 4, 5, 6],
        }
    }

    #[test]
    fn per_record_unit_writes_one_document_per_record() {
        let root = scratch_root("per-record");
        let unit = PerRecordJsonUnit::open(per_record_descriptor("session_projcache"), &root)
            .unwrap_or_else(|e| panic!("{e}"));
        unit.put_record("sessions", "s1", json!({"rows": {"title": {"ver": 1}}}))
            .unwrap_or_else(|e| panic!("{e}"));
        unit.put_record("sessions", "s2", json!({"rows": {}}))
            .unwrap_or_else(|e| panic!("{e}"));
        let path = root.join("session_projcache/sessions/s1.json");
        assert!(path.exists(), "one document per record");
        assert!(
            root.join("session_projcache/sessions/s2.json").exists(),
            "the second record has its own document"
        );
        let (tables, global) = unit.load_all().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            tables["sessions"]["s1"],
            json!({"rows": {"title": {"ver": 1}}})
        );
        assert_eq!(tables["sessions"]["s2"], json!({"rows": {}}));
        assert_eq!(global, None);
        unit.delete_record("sessions", "s1")
            .unwrap_or_else(|e| panic!("{e}"));
        unit.delete_record("sessions", "s1")
            .unwrap_or_else(|e| panic!("{e}")); // idempotent
        let (tables, _) = unit.load_all().unwrap_or_else(|e| panic!("{e}"));
        assert!(tables["sessions"].get("s1").is_none());
    }

    #[test]
    fn per_record_reader_discards_foreign_and_malformed_documents() {
        let root = scratch_root("per-record-foreign");
        let unit = PerRecordJsonUnit::open(per_record_descriptor("session_projcache"), &root)
            .unwrap_or_else(|e| panic!("{e}"));
        let dir = root.join("session_projcache/sessions");
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(dir.join("ok.json"), r#"{"version": 7, "record": {"v": 1}}"#)
            .unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(
            dir.join("old.json"),
            r#"{"version": 2, "record": {"v": 2}}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(dir.join("bad.json"), "not json").unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(
            dir.join("unsafe.name.json"),
            r#"{"version": 7, "record": {}}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let (tables, _) = unit.load_all().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(tables["sessions"], json!({"ok": {"v": 1}}));
        assert_eq!(
            unit.put_record("sessions", "a/b", json!({}))
                .unwrap_err()
                .code,
            FrStorageErrorCode::InvalidRecord
        );
    }

    #[test]
    fn per_record_accepted_predecessor_still_reads() {
        let root = scratch_root("per-record-predecessor");
        let unit = PerRecordJsonUnit::open(per_record_descriptor("session_projcache"), &root)
            .unwrap_or_else(|e| panic!("{e}"));
        let dir = root.join("session_projcache/sessions");
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(dir.join("p.json"), r#"{"version": 5, "record": {"v": 5}}"#)
            .unwrap_or_else(|e| panic!("{e}"));
        let (tables, _) = unit.load_all().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(tables["sessions"]["p"], json!({"v": 5}));
    }

    #[test]
    fn json_unit_dispatches_the_declared_layout() {
        let root = scratch_root("layout-dispatch");
        let single =
            JsonUnit::open(descriptor("schedule"), &root).unwrap_or_else(|e| panic!("{e}"));
        single
            .put_record("tasks", "t1", json!(1))
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(root.join("schedule.json").exists());
        let record = JsonUnit::open(per_record_descriptor("session_projcache"), &root)
            .unwrap_or_else(|e| panic!("{e}"));
        record
            .put_record("sessions", "s1", json!(2))
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(root.join("session_projcache/sessions/s1.json").exists());
    }

    #[test]
    fn missing_file_opens_empty_and_first_write_materializes() {
        let root = scratch_root("empty");
        let unit =
            SingleJsonUnit::open(descriptor("schedule"), &root).unwrap_or_else(|e| panic!("{e}"));
        let path = root.join("schedule.json");
        assert!(!path.exists());
        unit.put_record("tasks", "k1", json!({"prompt": "hello"}))
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(path.exists());
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(text.starts_with('{'));
        assert!(text.ends_with("}\n"));
        let state = crate::format::parse(&text, "schedule", 1, &["tasks".to_owned()])
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(state.tables["tasks"]["k1"], json!({"prompt": "hello"}));
        std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn reopen_reads_the_stored_snapshot() {
        let root = scratch_root("reopen");
        {
            let unit = SingleJsonUnit::open(descriptor("schedule"), &root)
                .unwrap_or_else(|e| panic!("{e}"));
            unit.put_record("tasks", "a", json!(1))
                .unwrap_or_else(|e| panic!("{e}"));
            unit.put_record("tasks", "b", json!(2))
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let unit =
            SingleJsonUnit::open(descriptor("schedule"), &root).unwrap_or_else(|e| panic!("{e}"));
        let (tables, global) = unit.load_all().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            tables["tasks"].as_object().map(serde_json::Map::len),
            Some(2)
        );
        assert_eq!(global, None);
        std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn delete_is_idempotent_and_global_requires_the_slot() {
        let root = scratch_root("delete");
        let unit =
            SingleJsonUnit::open(descriptor("schedule"), &root).unwrap_or_else(|e| panic!("{e}"));
        unit.put_record("tasks", "gone", json!(true))
            .unwrap_or_else(|e| panic!("{e}"));
        unit.delete_record("tasks", "gone")
            .unwrap_or_else(|e| panic!("{e}"));
        unit.delete_record("tasks", "gone")
            .unwrap_or_else(|e| panic!("{e}"));
        let (tables, _) = unit.load_all().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            tables["tasks"].as_object().map(serde_json::Map::len),
            Some(0)
        );
        let error = unit.set_global(json!(1)).unwrap_err();
        assert_eq!(error.code, FrStorageErrorCode::MissingKey);
        std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn delete_records_batches_both_layouts_and_rejects_unsafe_keys_first() {
        let root = scratch_root("delete-many");
        let unit =
            SingleJsonUnit::open(descriptor("schedule"), &root).unwrap_or_else(|e| panic!("{e}"));
        for key in ["a", "b", "c"] {
            unit.put_record("tasks", key, json!(key))
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let removed = unit
            .delete_records(
                "tasks",
                &[
                    "a".to_owned(),
                    "missing".to_owned(),
                    "a".to_owned(),
                    "c".to_owned(),
                ],
            )
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(removed, 2);
        let (tables, _) = unit.load_all().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(tables["tasks"], json!({"b": "b"}));
        std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));

        let root = scratch_root("delete-many-record");
        let unit = PerRecordJsonUnit::open(per_record_descriptor("recs"), &root)
            .unwrap_or_else(|e| panic!("{e}"));
        for key in ["a", "b", "c"] {
            unit.put_record("sessions", key, json!({"v": key}))
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let unsafe_error = unit
            .delete_records("sessions", &["a".to_owned(), "../bad".to_owned()])
            .expect_err("unsafe key refuses before any move");
        assert_eq!(unsafe_error.code, FrStorageErrorCode::InvalidRecord);
        assert!(root.join("recs").join("sessions").join("a.json").exists());
        let removed = unit
            .delete_records(
                "sessions",
                &["a".to_owned(), "missing".to_owned(), "c".to_owned()],
            )
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(removed, 2);
        let (tables, _) = unit.load_all().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(tables["sessions"], json!({"b": {"v": "b"}}));
        assert!(
            !root
                .join("recs")
                .join("sessions")
                .join("a.json.deleting")
                .exists()
        );
        std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn a_failed_publish_rolls_the_memory_change_back() {
        let root = scratch_root("rollback");
        let unit =
            SingleJsonUnit::open(descriptor("schedule"), &root).unwrap_or_else(|e| panic!("{e}"));
        unit.put_record("tasks", "keep", json!(true))
            .unwrap_or_else(|e| panic!("{e}"));
        // The target file becomes a directory: the rename inside the
        // atomic publish fails and the put must not survive in memory.
        std::fs::remove_file(root.join("schedule.json")).unwrap_or_else(|e| panic!("{e}"));
        std::fs::create_dir_all(root.join("schedule.json")).unwrap_or_else(|e| panic!("{e}"));
        let error = unit
            .put_record("tasks", "doomed", json!(false))
            .unwrap_err();
        assert_ne!(error.message, String::new());
        let (tables, _) = unit.load_all().unwrap_or_else(|e| panic!("{e}"));
        assert!(tables["tasks"].get("doomed").is_none());
        assert_eq!(tables["tasks"].get("keep"), Some(&json!(true)));
        std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn close_rejects_every_further_call() {
        let root = scratch_root("closed");
        let unit =
            SingleJsonUnit::open(descriptor("schedule"), &root).unwrap_or_else(|e| panic!("{e}"));
        unit.close();
        let error = unit.put_record("tasks", "late", json!(1)).unwrap_err();
        assert_eq!(error.code, FrStorageErrorCode::Closed);
        std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn serialize_keeps_insertion_order() {
        let mut records = serde_json::Map::new();
        records.insert("zeta".to_owned(), json!(1));
        records.insert("alpha".to_owned(), json!(2));
        let state = UnitState {
            version: 1,
            global: None,
            tables: std::iter::once(("tasks".to_owned(), records)).collect(),
        };
        let text = serialize("schedule", &state);
        let zeta_at = text.find("zeta").unwrap_or_default();
        let alpha_at = text.find("alpha").unwrap_or_default();
        assert!(zeta_at < alpha_at);
    }
    /// Every directory created for a per-record write is born `0700`:
    /// the mode reaches `mkdir` itself, so no level ever passes through
    /// the umask-widened default (session.md item 8).
    #[cfg(unix)]
    #[test]
    fn per_record_tables_are_created_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = scratch_root("mode-dir");
        let unit = PerRecordJsonUnit::open(per_record_descriptor("perms"), &root)
            .unwrap_or_else(|e| panic!("{e}"));
        unit.put_record("sessions", "a", json!({"x": 1}))
            .unwrap_or_else(|e| panic!("{e}"));
        for created in [root.join("perms"), root.join("perms").join("sessions")] {
            let mode = std::fs::metadata(&created)
                .unwrap_or_else(|e| panic!("{}: {e}", created.display()))
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "{} was created {mode:o}", created.display());
        }
    }

    /// The atomic temp sibling is born `0600` in the same syscall that
    /// creates it, so it never exists under a wider mode
    /// (session.md item 9). The temp file's create-time mode is not
    /// observable after the rename, so the test drives the real writer
    /// and asserts on the published file; the mode comes from the
    /// `open` call, not from a later `chmod`, so the published mode is
    /// the evidence.
    #[cfg(unix)]
    #[test]
    fn the_atomic_temp_file_is_created_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = scratch_root("mode-temp");
        let path = root.join("unit.json");
        crate::atomic::write_atomic(&path, "{\"a\":1}\n").unwrap_or_else(|e| panic!("{e}"));
        let published = std::fs::metadata(&path)
            .unwrap_or_else(|e| panic!("{e}"))
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            published, 0o600,
            "the writer must publish owner-only, independent of umask"
        );
    }
}
