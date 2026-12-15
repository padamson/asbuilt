// Shared fixtures for the integration tests. One copy here, so every test
// builds the same fixture; a helper duplicated across test files drifts,
// and each drift is a flake.
//
// Not every test file uses every helper, and each file is its own crate.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use tempfile::TempDir;

/// A scratch directory that is deleted when the fixture is dropped,
/// whether the test passed or panicked. The `TempDir` field is what ties
/// cleanup to the struct; `tempfile::tempdir()?.path()` in one expression
/// is a path to a directory that was deleted at the end of the statement.
pub struct Workspace {
    _tmp: TempDir,
    root: PathBuf,
}

impl Workspace {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().expect("create a temp dir");
        let root = tmp.path().to_path_buf();
        Self { _tmp: tmp, root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Write `contents` to `name` under the workspace and return its path.
    /// `name` is relative and stays inside the workspace, or the cleanup
    /// guarantee is void: an absolute or `..` path would be written for
    /// real and left behind.
    pub fn write(&self, name: &str, contents: &str) -> PathBuf {
        let rel = Path::new(name);
        assert!(
            rel.is_relative()
                && !rel
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir)),
            "fixture path must stay inside the workspace; got {name}"
        );
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&path, contents).expect("write fixture file");
        path
    }

    /// Append `extra` to the existing file `name` under the workspace.
    pub fn append(&self, name: &str, extra: &str) {
        let path = self.root.join(name);
        let mut body = fs::read_to_string(&path).expect("read fixture file");
        body.push_str(extra);
        fs::write(&path, body).expect("write fixture file");
    }
}

impl Workspace {
    /// Copy a directory tree into the workspace root, skipping any
    /// `target` directory, so a test can modify a fixture without
    /// touching the committed one.
    pub fn copy_from(&self, source: &Path) {
        self.copy_into(source, "");
    }

    /// Copy a directory tree into `dir` under the workspace (created if
    /// need be), skipping any `target` directory.
    pub fn copy_into(&self, source: &Path, dir: &str) {
        fn copy_dir(from: &Path, to: &Path) {
            fs::create_dir_all(to).expect("create dir");
            for entry in fs::read_dir(from).expect("read dir") {
                let entry = entry.expect("dir entry");
                let name = entry.file_name();
                if name == "target" {
                    continue;
                }
                let dest = to.join(&name);
                if entry.file_type().expect("file type").is_dir() {
                    copy_dir(&entry.path(), &dest);
                } else {
                    fs::copy(entry.path(), &dest).expect("copy file");
                }
            }
        }
        copy_dir(source, &self.root.join(dir));
    }
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new()
    }
}

/// `cmd` cut off from the Git around the test: no inherited `GIT_*`
/// variable, and no global or system config. The pre-commit hook runs
/// the suite from inside `git commit`, which sets `GIT_INDEX_FILE` to
/// the real repository's index; a scratch repository's `git add` that
/// inherited it would write there.
pub fn isolated_from_git(cmd: &mut Command) -> &mut Command {
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(name);
        }
    }
    cmd.env("GIT_CONFIG_NOSYSTEM", "1").env(
        "GIT_CONFIG_GLOBAL",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
    )
}

/// A Git repository on `main` in a scratch directory, for the commands
/// that read the model at a revision.
pub struct GitRepo {
    ws: Workspace,
}

impl GitRepo {
    pub fn new() -> Self {
        let repo = Self {
            ws: Workspace::new(),
        };
        repo.git(&["init", "--quiet", "--initial-branch=main"]);
        repo
    }

    pub fn workspace(&self) -> &Workspace {
        &self.ws
    }

    pub fn root(&self) -> &Path {
        self.ws.root()
    }

    /// Run `git` in the repository, fail the test on a non-zero exit, and
    /// return its stdout, trimmed.
    pub fn git(&self, args: &[&str]) -> String {
        let out = isolated_from_git(&mut Command::new("git"))
            .current_dir(self.root())
            .env("GIT_AUTHOR_NAME", "asbuilt tests")
            .env("GIT_AUTHOR_EMAIL", "tests@asbuilt.invalid")
            .env("GIT_COMMITTER_NAME", "asbuilt tests")
            .env("GIT_COMMITTER_EMAIL", "tests@asbuilt.invalid")
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Commit everything in the working tree and return the commit's SHA.
    pub fn commit_all(&self, message: &str) -> String {
        self.git(&["add", "--all"]);
        self.git(&[
            "commit",
            "--quiet",
            "--no-verify",
            "--no-gpg-sign",
            "--allow-empty",
            "-m",
            message,
        ]);
        self.git(&["rev-parse", "HEAD"])
    }
}

impl Default for GitRepo {
    fn default() -> Self {
        Self::new()
    }
}

/// Why a poll gave up.
#[derive(Debug)]
pub enum PollError<E> {
    /// The probe failed; this is not "not yet", it is a failure now.
    Probe(E),
    /// The deadline passed. Carries what was being waited for and how
    /// long, so the failure reads without a rerun.
    Deadline { what: String, waited: Duration },
}

/// The replacement for a sleep before an assertion. `probe` returns
/// `Ok(None)` for "keep waiting", `Ok(Some(value))` for done, and `Err`
/// for a failure that should stop the poll immediately.
pub fn poll_until<T, E, F>(what: &str, timeout: Duration, mut probe: F) -> Result<T, PollError<E>>
where
    F: FnMut() -> Result<Option<T>, E>,
{
    let start = Instant::now();
    loop {
        if let Some(value) = probe().map_err(PollError::Probe)? {
            return Ok(value);
        }
        let waited = start.elapsed();
        if waited >= timeout {
            return Err(PollError::Deadline {
                what: what.to_string(),
                waited,
            });
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
