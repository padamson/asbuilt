//! The subcommands, as functions that return an exit code, so the binary
//! is a thin `main` and the tests can drive each path. `survey`, `check`,
//! `conform`, and `diff` need no Node (`diff` runs `git`); `validate`,
//! `export json` and `render` shell out to the pinned LikeC4 (and `render`
//! to its WebAssembly Graphviz).

use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use std::collections::{BTreeMap, BTreeSet};

use asbuilt_core::docs::{DocsOptions, GENERATOR_META_PREFIX, generate};
use asbuilt_core::svg::ViewSource;
use asbuilt_core::{
    Change, ColorScheme, Config, EmitOptions, Frontend, Model, Outcome, compare, emit, summarize,
};
use asbuilt_rust::RustFrontend;

use crate::changes;
use crate::diff::{self, Comparison};
use crate::element_json;
use crate::git::{self, GitError};
use crate::likec4::{self, LikeC4Error};

pub const EXIT_OK: i32 = 0;
/// The committed model no longer matches a fresh survey, or LikeC4
/// rejects the model directory.
pub const EXIT_DRIFT: i32 = 1;
/// The code breaks a rule of a declared architecture; the same code as
/// [`EXIT_DRIFT`], named for what `conform` reports.
pub const EXIT_VIOLATION: i32 = EXIT_DRIFT;
/// Anything else that went wrong.
pub const EXIT_ERROR: i32 = 2;

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error(transparent)]
    Core(#[from] asbuilt_core::Error),

    #[error("writing {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("reading {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("no model at {path}; run `asbuilt survey` to create it")]
    NoModel { path: PathBuf },

    #[error(
        "output directory {path} has an index.html, stylesheet, container page or copied SVG that `asbuilt docs` did not write; move it or pass --force to replace it"
    )]
    OutputNotOurs { path: PathBuf },

    #[error(
        "no asbuilt.toml at {path}; `asbuilt conform` checks what its [conform] table declares (an empty [conform] checks for cycles among modules alone)"
    )]
    NoConfig { path: PathBuf },

    #[error(
        "{path} has no [conform] table; add one for `asbuilt conform` to check (an empty [conform] checks for cycles among modules alone)"
    )]
    NoConformTable { path: PathBuf },

    #[error(
        "{path}: [conform] declares no architecture and sets cycles = \"off\", so `asbuilt conform` has nothing to check; declare an architecture or drop cycles = \"off\""
    )]
    NothingToCheck { path: PathBuf },

    /// A `[conform]` that cannot be checked, with the file it is in.
    #[error("{path}: {source}")]
    Conform {
        path: PathBuf,
        #[source]
        source: Box<asbuilt_core::Error>,
    },

    #[error(transparent)]
    LikeC4(#[from] LikeC4Error),

    #[error(transparent)]
    Git(#[from] GitError),

    #[error("`{arg}` is not a range; `asbuilt diff` compares <a>..<b> or <a>...<b>")]
    NotARange { arg: String },

    /// Neither revision has the model; `from` and `to` name them as the
    /// message reads them (`` `main` ``, or the merge base of two).
    #[error("no model at {path} in {from} or in {to}")]
    NoModelAtEither {
        path: PathBuf,
        from: String,
        to: String,
    },

    #[error(
        "`{from}` and `{to}` share no history, so `{from}...{to}` has no merge base to compare from"
    )]
    NoMergeBase { from: String, to: String },

    #[error("`asbuilt diff` reads the model from Git under the root, and {path} is outside it")]
    ModelOutsideRoot { path: PathBuf },
}

/// The config every command reads, refused before the command does
/// anything when it pins another release or has a top-level entry no
/// front-end claims.
fn load_config(root: &Path, config_path: Option<&Path>) -> Result<Config, CliError> {
    let config = Config::load_for(root, config_path, env!("CARGO_PKG_VERSION"))?;
    config.check_tables(&[RustFrontend.name()])?;
    if let Some(conform) = &config.conform {
        conform.validate().map_err(|source| CliError::Conform {
            path: config.file_path(),
            source: Box::new(source),
        })?;
    }
    Ok(config)
}

fn slashes(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// `root` canonicalized, with the Windows verbatim prefix dropped.
fn canonical_root(root: &Path) -> Result<PathBuf, CliError> {
    let canonical = root.canonicalize().map_err(|source| CliError::Read {
        path: root.to_path_buf(),
        source,
    })?;
    let text = canonical.to_string_lossy();
    Ok(PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text)))
}

/// The root directory's own name, for a title or a verdict; `asbuilt` for
/// a root with none (`/`).
fn root_name(root: &Path) -> Result<String, CliError> {
    Ok(canonical_root(root)?
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "asbuilt".to_string()))
}

/// Canonicalize the deepest ancestor of `path` that exists and re-append
/// the rest, so an output file that is not written yet still compares
/// against the canonical root (`/tmp` is a symlink on macOS).
fn canonicalize_partial(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_os_string());
                existing = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
    let Ok(canonical) = existing.canonicalize() else {
        return path.to_path_buf();
    };
    let text = canonical.to_string_lossy();
    let mut out = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text));
    for name in tail.into_iter().rev() {
        out.push(name);
    }
    out
}

/// Resolve `.` and `..` lexically, for a path that may not exist yet.
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// The `link` prefix that takes a file in `out_dir` back to `root`:
/// `../` per directory below the common ancestor, then the root's own
/// path below it; `./` when the file sits at the root.
fn link_prefix(out_dir: &Path, root: &Path) -> String {
    let out: Vec<Component> = out_dir.components().collect();
    let base: Vec<Component> = root.components().collect();
    let common = out
        .iter()
        .zip(base.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let mut prefix = "../".repeat(out.len() - common);
    for component in &base[common..] {
        prefix.push_str(&component.as_os_str().to_string_lossy());
        prefix.push('/');
    }
    if prefix.is_empty() {
        "./".to_string()
    } else {
        prefix
    }
}

/// Where the model goes and how its links get back to the root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputTarget {
    /// The path as shown in messages and the diff header: relative to
    /// the root when under it, otherwise absolute.
    pub label: String,
    /// The path relative to the root, with `/` separators; `None` when it
    /// is not under the root.
    pub relative: Option<String>,
    pub path: PathBuf,
    pub link_prefix: String,
}

