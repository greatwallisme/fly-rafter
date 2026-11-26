// Rust guideline compliant 2026-11-26
//! Parsing of `git diff-tree --numstat -z` output (the dsh `numstat.ts`
//! port, record for record).

/// One `--numstat` record (the dsh `NumstatEntry`); paths are
/// slash-separated and relative to the repository root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumstatEntry {
    /// The changed path.
    pub path: String,
    /// The path before a detected rename; absent for a file that kept
    /// its path.
    pub old_path: Option<String>,
    /// Added line count (zero for a binary record).
    pub added: u64,
    /// Deleted line count (zero for a binary record).
    pub deleted: u64,
    /// Whether git reported the record as binary (the `-` counts).
    pub binary: bool,
}

/// Parses NUL-terminated numstat records (the dsh `parseNumstat`). A
/// rename record carries an empty path followed by the old and new
/// paths.
///
/// # Errors
///
/// A malformed record (a missing NUL terminator, a record without its
/// two tabs, or a truncated rename tail) — which indicates truncated
/// output.
pub fn parse_numstat(output: &str) -> Result<Vec<NumstatEntry>, String> {
    let mut queue: Vec<&str> = output.split('\0').collect();
    if queue.last().copied() != Some("") {
        return Err("numstat output is not NUL-terminated".to_owned());
    }
    queue.pop();
    let mut entries = Vec::new();
    while let Some(record) = queue.first().copied() {
        queue.remove(0);
        // Only the first two tabs separate fields; a file name keeps
        // its own tabs.
        let Some(first) = record.find('\t') else {
            return Err(format!("malformed numstat record: {record}"));
        };
        let Some(second) = record[first + 1..].find('\t').map(|at| first + 1 + at) else {
            return Err(format!("malformed numstat record: {record}"));
        };
        let added_text = &record[..first];
        let deleted_text = &record[first + 1..second];
        let mut target = record[second + 1..].to_owned();
        let mut old_path: Option<String> = None;
        if target.is_empty() {
            // A rename record: the empty path slot is followed by the
            // old and new paths (the dsh `queue.shift()` pair).
            let Some(old) = queue.first() else {
                return Err("malformed numstat rename record".to_owned());
            };
            let old_text = (*old).to_string();
            queue.remove(0);
            let Some(renamed) = queue.first() else {
                return Err("malformed numstat rename record".to_owned());
            };
            old_path = Some(old_text);
            target = (*renamed).to_string();
            queue.remove(0);
        }
        let binary = added_text == "-";
        let added = parse_count(added_text, binary)?;
        let deleted = parse_count(deleted_text, binary)?;
        entries.push(NumstatEntry {
            path: target,
            old_path,
            added,
            deleted,
            binary,
        });
    }
    Ok(entries)
}

/// Reads one count field: a binary record's `-` is zero, anything else
/// is a decimal number.
fn parse_count(text: &str, binary: bool) -> Result<u64, String> {
    if binary {
        return Ok(0);
    }
    text.parse::<u64>()
        .map_err(|error| format!("malformed numstat count `{text}`: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_and_binary_records() {
        let entries = parse_numstat("3\t1\tsrc/a.rs\0-\t-\tmedia/logo.png\0")
            .expect("well-formed numstat parses");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].path, "src/a.rs");
        assert_eq!(entries[0].added, 3);
        assert_eq!(entries[0].deleted, 1);
        assert!(!entries[0].binary);
        assert_eq!(entries[1].path, "media/logo.png");
        assert_eq!(entries[1].added, 0);
        assert_eq!(entries[1].deleted, 0);
        assert!(entries[1].binary);
    }

    #[test]
    fn parses_rename_records_with_empty_path_slots() {
        // The `-z` rename shape (verified against real `git diff-tree
        // -r -M -z --numstat`): the record ends at its empty path slot
        // (`added\tdeleted\t`), and the old and new paths ride the two
        // following NUL records (the dsh `target === ''` arm).
        let entries =
            parse_numstat("2\t0\t\0old/name.rs\0new/name.rs\0").expect("rename record parses");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].old_path.as_deref(), Some("old/name.rs"));
        assert_eq!(entries[0].path, "new/name.rs");
        assert_eq!(entries[0].added, 2);
        assert_eq!(entries[0].deleted, 0);
    }

    #[test]
    fn refuses_unterminated_or_malformed_output() {
        parse_numstat("3\t1\tsrc/a.rs").expect_err("unterminated output refuses");
        parse_numstat("3\tsrc/a.rs\0").expect_err("a missing tab refuses");
        parse_numstat("3\t1\t\0").expect_err("a truncated rename tail refuses");
        parse_numstat("x\t1\ta\0").expect_err("a non-numeric count refuses");
    }

    #[test]
    fn empty_output_is_zero_entries() {
        assert_eq!(parse_numstat("").expect("empty output parses").len(), 0);
    }
}
