use super::{Model, event_epoch_ms};
use serde_json::Value;

/// One background job row (the `jobs` service listing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRow {
    /// The registry-issued id.
    pub id: String,
    /// The producer kind.
    pub kind: String,
    /// The producer label.
    pub label: String,
    /// The lifecycle state.
    pub status: String,
    /// The live progress line, when any.
    pub progress: Option<String>,
    /// The terminal reason, when settled.
    pub detail: Option<String>,
    /// Registration time (epoch ms), when known.
    pub started_at: Option<i64>,
    /// Settlement time (epoch ms), when known.
    pub finished_at: Option<i64>,
    /// Total retained output bytes, when the service reports them.
    pub output_total: u64,
}

impl JobRow {
    /// Whether this row is still live (`running` / `stopping`).
    #[must_use]
    pub fn is_live(&self) -> bool {
        matches!(self.status.as_str(), "running" | "stopping")
    }

    /// The display label (`label` when non-empty, else the id).
    #[must_use]
    pub fn display_label(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.id
        } else {
            &self.label
        }
    }
}

/// One read-only job-output preview with live-follow state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "follow_live/follow_closed/dropped and the newline flag are orthogonal view state"
)]
pub struct JobOutputPreview {
    /// The job id.
    pub id: String,
    /// The producer kind.
    pub kind: String,
    /// The display title (label, else id).
    pub title: String,
    /// The live or terminal status word.
    pub status: String,
    /// Registration time (epoch ms), when known.
    pub started_at: Option<i64>,
    /// Settlement time (epoch ms), when known.
    pub finished_at: Option<i64>,
    /// Total output bytes reported by the feed.
    pub output_total: u64,
    /// The assembled output text lines (bounded to the newest 5000).
    pub lines: Vec<String>,
    /// The requested vertical scroll offset (updated by the renderer).
    pub scroll: usize,
    /// Whether the view follows the newest output.
    pub follow_live: bool,
    /// Body height measured by the last draw.
    pub viewport_rows: u16,
    /// Maximum top scroll measured by the last draw.
    pub max_scroll: usize,
    /// Whether earlier output was dropped from the retained buffer.
    pub dropped: bool,
    /// Whether the follow stream has ended.
    pub follow_closed: bool,
    /// Whether the last retained line was newline-terminated.
    pub(super) ends_with_newline: bool,
}

impl JobOutputPreview {
    /// Maximum bytes retained from one streamed output line.
    pub(super) const MAX_LINE_BYTES: usize = 64 * 1024;
    /// Maximum retained bytes across the live follow buffer.
    pub(super) const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;

    /// Builds a settled snapshot preview from preassembled lines.
    #[must_use]
    pub fn snapshot(id: &str, title: &str, lines: Vec<String>) -> Self {
        Self {
            id: id.to_owned(),
            kind: "job".to_owned(),
            title: title.to_owned(),
            status: "completed".to_owned(),
            started_at: None,
            finished_at: None,
            output_total: 0,
            lines,
            scroll: 0,
            follow_live: true,
            viewport_rows: 0,
            max_scroll: 0,
            dropped: false,
            follow_closed: true,
            ends_with_newline: true,
        }
    }

    /// Opens a live-follow preview for one job, seeded from its row.
    #[must_use]
    pub fn begin_follow(id: &str, row: Option<&JobRow>) -> Self {
        let title = row.map_or_else(|| id.to_owned(), |row| row.display_label().to_owned());
        Self {
            id: id.to_owned(),
            kind: row.map_or_else(|| "job".to_owned(), |row| row.kind.clone()),
            title,
            status: row.map_or_else(|| "running".to_owned(), |row| row.status.clone()),
            started_at: row.and_then(|row| row.started_at),
            finished_at: row.and_then(|row| row.finished_at),
            output_total: row.map_or(0, |row| row.output_total),
            lines: Vec::new(),
            scroll: 0,
            follow_live: true,
            viewport_rows: 0,
            max_scroll: 0,
            dropped: false,
            follow_closed: row.is_some_and(|row| !row.is_live()),
            ends_with_newline: true,
        }
    }