/// The `-o` override (relative to the root, or absolute) or the config's
/// path, resolved against the canonical root so `..`, symlinks and a
/// `.` root all count directories correctly.
pub fn output_target(
    root: &Path,
    config: &Config,
    override_path: Option<&Path>,
) -> Result<OutputTarget, CliError> {
    let root = canonical_root(root)?;
    let requested = override_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(&config.output.path));
    // `join` keeps an absolute `requested` as is.
    let path = canonicalize_partial(&normalize_lexically(&root.join(requested)));
    let out_dir = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.clone());
    let relative = path.strip_prefix(&root).ok().map(slashes);
    Ok(OutputTarget {
        label: relative
            .clone()
            .unwrap_or_else(|| path.to_string_lossy().into_owned()),
        relative,
        link_prefix: link_prefix(&out_dir, &root),
        path,
    })
}

/// A fresh model of `root` with every front-end this binary carries.
pub fn survey_model(root: &Path, config: &Config) -> Result<Model, CliError> {
    Ok(asbuilt_core::survey(root, config, &frontends())?)
}

/// Every front-end this CLI carries.
fn frontends() -> [&'static dyn Frontend; 1] {
    [&RustFrontend]
}

/// The front-ends that read `root`.
fn detected(root: &Path) -> Vec<&'static dyn Frontend> {
    frontends()
        .into_iter()
        .filter(|frontend| frontend.detect(root))
        .collect()
}

/// What a kind is called in the surveyed language: the word of the first
/// of `detected` that has one, else the kind.
fn noun(detected: &[&dyn Frontend], kind: &str) -> String {
    detected
        .iter()
        .find_map(|frontend| frontend.noun(kind))
        .unwrap_or(kind)
        .to_string()
}

