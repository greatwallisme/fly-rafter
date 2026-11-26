// Rust guideline compliant 2026-11-26
//! Git working-tree snapshots, tree diffs, and ignore checks (the dsh
//! `git.ts` port).
//!
//! The command runner with the scrubbed environment, the repository
//! location with the private object store, the snapshot writer, and the
//! per-path read primitives.
//!
//! The dsh runner spawns through its subprocess capability; the fr
//! runner drives the same lifecycle directly over the `fr-shell`
//! subprocess seam (the `fr-mcp-core`/`fr-ptc` direct-rlib judgment):
//! one bounded spawn, the managed-range termination ladder, and the
//! in-memory collectors are the same mechanics the wire face serves.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use fr_shell::subprocess::{
    OutputMode, SpawnSpec, StdinMode, Stdio, SubprocessCollect, resolve_executable,
};

/// Milliseconds a git child gets to exit after termination starts (the
/// dsh `TERMINATE_GRACE_MS`, a fixed lifecycle constant).
const TERMINATE_GRACE_MS: f64 = 2_000.0;
/// Retained stderr tail for diagnostics (the dsh `STDERR_TAIL_BYTES`).
const STDERR_TAIL_BYTES: u64 = 16 * 1024;

/// Settled git command facts (the dsh `GitRunResult`); a nonzero exit
/// is a result, not an exception.
#[derive(Debug, Clone)]
pub struct GitRunResult {
    /// Exit code; `None` when the process died from a signal.
    pub exit_code: Option<i32>,
    /// Collected stdout text.
    pub stdout: String,
    /// Collected stderr tail.
    pub stderr: String,
    /// True when stdout exceeded the output cap and lost its head.
    pub truncated: bool,
}

/// Bounds every git command runs under (the dsh `GitLimits`).
#[derive(Debug, Clone, Copy)]
pub struct GitLimits {
    /// Milliseconds before a command is terminated.
    pub timeout_ms: u64,
    /// In-memory stdout cap in bytes.
    pub output_max_bytes: u64,
}

/// Per-command spawn facts (the dsh `GitRunOptions`).
#[derive(Debug)]
pub struct GitRunOptions<'a> {
    /// Working directory for the child.
    pub cwd: &'a str,
    /// Extra environment entries merged over the scrubbed base.
    pub env: &'a [(&'a str, &'a str)],
    /// stdin bytes; `None` leaves fd 0 on `/dev/null`.
    pub stdin: Option<&'a str>,
    /// In-memory stdout cap for this command, replacing the runner's
    /// `output_max_bytes`.
    pub max_bytes: Option<u64>,
}

/// Runs one resolved git executable with scrubbed environment, timeout,
/// and bounded output (the dsh `GitRunner`).
#[derive(Debug, Clone)]
pub struct GitRunner {
    executable: String,
    limits: GitLimits,
}

impl GitRunner {
    /// Wraps one resolved executable (the dsh constructor).
    #[must_use]
    pub const fn new(executable: String, limits: GitLimits) -> Self {
        Self { executable, limits }
    }

    /// The resolved executable path.
    #[must_use]
    pub fn executable(&self) -> &str {
        &self.executable
    }

    /// Resolves the `git` PATH entry (the dsh
    /// `resolveExecutable('git')`; a resolution failure means git is
    /// unavailable).
    ///
    /// # Errors
    ///
    /// The resolver's own refusal family.
    pub fn locate() -> Result<Self, String> {
        let executable = resolve_executable("git")?;
        Ok(Self::new(
            executable,
            GitLimits {
                timeout_ms: 30_000,
                output_max_bytes: 8 * 1024 * 1024,
            },
        ))
    }