    /// Replaces the retained lines from an assembled output snapshot.
    pub fn set_snapshot_text(&mut self, text: &str, dropped: bool) {
        self.lines = text.lines().map(str::to_owned).collect();
        if self.lines.is_empty() && !text.is_empty() {
            self.lines.push(String::new());
        }
        self.ends_with_newline = text.ends_with('\n') || text.is_empty();
        self.dropped = dropped;
        self.trim_lines();
    }

    /// Appends one streamed output chunk, preserving partial lines.
    pub fn append_output(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut rest = text;
        while !rest.is_empty() {
            let (part, had_newline) = rest
                .find('\n')
                .map_or((rest, false), |index| (&rest[..index], true));
            if (self.lines.is_empty() || self.ends_with_newline)
                && (!part.is_empty() || had_newline)
            {
                self.lines.push(String::new());
                self.ends_with_newline = false;
            }
            if !part.is_empty() {
                if let Some(last) = self.lines.last_mut() {
                    last.push_str(part.trim_end_matches('\r'));
                    if last.len() > Self::MAX_LINE_BYTES {
                        let mut cut = last.len() - Self::MAX_LINE_BYTES;
                        while cut < last.len() && !last.is_char_boundary(cut) {
                            cut += 1;
                        }
                        last.drain(..cut);
                        self.dropped = true;
                    }
                }
                self.ends_with_newline = false;
            }
            if had_newline {
                self.ends_with_newline = true;
            }
            let advance = part.len() + usize::from(had_newline);
            rest = &rest[advance..];
        }
        self.trim_lines();
    }

    pub(super) fn trim_lines(&mut self) {
        pub(super) const MAX_LINES: usize = 5000;
        if self.lines.len() > MAX_LINES {
            let drop_count = self.lines.len() - MAX_LINES;
            self.lines.drain(..drop_count);
            self.dropped = true;
        }
        let total: usize = self.lines.iter().map(String::len).sum();
        if total > Self::MAX_TOTAL_BYTES && self.lines.len() > 1 {
            let mut excess = total - Self::MAX_TOTAL_BYTES;
            let mut drop_count = 0;
            while excess > 0 && drop_count + 1 < self.lines.len() {
                excess = excess.saturating_sub(self.lines[drop_count].len());
                drop_count += 1;
            }
            if drop_count > 0 {
                self.lines.drain(..drop_count);
                self.dropped = true;
            }
        }
    }
}