/// Write the model at the configured (or overridden) path, creating
/// parent directories. Prints nothing on success.
pub fn survey(
    root: &Path,
    config_path: Option<&Path>,
    override_path: Option<&Path>,
) -> Result<i32, CliError> {
    let config = load_config(root, config_path)?;
    let target = output_target(root, &config, override_path)?;
    let model = survey_model(root, &config)?;
    let text = emit(
        &model,
        &EmitOptions {
            link_prefix: target.link_prefix,
            theme: config.light_theme(),
        },
    );
    let path = target.path;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| CliError::Write {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    std::fs::write(&path, text).map_err(|source| CliError::Write { path, source })?;
    Ok(EXIT_OK)
}

/// A fresh survey against the committed model: the model, the verdict,
/// and both texts, for `check` to say what changed.
struct Drift {
    model: Model,
    outcome: Outcome,
    committed: String,
    fresh: String,
}

/// A fresh survey of `root` and how it compares with the committed
/// model: the shared half of `check` and `docs`. Errors name the
/// root-relative label, which is what the user configured and reads the
/// same on every platform.
fn drift(root: &Path, config: &Config, target: &OutputTarget) -> Result<Drift, CliError> {
    let rel = &target.label;
    let committed = std::fs::read_to_string(&target.path).map_err(|source| {
        if source.kind() == io::ErrorKind::NotFound {
            CliError::NoModel {
                path: PathBuf::from(rel),
            }
        } else {
            CliError::Read {
                path: PathBuf::from(rel),
                source,
            }
        }
    })?;
    let model = survey_model(root, config)?;
    let fresh = emit(
        &model,
        &EmitOptions {
            link_prefix: target.link_prefix.clone(),
            theme: config.light_theme(),
        },
    );
    let outcome = compare(&committed, &fresh, rel);
    Ok(Drift {
        model,
        outcome,
        committed,
        fresh,
    })
}

/// Survey in memory and compare with the committed model. As text: on
/// drift, the unified diff on `out` (nothing else, so it pipes as a
/// patch) and what changed with the verdict on `err`; when current, a
/// line saying so on `out`. As JSON: one object on `out` and nothing on
/// `err`. The exit code is the same either way.
pub fn check(
    root: &Path,
    config_path: Option<&Path>,
    format: Format,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32, CliError> {
    let config = load_config(root, config_path)?;
    let target = output_target(root, &config, None)?;
    let rel = target.label.clone();
    let drift = drift(root, &config, &target)?;
    let detected = detected(root);
    let noun = |kind: &str| noun(&detected, kind);
    let (changes, code) = match &drift.outcome {
        Outcome::Current => (Some(Vec::new()), EXIT_OK),
        Outcome::Drift(_) => (summarize(&drift.committed, &drift.fresh), EXIT_DRIFT),
    };
    match (format, &drift.outcome) {
        (Format::Json, outcome) => {
            let report = report(&rel, outcome, changes.as_deref(), &noun);
            let _ = writeln!(out, "{report:#}");
        }
        (Format::Text, Outcome::Current) => {
            let _ = writeln!(out, "{rel} is current");
        }
        (Format::Text, Outcome::Drift(diff)) => {
            let _ = write!(out, "{diff}");
            for line in summary(&rel, changes.as_deref(), &noun) {
                let _ = writeln!(err, "{line}");
            }
            let _ = writeln!(
                err,
                "asbuilt: {rel} is stale; run `asbuilt survey` and commit the result"
            );
        }
    }
    Ok(code)
}

/// Survey in memory and check the fresh model against each architecture
/// under `[conform]`, and for cycles among sibling modules (with a
/// `[conform]` that declares no architecture, the cycle check alone; with
/// no `[conform]` table, or one that leaves nothing to check, an error,
/// so a run that checked nothing cannot pass). The committed model is not
/// read: a stale one is `check`'s to report. As text: the violations, cycles,
/// exceptions and paste-ready entries on `out`, and on `err` the verdict
/// and any warned cycles, or a line on `out` saying the root conforms. As
/// JSON: one object on `out`. Exit 1 when anything fails the run, 2 when
/// the config cannot be checked.
pub fn conform(
    root: &Path,
    config_path: Option<&Path>,
    format: Format,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32, CliError> {
    let config = load_config(root, config_path)?;
    let Some(declared) = config.conform.as_ref() else {
        return Err(match &config.path {
            Some(path) => CliError::NoConformTable { path: path.clone() },
            None => CliError::NoConfig {
                path: root.join(asbuilt_core::config::FILE_NAME),
            },
        });
    };
    if declared.architecture.is_empty() && declared.cycles == asbuilt_core::Cycles::Off {
        return Err(CliError::NothingToCheck {
            path: config.file_path(),
        });
    }
    let model = survey_model(root, &config)?;
    let report = asbuilt_core::conform(&model, declared).map_err(|source| CliError::Conform {
        path: config.file_path(),
        source: Box::new(source),
    })?;
    let detected = detected(root);
    let noun = |kind: &str| noun(&detected, kind);
    match format {
        Format::Json => {
            let _ = writeln!(out, "{:#}", crate::conform::json(&report, &noun));
        }
        Format::Text => {
            let text = crate::conform::text(&report, &root_name(root)?, &noun);
            let _ = write!(out, "{}", text.out);
            let _ = write!(err, "{}", text.err);
        }
    }
    Ok(if report.conforms() {
        EXIT_OK
    } else {
        EXIT_VIOLATION
    })
}

/// Name what changed in the committed model between the two revisions of
/// `range`, read from Git at the path the working tree's config names: on
/// `out`, or for a model asbuilt did not write, the patch on `out` and a
/// note on `err`.
pub fn diff(
    root: &Path,
    config_path: Option<&Path>,
    range: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32, CliError> {
    let config = load_config(root, config_path)?;
    let target = output_target(root, &config, None)?;
    let Some(label) = &target.relative else {
        return Err(CliError::ModelOutsideRoot { path: target.path });
    };
    let sides = diff::parse_range(range).ok_or_else(|| CliError::NotARange {
        arg: range.to_string(),
    })?;
    let from = git::commit(root, sides.from)?;
    let to = git::commit(root, sides.to)?;
    let from = if sides.from_merge_base {
        git::merge_base(root, &from, &to)?.ok_or_else(|| CliError::NoMergeBase {
            from: sides.from.to_string(),
            to: sides.to.to_string(),
        })?
    } else {
        from
    };
    let before = git::show(root, &from, label)?;
    let after = git::show(root, &to, label)?;
    if before.is_none() && after.is_none() {
        return Err(CliError::NoModelAtEither {
            path: PathBuf::from(label),
            from: if sides.from_merge_base {
                format!("the merge base of `{}` and `{}`", sides.from, sides.to)
            } else {
                format!("`{}`", sides.from)
            },
            to: format!("`{}`", sides.to),
        });
    }
    let detected = detected(root);
    let noun = |kind: &str| noun(&detected, kind);
    let changes = match diff::compare_models(before.as_deref(), after.as_deref(), label) {
        Comparison::Same => None,
        Comparison::Changes(changes) => Some(changes),
        Comparison::Unreadable { patch } => {
            let _ = write!(out, "{patch}");
            let _ = writeln!(
                err,
                "{label}: not a model this release wrote in {range}; see the diff"
            );
            return Ok(EXIT_OK);
        }
    };
    let report = diff::text(label, range, (&from, &to), changes.as_deref(), &noun);
    let _ = write!(out, "{report}");
    Ok(EXIT_OK)
}

/// How `check` and `conform` report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// On drift, the diff on stdout and what changed with the verdict on
    /// stderr; when current, a line saying so on stdout.
    Text,
    /// One JSON object on stdout with the verdict, what changed and the
    /// diff; stderr only for errors.
    Json,
}

/// `check --format json`: the model's path, whether it is current,
/// whether the committed model could be read back, what changed (`null`
/// when it could not) and the diff (`null` when current).
fn report(
    label: &str,
    outcome: &Outcome,
    changes: Option<&[Change]>,
    noun: &dyn Fn(&str) -> String,
) -> serde_json::Value {
    let diff = match outcome {
        Outcome::Current => None,
        Outcome::Drift(diff) => Some(diff),
    };
    serde_json::json!({
        "model": label,
        "current": diff.is_none(),
        "readable": changes.is_some(),
        "changes": changes.map(|changes| {
            changes.iter().map(|c| change_json(c, noun)).collect::<Vec<_>>()
        }),
        "diff": diff,
    })
}

/// One change as JSON. `"change"` is `added`, `removed` or `changed`;
/// `"element"` is its id, kind and the language's noun, `"relation"` its
/// from, to and kind (the fresh one, or the committed one when removed).
/// A changed element or relation lists the `"fields"` that changed and
/// `"kind_was"`, the committed kind when the kind changed; a changed
/// relation's `"names"` are those its label `"gained"` and `"lost"`.
fn change_json(change: &Change, noun: &dyn Fn(&str) -> String) -> serde_json::Value {
    use serde_json::json;
    let element = |id: &str, kind: &str| element_json(id, kind, noun);
    let relation = |from: &str, to: &str, kind: &str| json!({"from": from, "to": to, "kind": kind});
    match change {
        Change::ElementAdded { id, kind } => {
            json!({"change": "added", "element": element(id, kind)})
        }
        Change::ElementRemoved { id, kind } => {
            json!({"change": "removed", "element": element(id, kind)})
        }
        Change::ElementChanged {
            id,
            kind,
            kind_was,
            fields,
        } => json!({
            "change": "changed",
            "element": element(id, kind),
            "fields": fields.iter().map(|f| f.name()).collect::<Vec<_>>(),
            "kind_was": kind_was,
        }),
        Change::RelationAdded { from, to, kind } => {
            json!({"change": "added", "relation": relation(from, to, kind)})
        }
        Change::RelationRemoved { from, to, kind } => {
            json!({"change": "removed", "relation": relation(from, to, kind)})
        }
        Change::RelationChanged {
            from,
            to,
            kind,
            kind_was,
            label,
            gained,
            lost,
            technology,
        } => {
            let fields: Vec<&str> = [
                ("kind", kind_was.is_some()),
                ("label", *label),
                ("technology", *technology),
            ]
            .into_iter()
            .filter_map(|(field, changed)| changed.then_some(field))
            .collect();
            json!({
                "change": "changed",
                "relation": relation(from, to, kind),
                "fields": fields,
                "kind_was": kind_was,
                "names": {"gained": gained, "lost": lost},
            })
        }
    }
}

/// The lines naming what changed, beside the diff: a heading, then one
/// line per change, marked as the diff marks lines (`~` for changed).
/// Without `changes` the committed model is not one this release wrote,
/// and the heading says so.
fn summary(label: &str, changes: Option<&[Change]>, noun: &dyn Fn(&str) -> String) -> Vec<String> {
    let Some(changes) = changes else {
        return vec![format!(
            "{label}: not a model this release wrote; see the diff"
        )];
    };
    if changes.is_empty() {
        return vec![format!(
            "{label}: no element or relation changed; see the diff"
        )];
    }
    std::iter::once(format!("{label}: {}", changes::count(changes.len())))
        .chain(changes::lines(changes, noun))
        .collect()
}

/// The LikeC4 `config`, read under `root`, runs. One other than the
/// pinned release is named on `err`, with the file that asks for it.
fn likec4_for(root: &Path, config: &Config, err: &mut dyn Write) -> likec4::Package {
    let base = config
        .path
        .as_deref()
        .and_then(Path::parent)
        .unwrap_or(root);
    let package = likec4::Package::from_config(config.likec4.as_ref(), base);
    if package != likec4::Package::pinned() {
        let _ = writeln!(
            err,
            "asbuilt: running LikeC4 {:?} ({:?}) in place of the pinned {}, as [likec4] in {} asks",
            package.spec,
            package.version,
            crate::likec4_package(),
            config.file_path().display()
        );
    }
    package
}

/// The model directory's label and path under `root`: the configured
/// output path's parent, which holds the committed model and any curated
/// `.c4` files beside it. And the LikeC4 to run over it.
fn model_dir(
    root: &Path,
    config_path: Option<&Path>,
    err: &mut dyn Write,
) -> Result<(String, PathBuf, likec4::Package), CliError> {
    let config = load_config(root, config_path)?;
    let target = output_target(root, &config, None)?;
    let package = likec4_for(root, &config, err);
    let dir = target
        .path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| target.path.clone());
    let label = Path::new(&target.label)
        .parent()
        .map(slashes)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ".".to_string());
    Ok((label, dir, package))
}

/// A path for a LikeC4 output: the override (relative to the root, or
/// absolute, which `join` keeps as is) or `model_dir/<default>`.
fn under_model_dir(
    root: &Path,
    dir: &Path,
    override_path: Option<&Path>,
    default: &str,
) -> PathBuf {
    match override_path {
        Some(p) => root.join(p),
        None => dir.join(default),
    }
}

/// `likec4 validate` over the model directory. Exit 1 when LikeC4
/// rejects it (the diagnostics go to `err`), 2 when it cannot run.
pub fn validate(
    root: &Path,
    config_path: Option<&Path>,
    err: &mut dyn Write,
) -> Result<i32, CliError> {
    let (label, dir, package) = model_dir(root, config_path, err)?;
    match likec4::validate(&package, &dir) {
        Ok(()) => {
            let _ = writeln!(err, "{label}: valid");
            Ok(EXIT_OK)
        }
        Err(LikeC4Error::Failed { output, .. }) => {
            let _ = write!(err, "{output}");
            let _ = writeln!(err, "asbuilt: {label}: likec4 rejected the model");
            Ok(EXIT_DRIFT)
        }
        Err(other) => Err(other.into()),
    }
}

/// `likec4 export json` over the model directory, normalized, to the
/// override or `model_dir/model.json`.
pub fn export_json(
    root: &Path,
    config_path: Option<&Path>,
    override_path: Option<&Path>,
    err: &mut dyn Write,
) -> Result<i32, CliError> {
    let (_, dir, package) = model_dir(root, config_path, err)?;
    let out = under_model_dir(root, &dir, override_path, "model.json");
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|source| CliError::Write {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    likec4::export_json(&package, &dir, &out)?;
    let _ = writeln!(err, "wrote {}", out.display());
    Ok(EXIT_OK)
}

/// Render every view to an SVG under the override or `model_dir/views`.
pub fn render(
    root: &Path,
    config_path: Option<&Path>,
    override_path: Option<&Path>,
    err: &mut dyn Write,
) -> Result<i32, CliError> {
    let (_, dir, package) = model_dir(root, config_path, err)?;
    let out_dir = under_model_dir(root, &dir, override_path, "views");
    for svg in likec4::render(&package, &dir, &out_dir)? {
        let _ = writeln!(err, "wrote {}", svg.display());
    }
    Ok(EXIT_OK)
}

/// The files directly under `dir` with extension `ext`, sorted; empty
/// when `dir` does not exist.
fn files_with_extension(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == ext))
        .collect();
    files.sort();
    files
}

