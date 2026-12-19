//! Every call `diff` and `docs` make to Git, each a `git` process run in
//! the repository root: a revision resolved to its commit, the merge base
//! of two commits, and a file as a commit has it.

use std::io;
use std::path::Path;
use std::process::{Command, Output};

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("could not run git: {0}")]
    Run(#[source] io::Error),

    #[error("git cannot resolve `{rev}` to a commit")]
    Revision { rev: String },

    #[error("`git {args}` failed: {stderr}")]
    Failed { args: String, stderr: String },
}

fn git(root: &Path, args: &[&str]) -> Result<Output, GitError> {
    Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(GitError::Run)
}

/// A call that exited as it should not, with what it said.
fn failed(args: &[&str], out: &Output) -> GitError {
    GitError::Failed {
        args: args.join(" "),
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    }
}

/// The stdout of a call that has to succeed.
fn stdout_of(root: &Path, args: &[&str]) -> Result<String, GitError> {
    let out = git(root, args)?;
    if !out.status.success() {
        return Err(failed(args, &out));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The full SHA of the commit `rev` names (a tag is peeled to its commit).
pub fn commit(root: &Path, rev: &str) -> Result<String, GitError> {
    let spec = format!("{rev}^{{commit}}");
    let out = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &spec,
        ],
    )?;
    if !out.status.success() {
        return Err(GitError::Revision {
            rev: rev.to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The best common ancestor of two commits, or `None` when they share no
/// history.
pub fn merge_base(root: &Path, a: &str, b: &str) -> Result<Option<String>, GitError> {
    let args = ["merge-base", a, b];
    let out = git(root, &args)?;
    match out.status.code() {
        Some(0) => Ok(Some(
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )),
        // `git merge-base` exits 1 when there is none, and 128 on an error.
        Some(1) => Ok(None),
        _ => Err(failed(&args, &out)),
    }
}

/// The file at `path` (relative to `root`, with `/` separators) as
/// `commit` has it, or `None` when the commit has no file there.
pub fn show(root: &Path, commit: &str, path: &str) -> Result<Option<String>, GitError> {
    let listed = stdout_of(root, &["ls-tree", "--name-only", commit, "--", path])?;
    if listed.trim().is_empty() {
        return Ok(None);
    }
    let blob = format!("{commit}:./{path}");
    stdout_of(root, &["cat-file", "blob", &blob]).map(Some)
}