    /// Runs `git <args>` to completion (the dsh `run`).
    ///
    /// # Errors
    ///
    /// The command timed out, or cannot spawn.
    pub fn run(&self, args: &[&str], options: &GitRunOptions<'_>) -> Result<GitRunResult, String> {
        let mut extra: HashMap<String, Option<String>> = HashMap::new();
        // The subprocess credential scrub removes ambient GIT_CONFIG
        // entries; the fixed hygiene set pins git's output dialect.
        for (key, value) in [
            ("GIT_CONFIG_COUNT", "0"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("LC_ALL", "C"),
        ] {
            extra.insert(key.to_owned(), Some(value.to_owned()));
        }
        for (key, value) in options.env {
            extra.insert((*key).to_owned(), Some((*value).to_owned()));
        }
        let stdout_cap = options.max_bytes.unwrap_or(self.limits.output_max_bytes);
        let spec = SpawnSpec {
            argv: std::iter::once(self.executable.clone())
                .chain(args.iter().map(|arg| (*arg).to_owned()))
                .collect(),
            cwd: options.cwd.to_owned(),
            stdio: Stdio {
                stdin: options
                    .stdin
                    .map_or(StdinMode::Ignore, |data| StdinMode::Data(data.to_owned())),
                stdout: OutputMode::Collect(SubprocessCollect {
                    max_bytes: stdout_cap,
                    spill: None,
                }),
                stderr: OutputMode::Collect(SubprocessCollect {
                    max_bytes: STDERR_TAIL_BYTES,
                    spill: None,
                }),
            },
            grace_ms: TERMINATE_GRACE_MS,
            env: Some(extra),
        };
        let handle = fr_shell::subprocess::spawn(&spec, None)?;
        // The timeout ladder: a bounded wait, then the managed-range
        // termination (the dsh AbortSignal.timeout + graceMs pair).
        let deadline = Instant::now() + Duration::from_millis(self.limits.timeout_ms);
        let settled = handle.wait_for_exit(Some(deadline));
        if !settled {
            handle.terminate();
            let _ = handle.wait_for_exit(Some(Instant::now() + Duration::from_millis(2_000)));
            return Err(format!(
                "git {} timed out after {}ms",
                args.join(" "),
                self.limits.timeout_ms
            ));
        }
        let outcome = handle.done()?;
        let stdout_read = handle
            .stdout_collector()
            .map(|collector| collector.read_from(0));
        let stderr = handle
            .stderr_collector()
            .map(|collector| collector.read_from(0).text)
            .unwrap_or_default();
        let (stdout, truncated) =
            stdout_read.map_or_else(|| (String::new(), false), |read| (read.text, read.lossy));
        Ok(GitRunResult {
            exit_code: outcome.exit_code,
            stdout,
            stderr,
            truncated,
        })
    }
}

/// Rejects a failed command with its stderr (the dsh `ok` helper).
///
/// # Errors
///
/// `<what> failed: <stderr>` for a nonzero exit.
pub fn ok(result: GitRunResult, what: &str) -> Result<GitRunResult, String> {
    if result.exit_code != Some(0) {
        return Err(format!("{} failed: {}", what, result.stderr.trim()));
    }
    Ok(result)
}

/// The repository enclosing a session working directory and the private
/// directory its snapshots write to (the dsh `GitWorkspace`).
#[derive(Debug, Clone)]
pub struct GitWorkspace {
    /// Repository top-level directory, the root every diff path is
    /// relative to.
    pub root: String,
    /// Absolute git directory holding the repository's index.
    pub git_dir: String,
    /// Private directory holding the snapshot object store and each
    /// snapshot's scratch index.
    pub scratch: String,
    /// Environment that routes object writes to the private store and
    /// object reads through the repository's store.
    pub env: Vec<(String, String)>,
    /// Work-tree paths a snapshot must skip: the private directory when
    /// a temporary root lies inside the work tree.
    pub excludes: Vec<String>,
}

/// Locates the repository enclosing a working directory and prepares the
/// private directory its snapshots write to (the dsh
/// `locateGitWorkspace`).
///
/// The repository's own object store is attached read-only as an
/// alternate, so snapshots read committed content from it and write
/// nothing into it. A directory outside any repository yields `None`;
/// any other git failure is an error.
///
/// # Errors
///
/// Any git failure other than the not-a-repository answer.
pub fn locate_git_workspace(
    git: &GitRunner,
    cwd: &str,
    scratch: &str,
) -> Result<Option<GitWorkspace>, String> {
    let found = git.run(
        &[
            "rev-parse",
            "--show-toplevel",
            "--absolute-git-dir",
            "--git-path",
            "objects",
        ],
        &GitRunOptions {
            cwd,
            env: &[],
            stdin: None,
            max_bytes: None,
        },
    )?;
    if found.exit_code == Some(128) && found.stderr.to_lowercase().contains("not a git repository")
    {
        return Ok(None);
    }
    let lines: Vec<String> = crate::git::ok(found, "git rev-parse")?
        .stdout
        .lines()
        .map(|line| crate::paths::resolve_lexical(cwd, line))
        .collect();
    let [root, git_dir, repository_objects] = lines.as_slice() else {
        return Err("git rev-parse output is incomplete".to_owned());
    };
    // git reports the canonical root; compare the private directory in
    // the same spelling.
    let directory = crate::paths::canonical_path(scratch);
    let objects = std::path::Path::new(&directory)
        .join("objects")
        .to_string_lossy()
        .into_owned();
    std::fs::create_dir_all(&objects).map_err(|error| error.to_string())?;
    let excludes = if crate::paths::is_inside(root, &directory) {
        vec![crate::paths::to_posix(
            std::path::Path::new(&directory)
                .strip_prefix(std::path::Path::new(root))
                .map_err(|error| error.to_string())?
                .to_string_lossy()
                .as_ref(),
        )]
    } else {
        Vec::new()
    };
    let env = vec![
        ("GIT_OBJECT_DIRECTORY".to_owned(), objects),
        (
            "GIT_ALTERNATE_OBJECT_DIRECTORIES".to_owned(),
            repository_objects.clone(),
        ),
    ];
    Ok(Some(GitWorkspace {
        root: root.clone(),
        git_dir: git_dir.clone(),
        scratch: directory,
        env,
        excludes,
    }))
}

/// Writes the complete work tree as a tree object through a private
/// index seeded from the repository's index (the dsh `snapshotTree`).
///
/// Untracked and modified files are included; ignored ones are not. New
/// blobs and the tree land in the private object store; the
/// repository's index, object store, work tree, and refs stay unchanged,
/// and an in-progress merge keeps its unmerged entries.
///
/// # Errors
///
/// Any git failure except the skipped-unreadable exit 1.
pub fn snapshot_tree(git: &GitRunner, workspace: &GitWorkspace) -> Result<String, String> {
    let scratch = mkdtemp(&workspace.scratch, "index-")?;
    let result = (|| -> Result<String, String> {
        let index = std::path::Path::new(&scratch)
            .join("index")
            .to_string_lossy()
            .into_owned();
        // A repository without an index yet (fresh `git init`) starts
        // from scratch.
        if let Err(error) = std::fs::copy(
            std::path::Path::new(&workspace.git_dir).join("index"),
            &index,
        ) && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(error.to_string());
        }
        let mut env = workspace.env.clone();
        env.push(("GIT_INDEX_FILE".to_owned(), index));
        let env_refs: Vec<(&str, &str)> = env
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        // `--ignore-errors` skips unreadable files and reports them
        // through exit code 1; the index is still complete.
        let mut add_args: Vec<&str> = vec!["add", "--all", "--ignore-errors"];
        let pathspec_storage: Vec<String> = if workspace.excludes.is_empty() {
            Vec::new()
        } else {
            let mut paths = vec![String::from(".")];
            paths.extend(
                workspace
                    .excludes
                    .iter()
                    .map(|path| format!(":(exclude){path}")),
            );
            paths
        };
        let pathspec_refs: Vec<&str> = pathspec_storage.iter().map(String::as_str).collect();
        add_args.extend(pathspec_refs);
        let added = git.run(
            &add_args,
            &GitRunOptions {
                cwd: &workspace.root,
                env: &env_refs,
                stdin: None,
                max_bytes: None,
            },
        )?;
        if added.exit_code != Some(1) {
            crate::git::ok(added, &format!("git add in {}", workspace.root))?;
        }
        let written = git.run(
            &["write-tree"],
            &GitRunOptions {
                cwd: &workspace.root,
                env: &env_refs,
                stdin: None,
                max_bytes: None,
            },
        )?;
        Ok(crate::git::ok(written, "git write-tree")?
            .stdout
            .trim()
            .to_owned())
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

/// A blob one snapshot tree holds at a path (the dsh `TreeBlob`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeBlob {
    /// Object id.
    pub oid: String,
    /// Object size in bytes.
    pub size: u64,
}

/// The blob a snapshot tree holds at one path (the dsh `treeBlob`):
/// `None` when the tree holds nothing at the path or holds a gitlink or
/// tree there.
///
/// # Errors
///
/// The ls-tree failure.
pub fn tree_blob(
    git: &GitRunner,
    workspace: &GitWorkspace,
    tree: &str,
    path: &str,
) -> Result<Option<TreeBlob>, String> {
    let mut env = workspace.env.clone();
    env.push(("GIT_LITERAL_PATHSPECS".to_owned(), "1".to_owned()));
    let env_refs: Vec<(&str, &str)> = env
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    // The path is a pathspec; literal matching keeps `*`, `?`, and `[`
    // in a file name from selecting another entry.
    let result = crate::git::ok(
        git.run(
            &["ls-tree", "-z", "-l", tree, "--", path],
            &GitRunOptions {
                cwd: &workspace.root,
                env: &env_refs,
                stdin: None,
                max_bytes: None,
            },
        )?,
        "git ls-tree",
    )?;
    let entry = result.stdout.split('\0').next().unwrap_or_default();
    let Some(regex_match) = match_ls_tree(entry) else {
        return Ok(None);
    };
    if regex_match.mode_kind != "blob" {
        return Ok(None);
    }
    Ok(Some(TreeBlob {
        oid: regex_match.oid,
        size: regex_match.size,
    }))
}

/// One parsed `ls-tree -z` row's relevant fields.
struct LsTreeMatch {
    mode_kind: String,
    oid: String,
    size: u64,
}

/// Parses one `ls-tree -z -l` row (the dsh
/// `/^\d+ (\S+) ([0-9a-f]+) +(\d+)\t/` regex): `<mode> <kind> <oid>
/// <size>\t<path>`.
fn match_ls_tree(entry: &str) -> Option<LsTreeMatch> {
    let tab = entry.find('\t')?;
    let head = &entry[..tab];
    let mut fields = head.split(' ').filter(|field| !field.is_empty());
    let mode = fields.next()?;
    if mode.parse::<u64>().is_err() {
        return None;
    }
    let mode_kind = fields.next()?.to_owned();
    let oid = fields.next()?.to_owned();
    if oid.is_empty() || !oid.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let size_text = fields.next()?;
    // `ls-tree -l` prints `-` for a non-blob size (trees and commits).
    let size = if size_text == "-" {
        0
    } else {
        size_text.parse::<u64>().ok()?
    };
    Some(LsTreeMatch {
        mode_kind,
        oid,
        size,
    })
}

/// The text of one blob whose size [`tree_blob`] reported within the cap
/// (the dsh `blobText`).
///
/// # Errors
///
/// The cat-file failure, or the (immutable-blob) cap excess.
pub fn blob_text(
    git: &GitRunner,
    workspace: &GitWorkspace,
    oid: &str,
    max_bytes: u64,
) -> Result<String, String> {
    let result = crate::git::ok(
        git.run(
            &["cat-file", "blob", oid],
            &GitRunOptions {
                cwd: &workspace.root,
                env: &workspace.env_refs(),
                stdin: None,
                max_bytes: Some(max_bytes),
            },
        )?,
        "git cat-file",
    )?;
    // Callers size the blob with tree_blob first; a blob is immutable,
    // so the cap cannot be exceeded here.
    if result.truncated {
        return Err(format!("blob {oid} exceeds {max_bytes} bytes"));
    }
    Ok(result.stdout)
}

/// Per-file line counts between two snapshot trees, with renames
/// detected (the dsh `diffTrees`).
///
/// # Errors
///
/// The git failure, or the output cap excess.
pub fn diff_trees(
    git: &GitRunner,
    workspace: &GitWorkspace,
    before: &str,
    after: &str,
) -> Result<Vec<crate::numstat::NumstatEntry>, String> {
    if before == after {
        return Ok(Vec::new());
    }
    let result = crate::git::ok(
        git.run(
            &["diff-tree", "-r", "-M", "-z", "--numstat", before, after],
            &GitRunOptions {
                cwd: &workspace.root,
                env: &workspace.env_refs(),
                stdin: None,
                max_bytes: None,
            },
        )?,
        "git diff-tree",
    )?;
    if result.truncated {
        return Err("git diff-tree output exceeded the configured cap".to_owned());
    }
    crate::numstat::parse_numstat(&result.stdout)
}

/// Work-tree directories the index records as gitlinks (the dsh
/// `gitlinkPaths`): nested repositories and submodules, whose contents
/// snapshots never descend into and `check-ignore` refuses to classify.
///
/// # Errors
///
/// The ls-files failure.
pub fn gitlink_paths(
    git: &GitRunner,
    workspace: &GitWorkspace,
) -> Result<std::collections::BTreeSet<String>, String> {
    let result = crate::git::ok(
        git.run(
            &["ls-files", "-z", "--stage"],
            &GitRunOptions {
                cwd: &workspace.root,
                env: &workspace.env_refs(),
                stdin: None,
                max_bytes: None,
            },
        )?,
        "git ls-files",
    )?;
    let mut links = std::collections::BTreeSet::new();
    for entry in result.stdout.split('\0') {
        if let Some(rest) = entry.strip_prefix("160000 ")
            && let Some(tab) = rest.find('\t')
        {
            links.insert(rest[tab + 1..].to_owned());
        }
    }
    Ok(links)
}

/// The subset of work-tree paths that the repository ignores (the dsh
/// `ignoredPaths`). Tracked files are never reported, so a tracked file
/// matching an ignore pattern still counts as covered by snapshots.
///
/// # Errors
///
/// The check-ignore failure.
pub fn ignored_paths(
    git: &GitRunner,
    workspace: &GitWorkspace,
    paths: &[String],
) -> Result<std::collections::BTreeSet<String>, String> {
    if paths.is_empty() {
        return Ok(std::collections::BTreeSet::new());
    }
    let mut stdin = paths.join("\0");
    stdin.push('\0');
    let result = git.run(
        &["check-ignore", "-z", "--stdin"],
        &GitRunOptions {
            cwd: &workspace.root,
            env: &workspace.env_refs(),
            stdin: Some(stdin.as_str()),
            max_bytes: None,
        },
    )?;
    if result.exit_code == Some(1) {
        return Ok(std::collections::BTreeSet::new());
    }
    Ok(crate::git::ok(result, "git check-ignore")?
        .stdout
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(std::borrow::ToOwned::to_owned)
        .collect())
}

impl GitWorkspace {
    /// The environment as reference pairs (the runner's option shape).
    fn env_refs(&self) -> Vec<(&str, &str)> {
        self.env
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect()
    }
}

/// Creates one unique child directory under `base` (the dsh
/// `mkdtemp(prefix)`).
fn mkdtemp(base: &str, prefix: &str) -> Result<String, String> {
    for _ in 0..64 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or_default();
        let candidate = std::path::Path::new(base)
            .join(format!("{prefix}{nanos:x}-{}", std::process::id()))
            .to_string_lossy()
            .into_owned();
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Err(format!("mkdtemp under {base} exhausted its attempts"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_with_commits(tag: &str) -> (String, String) {
        let base = std::env::temp_dir().join(format!(
            "fr-changes-git-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&base).expect("scratch dir creates");
        let root = base.join("repo");
        std::fs::create_dir_all(&root).expect("repo dir creates");
        let env = [
            ("GIT_AUTHOR_NAME", "t"),
            ("GIT_AUTHOR_EMAIL", "t@t"),
            ("GIT_COMMITTER_NAME", "t"),
            ("GIT_COMMITTER_EMAIL", "t@t"),
        ];
        let run = |args: &[&str], cwd: &str| {
            let runner = GitRunner::locate().expect("git resolves");
            runner
                .run(
                    args,
                    &GitRunOptions {
                        cwd,
                        env: &env,
                        stdin: None,
                        max_bytes: None,
                    },
                )
                .expect("git runs")
        };
        let root_text = root.to_string_lossy().into_owned();
        assert_eq!(run(&["init", "-q"], &root_text).exit_code, Some(0));
        std::fs::write(std::path::Path::new(&root).join("a.txt"), "one\n").expect("a writes");
        assert_eq!(run(&["add", "."], &root_text).exit_code, Some(0));
        assert_eq!(
            run(&["commit", "-q", "-m", "init"], &root_text).exit_code,
            Some(0)
        );
        (root_text, base.to_string_lossy().into_owned())
    }

    #[test]
    fn locate_finds_a_repo_and_reports_none_outside() {
        let (root, base) = repo_with_commits("locate");
        let runner = GitRunner::locate().expect("git resolves");
        let workspace = locate_git_workspace(&runner, &root, &base)
            .expect("locate succeeds")
            .expect("the repo is found");
        assert_eq!(workspace.root, root);
        assert!(workspace.git_dir.contains(".git"));
        assert!(
            workspace
                .env
                .iter()
                .any(|(key, _)| key == "GIT_OBJECT_DIRECTORY")
        );
        let outside = locate_git_workspace(&runner, &base, &base).expect("locate succeeds");
        assert!(outside.is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn snapshot_and_diff_track_a_change() {
        let (root, base) = repo_with_commits("snapshot");
        let runner = GitRunner::locate().expect("git resolves");
        let workspace = locate_git_workspace(&runner, &root, &base)
            .expect("locate")
            .expect("repo");
        let before = snapshot_tree(&runner, &workspace).expect("snapshot writes");
        std::fs::write(std::path::Path::new(&root).join("a.txt"), "one\ntwo\n")
            .expect("a rewrites");
        std::fs::write(std::path::Path::new(&root).join("b.txt"), "new\n").expect("b writes");
        let after = snapshot_tree(&runner, &workspace).expect("second snapshot");
        assert_ne!(before, after);
        let entries = diff_trees(&runner, &workspace, &before, &after).expect("diff runs");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].path, "a.txt");
        assert_eq!(entries[0].added, 1);
        assert_eq!(entries[1].path, "b.txt");
        // A snapshot reads back through the blob face.
        let blob = tree_blob(&runner, &workspace, &before, "a.txt")
            .expect("tree blob")
            .expect("blob");
        assert_eq!(blob.size, 4);
        let text = blob_text(&runner, &workspace, &blob.oid, 1024).expect("blob reads");
        assert_eq!(text, "one\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn snapshots_stay_off_the_repository_object_store_and_index() {
        let (root, base) = repo_with_commits("private");
        let runner = GitRunner::locate().expect("git resolves");
        let workspace = locate_git_workspace(&runner, &root, &base)
            .expect("locate")
            .expect("repo");
        let _ = snapshot_tree(&runner, &workspace).expect("snapshot writes");
        std::fs::write(std::path::Path::new(&root).join("a.txt"), "changed\n").expect("a rewrites");
        let after = snapshot_tree(&runner, &workspace).expect("second snapshot");
        // The snapshot pair tracks the working tree (the uncommitted
        // change moves `after`), and the repository's own HEAD tree is
        // untouched by the snapshot writes (the private object store
        // never contaminates it; content-addressed equality means an
        // unchanged work tree legitimately shares HEAD's tree id, so
        // `before == HEAD` is fine and only `after != HEAD` proves the
        // tracking).
        let committed = runner
            .run(
                &["rev-parse", "HEAD^{tree}"],
                &GitRunOptions {
                    cwd: &root,
                    env: &[],
                    stdin: None,
                    max_bytes: None,
                },
            )
            .expect("rev-parse runs");
        assert_ne!(committed.stdout.trim(), after);
        // The repository index still names the committed content (the
        // staged blob of a.txt equals the init commit's).
        let staged = runner
            .run(
                &["ls-files", "-s", "a.txt"],
                &GitRunOptions {
                    cwd: &root,
                    env: &[],
                    stdin: None,
                    max_bytes: None,
                },
            )
            .expect("ls-files runs");
        let committed_blob = runner
            .run(
                &["ls-tree", "HEAD", "a.txt"],
                &GitRunOptions {
                    cwd: &root,
                    env: &[],
                    stdin: None,
                    max_bytes: None,
                },
            )
            .expect("ls-tree runs");
        let staged_oid = staged
            .stdout
            .split(' ')
            .nth(1)
            .unwrap_or_default()
            .to_owned();
        let committed_oid = committed_blob
            .stdout
            .split('\t')
            .next()
            .unwrap_or_default()
            .split(' ')
            .nth(2)
            .unwrap_or_default()
            .to_owned();
        assert_eq!(staged_oid, committed_oid);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn gitlinks_and_ignored_paths_classify() {
        let (root, base) = repo_with_commits("ignore");
        let runner = GitRunner::locate().expect("git resolves");
        std::fs::write(
            std::path::Path::new(&root).join(".gitignore"),
            "ignored.txt\n",
        )
        .expect("gitignore writes");
        std::fs::write(std::path::Path::new(&root).join("ignored.txt"), "x\n")
            .expect("ignored writes");
        std::fs::write(std::path::Path::new(&root).join("kept.txt"), "y\n").expect("kept writes");
        let workspace = locate_git_workspace(&runner, &root, &base)
            .expect("locate")
            .expect("repo");
        let ignored = ignored_paths(
            &runner,
            &workspace,
            &["ignored.txt".to_owned(), "kept.txt".to_owned()],
        )
        .expect("check-ignore runs");
        assert!(ignored.contains("ignored.txt"));
        assert!(!ignored.contains("kept.txt"));
        let links = gitlink_paths(&runner, &workspace).expect("ls-files runs");
        assert!(links.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ls_tree_rows_parse_like_the_dsh_regex() {
        let matched = match_ls_tree("100644 blob 0123abcd 4\ta.txt");
        assert!(matched.is_some());
        let matched = matched.expect("row parses");
        assert_eq!(matched.mode_kind, "blob");
        assert_eq!(matched.oid, "0123abcd");
        assert_eq!(matched.size, 4);
        assert!(match_ls_tree("160000 commit deadbeef 0\tsub").is_some());
        assert!(match_ls_tree("040000 tree deadbeef -\tsub").is_some());
        assert!(match_ls_tree("garbage").is_none());
    }
}