/// File stems of the `.svg` files directly under `dir`; empty when the
/// directory does not exist.
pub fn svg_stems(dir: &Path) -> BTreeSet<String> {
    files_with_extension(dir, "svg")
        .iter()
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect()
}

/// What the render in `dir` recorded of the relations each view's edges
/// draw. A record that cannot be read is reported on `err` and counts as
/// none, so each edge lists every relation between its ends.
fn drawn_or_warn(dir: &Path, err: &mut dyn Write) -> BTreeMap<String, likec4::Drawn> {
    likec4::read_drawn(dir).unwrap_or_else(|unread| {
        let _ = writeln!(
            err,
            "asbuilt: {unread}; each edge lists every relation between its ends"
        );
        BTreeMap::new()
    })
}

/// Each rendered view under `dir` by file stem: the SVG, the `.dot`
/// beside it when there is one, and what `drawn` recorded for that
/// `.dot`.
fn view_sources(
    dir: &Path,
    mut drawn: BTreeMap<String, likec4::Drawn>,
) -> Result<BTreeMap<String, ViewSource>, CliError> {
    let mut views = BTreeMap::new();
    for stem in svg_stems(dir) {
        let svg_path = dir.join(format!("{stem}.svg"));
        let svg = std::fs::read_to_string(&svg_path).map_err(|source| CliError::Read {
            path: svg_path.clone(),
            source,
        })?;
        let dot = std::fs::read_to_string(dir.join(format!("{stem}.dot"))).ok();
        let drawn = drawn
            .remove(&stem)
            .zip(dot.as_deref())
            .and_then(|(drawn, dot)| drawn.for_dot(dot));
        views.insert(stem, ViewSource { svg, dot, drawn });
    }
    Ok(views)
}