impl Model {
    /// Folds one durable `job/registered` record into the job list.
    pub(super) fn apply_job_registered(&mut self, data: &serde_json::Map<String, Value>) {
        if data
            .get("owner")
            .and_then(Value::as_str)
            .is_some_and(|owner| !owner.is_empty() && owner != self.session_id)
        {
            return;
        }
        let Some(id) = data.get("jobId").and_then(Value::as_str) else {
            return;
        };
        let kind = data
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("job")
            .to_owned();
        let label = data
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let started_at = data
            .get("startedAt")
            .and_then(Value::as_f64)
            .map(event_epoch_ms);
        self.upsert_job(JobRow {
            id: id.to_owned(),
            kind,
            label,
            status: "running".to_owned(),
            progress: None,
            detail: None,
            started_at,
            finished_at: None,
            output_total: 0,
        });
    }
    /// Folds one durable `job/settled` record into the job list.
    pub(super) fn apply_job_settled(&mut self, data: &serde_json::Map<String, Value>) {
        if data
            .get("owner")
            .and_then(Value::as_str)
            .is_some_and(|owner| !owner.is_empty() && owner != self.session_id)
        {
            return;
        }
        let Some(id) = data.get("jobId").and_then(Value::as_str) else {
            return;
        };
        let status = data
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("completed")
            .to_owned();
        let detail = data
            .get("detail")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let existing = self.jobs.iter().find(|job| job.id == id).cloned();
        let started_at = data
            .get("startedAt")
            .and_then(Value::as_f64)
            .map(event_epoch_ms)
            .or_else(|| existing.as_ref().and_then(|job| job.started_at));
        let finished_at = data
            .get("finishedAt")
            .and_then(Value::as_f64)
            .map(event_epoch_ms);
        self.upsert_job(JobRow {
            id: id.to_owned(),
            kind: existing
                .as_ref()
                .map(|job| job.kind.clone())
                .or_else(|| data.get("kind").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_else(|| "job".to_owned()),
            label: existing
                .as_ref()
                .map(|job| job.label.clone())
                .or_else(|| data.get("label").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_default(),
            status,
            progress: None,
            detail,
            started_at,
            finished_at,
            output_total: existing.as_ref().map_or(0, |job| job.output_total),
        });
    }
    /// Inserts or replaces one job row and re-sorts the list.
    pub fn upsert_job(&mut self, row: JobRow) {
        let selected_id = self.jobs.get(self.job_selected).map(|job| job.id.clone());
        if let Some(index) = self.jobs.iter().position(|job| job.id == row.id) {
            let mut merged = row;
            if merged.output_total == 0 {
                merged.output_total = self.jobs[index].output_total;
            }
            if merged.is_live() && merged.progress.is_none() {
                merged.progress.clone_from(&self.jobs[index].progress);
            }
            if !merged.is_live() {
                merged.progress = None;
            }
            if merged.started_at.is_none() {
                merged.started_at = self.jobs[index].started_at;
            }
            if merged.finished_at.is_none() {
                merged.finished_at = self.jobs[index].finished_at;
            }
            self.jobs[index] = merged;
        } else {
            self.jobs.push(row);
        }
        self.sort_jobs();
        if let Some(id) = selected_id
            && let Some(index) = self.jobs.iter().position(|job| job.id == id)
        {
            self.job_selected = index;
        }
        self.job_selected = self.job_selected.min(self.jobs.len().saturating_sub(1));
    }
    /// Replaces the visible job snapshot and re-sorts it.
    pub fn set_jobs(&mut self, rows: Vec<JobRow>) {
        let selected_id = self.jobs.get(self.job_selected).map(|row| row.id.clone());
        self.jobs = rows;
        self.sort_jobs();
        if let Some(id) = selected_id
            && let Some(index) = self.jobs.iter().position(|job| job.id == id)
        {
            self.job_selected = index;
        }
        self.job_selected = self.job_selected.min(self.jobs.len().saturating_sub(1));
    }
    /// Drops one job row from the visible snapshot and keeps the selection
    /// on the previously selected row when it survives.
    pub fn remove_job(&mut self, id: &str) {
        let selected_id = self.jobs.get(self.job_selected).map(|job| job.id.clone());
        self.jobs.retain(|job| job.id != id);
        if let Some(index) = selected_id
            .as_deref()
            .and_then(|selected| self.jobs.iter().position(|job| job.id == selected))
        {
            self.job_selected = index;
        }
        self.job_selected = self.job_selected.min(self.jobs.len().saturating_sub(1));
    }
    /// Sorts jobs: live first by `started_at` ascending, terminal after by
    /// `finished_at` descending (same millisecond then `started_at` ascending).
    pub fn sort_jobs(&mut self) {
        self.jobs.sort_by(|left, right| {
            right
                .is_live()
                .cmp(&left.is_live())
                .then_with(|| {
                    if left.is_live() {
                        left.started_at
                            .unwrap_or(i64::MAX)
                            .cmp(&right.started_at.unwrap_or(i64::MAX))
                    } else {
                        right
                            .finished_at
                            .unwrap_or(i64::MIN)
                            .cmp(&left.finished_at.unwrap_or(i64::MIN))
                    }
                })
                .then_with(|| {
                    left.started_at
                        .unwrap_or(i64::MAX)
                        .cmp(&right.started_at.unwrap_or(i64::MAX))
                })
        });
    }
    /// The current live job count (`running` + `stopping`).
    #[must_use]
    pub fn active_job_count(&self) -> usize {
        self.jobs.iter().filter(|job| job.is_live()).count()
    }
}