/// `rel`, a `/`-separated page path, under `dir` with the platform's
/// own separators.
fn page_path(dir: &Path, rel: &str) -> PathBuf {
    let mut path = dir.to_path_buf();
    for segment in rel.split('/') {
        path.push(segment);
    }
    path
}

/// The pages, stylesheets and scripts `asbuilt docs` writes at the root of its tree.
const DOCS_ROOT_FILES: [&str; 7] = [
    "index.html",
    "views.html",
    "style.css",
    "theme.css",
    "theme.js",
    "viewer.css",
    "viewer.js",
];

/// The files in `out` that `asbuilt docs` writes, by name: the root pages
/// and stylesheets, the container pages, and the copied SVGs, unless
/// `views_are_renders` says the tree's `views/` is the render directory
/// itself. Anything else in `out` belongs to someone else.
fn docs_files_in(out: &Path, views_are_renders: bool) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = DOCS_ROOT_FILES
        .iter()
        .map(|name| out.join(name))
        .filter(|path| path.is_file())
        .collect();
    files.extend(files_with_extension(&out.join("containers"), "html"));
    if !views_are_renders {
        files.extend(files_with_extension(&out.join("views"), "svg"));
    }
    files
}

/// Refuse to write where the run would replace files an earlier `docs`
/// run did not write. A directory holding none of the tree's files (absent,
/// empty, a `.gitkeep`, the model itself) is fine, and so is a tree whose
/// `index.html` carries the generator meta. `force` accepts anything.
fn check_output(out: &Path, force: bool, views_are_renders: bool) -> Result<(), CliError> {
    if force || docs_files_in(out, views_are_renders).is_empty() {
        return Ok(());
    }
    let ours = std::fs::read_to_string(out.join("index.html"))
        .is_ok_and(|index| index.contains(GENERATOR_META_PREFIX));
    if ours {
        Ok(())
    } else {
        Err(CliError::OutputNotOurs {
            path: out.to_path_buf(),
        })
    }
}

/// Remove the files an earlier run wrote (see [`docs_files_in`]), so a
/// renamed crate's page or a dropped view cannot outlive the run that
/// replaces it. Nothing else in `out` is touched.
fn clear_docs_files(out: &Path, views_are_renders: bool) -> Result<(), CliError> {
    for path in docs_files_in(out, views_are_renders) {
        std::fs::remove_file(&path).map_err(|source| CliError::Write { path, source })?;
    }
    Ok(())
}

/// The inputs of `asbuilt docs` beyond the root.
#[derive(Debug, Clone, Default)]
pub struct DocsArgs<'a> {
    pub config_path: Option<&'a Path>,
    /// Write here instead of `<model dir>/site`, relative to the root.
    pub output: Option<&'a Path>,
    /// Reuse the SVGs under `<model dir>/views` instead of rendering.
    pub no_render: bool,
    /// Replace pages, stylesheets or SVGs in the output directory that no
    /// earlier run wrote.
    pub force: bool,
    pub title: Option<&'a str>,
    pub source_url: Option<&'a str>,
    pub home_url: Option<&'a str>,
    pub home_title: Option<&'a str>,
    pub stylesheet: Option<&'a str>,
    /// The scheme the pages show before a visitor chooses one.
    pub color_scheme: Option<ColorScheme>,
    /// Leave out the visitor's scheme control and the script behind it.
    pub no_scheme_toggle: bool,
    /// Leave out the diagram viewer and its script.
    pub no_viewer: bool,
}

/// Write the documentation tree: survey, refuse to write when the
/// committed model is stale (the SVGs come from it, the pages from the
/// survey) or when the output directory holds tree files no earlier run
/// wrote, render the views unless told not to, generate, remove what an
/// earlier run wrote, write, copy the SVGs beside the pages, and report
/// the views that have none.
pub fn docs(root: &Path, args: &DocsArgs<'_>, err: &mut dyn Write) -> Result<i32, CliError> {
    let DocsArgs {
        config_path,
        output: override_path,
        no_render,
        force,
        title,
        source_url,
        home_url,
        home_title,
        stylesheet,
        color_scheme,
        no_scheme_toggle,
        no_viewer,
    } = *args;
    let config = load_config(root, config_path)?;
    let target = output_target(root, &config, None)?;
    let Drift { model, outcome, .. } = drift(root, &config, &target)?;
    if let Outcome::Drift(_) = outcome {
        let _ = writeln!(
            err,
            "asbuilt: {} is stale; run `asbuilt survey` and commit the result before `asbuilt docs`",
            target.label
        );
        return Ok(EXIT_DRIFT);
    }
    let model_dir = target
        .path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| target.path.clone());
    let svg_dir = model_dir.join("views");
    let out = under_model_dir(root, &model_dir, override_path, "site");
    let out_views = out.join("views");
    // Compared as resolved paths, not by canonicalizing what exists:
    // before a first render neither directory is there yet.
    let resolve = |path: &Path| normalize_lexically(&canonicalize_partial(path));
    let views_are_renders = resolve(&svg_dir) == resolve(&out_views);
    // Refuse before rendering, and clear only once the render and the
    // pages are ready, so neither a refusal nor a failed render costs the
    // previous tree.
    check_output(&out, force, views_are_renders)?;
    if !no_render {
        likec4::render(&likec4_for(root, &config, err), &model_dir, &svg_dir)?;
    }
    let root_name = root_name(root)?;
    let flag_or_config = |flag: Option<&str>, configured: &Option<String>| {
        flag.map(str::to_string).or_else(|| configured.clone())
    };
    // Only the viewer's popovers read what each edge draws.
    let viewer = !no_viewer && config.docs.viewer.unwrap_or(true);
    let drawn = if viewer {
        drawn_or_warn(&svg_dir, err)
    } else {
        BTreeMap::new()
    };
    let options = DocsOptions {
        title: flag_or_config(title, &config.docs.title).unwrap_or(root_name),
        source_url: flag_or_config(source_url, &config.docs.source_url),
        home_url: flag_or_config(home_url, &config.docs.home_url),
        home_title: flag_or_config(home_title, &config.docs.home_title),
        stylesheet: flag_or_config(stylesheet, &config.docs.stylesheet),
        views: view_sources(&svg_dir, drawn)?,
        theme: config.theme.clone(),
        color_scheme: color_scheme
            .or(config.docs.color_scheme)
            .unwrap_or_default(),
        scheme_toggle: !no_scheme_toggle && config.docs.scheme_toggle.unwrap_or(true),
        viewer,
        asbuilt_version: Some(env!("CRATE_VERSION_WITH_BUILD").to_string()),
        nouns: {
            let detected = detected(root);
            asbuilt_core::model::SURVEY_KINDS
                .iter()
                .filter_map(|kind| {
                    let word = detected.iter().find_map(|f| f.noun(kind.keyword()))?;
                    Some((kind.keyword().to_string(), word.to_string()))
                })
                .collect()
        },
    };
    let site = generate(&model, &options);

    clear_docs_files(&out, views_are_renders)?;
    for (rel, contents) in &site.pages {
        let path = page_path(&out, rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| CliError::Write {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        std::fs::write(&path, contents).map_err(|source| CliError::Write { path, source })?;
    }
    if svg_dir.is_dir() && !views_are_renders {
        std::fs::create_dir_all(&out_views).map_err(|source| CliError::Write {
            path: out_views.clone(),
            source,
        })?;
        for stem in options.views.keys() {
            let name = format!("{stem}.svg");
            std::fs::copy(svg_dir.join(&name), out_views.join(&name)).map_err(|source| {
                CliError::Write {
                    path: out_views.join(&name),
                    source,
                }
            })?;
        }
    }
    for view in &site.missing_views {
        let _ = writeln!(
            err,
            "asbuilt: no SVG for view {view} (views/{view}.svg); run `asbuilt render`"
        );
    }
    let _ = writeln!(err, "wrote {} pages to {}", site.pages.len(), out.display());
    Ok(EXIT_OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pinned_likec4_runs_without_a_word() {
        let mut err = Vec::new();

        let package = likec4_for(Path::new("."), &Config::default(), &mut err);

        assert_eq!((package, err), (likec4::Package::pinned(), Vec::new()));
    }

    #[test]
    fn another_likec4_is_named_with_the_file_that_asks_for_it() {
        let config: Config = "[likec4]\npackage = \"likec4@1.62.0\"\nversion = \"1.62.0\"\n"
            .parse()
            .unwrap();
        let mut err = Vec::new();

        likec4_for(Path::new("."), &config, &mut err);

        let said = String::from_utf8(err).unwrap();
        assert!(
            said.contains("likec4@1.62.0") && said.contains("asbuilt.toml"),
            "{said}"
        );
    }

    #[test]
    fn another_likec4_s_name_is_said_with_its_control_characters_escaped() {
        // A newline or an escape sequence in the config could blank the
        // notice in a terminal or forge a line in a CI log.
        let config: Config =
            "[likec4]\npackage = \"likec4@1.62.0\"\nversion = \"1\\u001b[2K\\n::warning::x\"\n"
                .parse()
                .unwrap();
        let mut err = Vec::new();

        likec4_for(Path::new("."), &config, &mut err);

        let said = String::from_utf8(err).unwrap();
        assert_eq!(
            (said.lines().count(), said.contains('\u{1b}')),
            (1, false),
            "{said:?}"
        );
    }

    fn root() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn target(dir: &tempfile::TempDir, override_path: Option<&str>) -> OutputTarget {
        output_target(dir.path(), &Config::default(), override_path.map(Path::new)).unwrap()
    }

    #[test]
    fn the_default_output_is_the_config_path_under_the_root_two_levels_down() {
        let dir = root();
        let t = target(&dir, None);
        assert_eq!(t.label, "docs/architecture/model.c4");
        assert_eq!(t.link_prefix, "../../");
        assert!(t.path.ends_with("docs/architecture/model.c4"));
    }

    #[test]
    fn a_relative_override_is_under_the_root_and_counts_its_own_depth() {
        let dir = root();
        let t = target(&dir, Some("out/m.c4"));
        assert_eq!(t.label, "out/m.c4");
        assert_eq!(t.link_prefix, "../");
    }

    #[test]
    fn a_file_at_the_root_links_with_a_dot_prefix() {
        let dir = root();
        let t = target(&dir, Some("m.c4"));
        assert_eq!(t.label, "m.c4");
        assert_eq!(t.link_prefix, "./");
    }

    #[test]
    fn a_relative_override_that_climbs_out_of_the_root_links_back_through_the_root_name() {
        let dir = root();
        let t = target(&dir, Some("../out/m.c4"));
        let root_name = canonical_root(dir.path())
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(t.link_prefix, format!("../{root_name}/"));
        assert!(Path::new(&t.label).is_absolute(), "{}", t.label);
        assert!(
            t.path.ends_with("out/m.c4") && !t.path.to_string_lossy().contains(".."),
            "{:?}",
            t.path
        );
    }

    #[test]
    fn an_absolute_override_inside_the_root_keeps_its_relative_spelling() {
        let dir = root();
        let inside = canonical_root(dir.path()).unwrap().join("a/m.c4");
        let t = output_target(dir.path(), &Config::default(), Some(&inside)).unwrap();
        assert_eq!(t.label, "a/m.c4");
        assert_eq!(t.link_prefix, "../");
    }

    #[test]
    fn an_absolute_override_through_an_uncanonical_root_still_counts_its_real_depth() {
        // `dir.path()` is not canonical on macOS (`/tmp` is a symlink);
        // the output file does not exist yet either.
        let dir = root();
        let inside = dir.path().join("docs/arch/m.c4");
        let t = output_target(dir.path(), &Config::default(), Some(&inside)).unwrap();
        assert_eq!(t.label, "docs/arch/m.c4");
        assert_eq!(t.link_prefix, "../../");
    }

    #[test]
    fn the_deepest_existing_ancestor_is_canonicalized_and_the_tail_reattached() {
        // `.` exists and canonicalizes to the absolute current directory;
        // `x/nowhere` does not exist and rides along. Holds on every
        // platform, unlike a symlinked temp root.
        let got = canonicalize_partial(Path::new("./x/nowhere"));
        let cwd = canonical_root(Path::new(".")).unwrap();
        assert_eq!(got, cwd.join("x").join("nowhere"));
    }

    #[test]
    fn a_path_with_no_existing_ancestor_is_returned_as_is() {
        assert_eq!(
            canonicalize_partial(Path::new("relative/nowhere")),
            PathBuf::from("relative/nowhere")
        );
    }

    #[test]
    fn lexical_normalization_resolves_dots_without_touching_the_disk() {
        assert_eq!(
            normalize_lexically(Path::new("/a/b/../c/./d")),
            PathBuf::from("/a/c/d")
        );
        assert_eq!(
            normalize_lexically(Path::new("../x")),
            PathBuf::from("../x")
        );
    }

    #[test]
    fn a_missing_root_is_a_read_error_naming_it() {
        match output_target(Path::new("/no/such/root"), &Config::default(), None) {
            Err(CliError::Read { path, .. }) => assert_eq!(path, PathBuf::from("/no/such/root")),
            other => panic!("expected Read, got {other:?}"),
        }
    }

    #[test]
    fn a_likec4_package_path_is_taken_from_the_config_file_s_directory() {
        let dir = root();
        let config = dir.path().join("cfg/asbuilt.toml");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(
            &config,
            "[likec4]\npackage = \"./fork.tgz\"\nversion = \"0.0.0-fork\"\n",
        )
        .unwrap();

        let (_, _, package) = model_dir(dir.path(), Some(&config), &mut Vec::new()).unwrap();

        assert_eq!(Path::new(&package.spec), dir.path().join("cfg/fork.tgz"));
    }

    #[test]
    fn the_model_directory_is_the_output_path_parent_with_a_relative_label() {
        let dir = root();
        let (label, path, _) = model_dir(dir.path(), None, &mut Vec::new()).unwrap();
        assert_eq!(label, "docs/architecture");
        assert!(path.ends_with("docs/architecture"), "{path:?}");
    }

    #[test]
    fn a_model_at_the_root_has_the_dot_label() {
        let dir = root();
        std::fs::write(
            dir.path().join("asbuilt.toml"),
            "[output]\npath = \"model.c4\"\n",
        )
        .unwrap();
        let (label, path, _) = model_dir(dir.path(), None, &mut Vec::new()).unwrap();
        assert_eq!(label, ".");
        assert_eq!(path, canonical_root(dir.path()).unwrap());
    }

    #[test]
    fn likec4_outputs_default_under_the_model_directory_and_honor_an_override() {
        let root = Path::new("/r");
        let dir = Path::new("/r/docs/architecture");
        assert_eq!(
            under_model_dir(root, dir, None, "views"),
            PathBuf::from("/r/docs/architecture/views")
        );
        assert_eq!(
            under_model_dir(root, dir, Some(Path::new("out/v")), "views"),
            PathBuf::from("/r/out/v")
        );
        assert_eq!(
            under_model_dir(root, dir, Some(Path::new("/abs/v")), "views"),
            PathBuf::from("/abs/v")
        );
    }

    #[test]
    fn svg_stems_are_the_svg_files_only_and_an_absent_directory_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["b.svg", "a.svg", "a.dot", "notes.txt"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let stems: Vec<String> = svg_stems(dir.path()).into_iter().collect();
        assert_eq!(stems, ["a", "b"]);
        assert!(svg_stems(&dir.path().join("nowhere")).is_empty());
    }

    #[test]
    fn a_page_path_is_joined_segment_by_segment() {
        assert_eq!(
            page_path(Path::new("out"), "containers/app.html"),
            Path::new("out").join("containers").join("app.html")
        );
    }

    #[test]
    fn a_missing_config_file_given_explicitly_is_an_error() {
        assert!(matches!(
            load_config(Path::new("."), Some(Path::new("/no/such/asbuilt.toml"))),
            Err(CliError::Core(asbuilt_core::Error::Io { .. }))
        ));
    }

    use crate::changes::rust_noun;

    #[test]
    fn a_cargo_root_s_kinds_take_rust_s_nouns() {
        let dir = root();
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
        assert_eq!(noun(&detected(dir.path()), "container"), "crate");
    }

    #[test]
    fn a_root_no_front_end_reads_keeps_the_kind() {
        assert_eq!(noun(&detected(root().path()), "container"), "container");
    }

    #[test]
    fn a_summary_heads_its_lines_with_the_count() {
        let changes = [Change::ElementAdded {
            id: "app.store".into(),
            kind: "component".into(),
        }];
        assert_eq!(
            summary("m.c4", Some(&changes), &rust_noun),
            ["m.c4: 1 change", "  + module app.store"]
        );
    }

    #[test]
    fn a_summary_without_element_or_relation_changes_points_at_the_diff() {
        assert_eq!(
            summary("m.c4", Some(&[]), &rust_noun),
            ["m.c4: no element or relation changed; see the diff"]
        );
    }

    #[test]
    fn a_summary_of_a_model_this_release_did_not_write_says_so() {
        assert_eq!(
            summary("m.c4", None, &rust_noun),
            ["m.c4: not a model this release wrote; see the diff"]
        );
    }

    use serde_json::json;

    fn as_json(change: Change) -> serde_json::Value {
        change_json(&change, &rust_noun)
    }

    #[test]
    fn an_added_element_s_json_carries_its_kind_and_noun() {
        assert_eq!(
            as_json(Change::ElementAdded {
                id: "app.store".into(),
                kind: "component".into()
            }),
            json!({"change": "added", "element": {"id": "app.store", "kind": "component", "noun": "module"}})
        );
    }

    #[test]
    fn a_removed_element_s_json_says_removed() {
        assert_eq!(
            as_json(Change::ElementRemoved {
                id: "old".into(),
                kind: "container".into()
            }),
            json!({"change": "removed", "element": {"id": "old", "kind": "container", "noun": "crate"}})
        );
    }

    #[test]
    fn a_changed_element_s_json_lists_its_fields_and_the_kind_it_was() {
        assert_eq!(
            as_json(Change::ElementChanged {
                id: "app.main".into(),
                kind: "bin".into(),
                kind_was: Some("component".into()),
                fields: vec![asbuilt_core::ElementField::Kind]
            }),
            json!({
                "change": "changed",
                "element": {"id": "app.main", "kind": "bin", "noun": "bin"},
                "fields": ["kind"],
                "kind_was": "component"
            })
        );
    }

    #[test]
    fn an_added_relation_s_json_carries_its_kind() {
        assert_eq!(
            as_json(Change::RelationAdded {
                from: "a".into(),
                to: "b".into(),
                kind: "calls".into()
            }),
            json!({"change": "added", "relation": {"from": "a", "to": "b", "kind": "calls"}})
        );
    }

    #[test]
    fn a_removed_relation_s_json_says_removed() {
        assert_eq!(
            as_json(Change::RelationRemoved {
                from: "a".into(),
                to: "b".into(),
                kind: "uses".into()
            }),
            json!({"change": "removed", "relation": {"from": "a", "to": "b", "kind": "uses"}})
        );
    }

    #[test]
    fn a_changed_relation_s_json_carries_its_kind_where_an_added_one_does() {
        assert_eq!(
            as_json(Change::RelationChanged {
                from: "a".into(),
                to: "b".into(),
                kind: "constructs".into(),
                kind_was: Some("calls".into()),
                label: true,
                gained: vec!["New".into()],
                lost: vec!["old".into()],
                technology: true
            }),
            json!({
                "change": "changed",
                "relation": {"from": "a", "to": "b", "kind": "constructs"},
                "fields": ["kind", "label", "technology"],
                "kind_was": "calls",
                "names": {"gained": ["New"], "lost": ["old"]}
            })
        );
    }

    #[test]
    fn a_relabeled_relation_s_json_lists_only_the_label() {
        assert_eq!(
            as_json(Change::RelationChanged {
                from: "a".into(),
                to: "b".into(),
                kind: "uses".into(),
                kind_was: None,
                label: true,
                gained: vec![],
                lost: vec![],
                technology: false
            }),
            json!({
                "change": "changed",
                "relation": {"from": "a", "to": "b", "kind": "uses"},
                "fields": ["label"],
                "kind_was": null,
                "names": {"gained": [], "lost": []}
            })
        );
    }

    #[test]
    fn a_current_model_s_report_has_no_changes_and_no_diff() {
        assert_eq!(
            report("m.c4", &Outcome::Current, Some(&[]), &rust_noun),
            json!({"model": "m.c4", "current": true, "readable": true, "changes": [], "diff": null})
        );
    }

    #[test]
    fn a_model_this_release_did_not_write_reports_the_diff_without_changes() {
        assert_eq!(
            report(
                "m.c4",
                &Outcome::Drift("--- a/m.c4\n".into()),
                None,
                &rust_noun
            ),
            json!({"model": "m.c4", "current": false, "readable": false, "changes": null, "diff": "--- a/m.c4\n"})
        );
    }
}
