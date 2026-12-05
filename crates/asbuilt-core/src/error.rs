//! Errors that name the offending input, so a message reads without a
//! rerun.

use std::path::PathBuf;

/// Anything the core, a front-end, or the config can get wrong.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("reading {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// `asbuilt.toml` did not parse or had a key the schema rejects.
    #[error("{path}: {source}")]
    Config {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    /// An `[[externals.relations]]` `from` that names no generated
    /// element and no sibling external. A typo here is an error, not a
    /// diagram that quietly omits an edge.
    #[error(
        "externals.relations: \"{from}\" (under external \"{external}\") names no element in the surveyed model"
    )]
    UnknownRelationSource { external: String, from: String },

    /// An `[[externals]]` `id` that is not a LikeC4 identifier as written.
    #[error(
        "externals: id \"{id}\" is not an identifier (letters, digits and _, not starting with a digit, not a keyword)"
    )]
    InvalidExternalId { id: String },

    /// An `[[externals]]` `kind` that is one the survey generates;
    /// `surveyed` lists them.
    #[error(
        "externals: \"{id}\" declares kind \"{kind}\", which the survey generates ({surveyed}); give an external its own kind"
    )]
    ExternalKindIsSurveyed {
        id: String,
        kind: String,
        surveyed: String,
    },

    /// Two model ids that become the same LikeC4 identifier once `-`
    /// maps to `_` and a leading digit is prefixed.
    #[error("element ids \"{first}\" and \"{second}\" both become the LikeC4 id \"{id}\"")]
    DuplicateId {
        id: String,
        first: String,
        second: String,
    },

    /// A `[theme]` key naming an element kind the surveyed model does not
    /// have; a typo would otherwise style nothing, silently.
    #[error("theme: \"{kind}\" is not an element kind of the surveyed model (have {have})")]
    UnknownThemeKind { kind: String, have: String },

    /// A top-level `asbuilt.toml` entry that is neither one of asbuilt's
    /// own tables nor a front-end's: `[rsut]`, `[[external]]` for
    /// `[[externals]]`, or a key such as `title = ...` that belongs under
    /// `[docs]`. It would otherwise be ignored, silently. `entry` is
    /// written as it appears in the file.
    #[error("{path}: {entry} is not a top-level entry asbuilt reads (those are {known})")]
    UnknownTopLevel {
        path: PathBuf,
        entry: String,
        known: String,
    },

    /// `asbuilt = "X.Y.Z"` pins a release other than the one running. A
    /// survey is only meaningful against the release that wrote the
    /// model, so every command stops here rather than report the other
    /// release's output as drift.
    #[error(
        "{path} pins asbuilt {pinned}, but this is asbuilt {running}: install the pinned release with `cargo install asbuilt --version {pinned} --locked`"
    )]
    PinMismatch {
        path: PathBuf,
        pinned: String,
        running: String,
    },

    /// Two `[[conform.architecture]]` entries with one `name`; an
    /// exception names its architecture, so the name must say which.
    #[error("conform: two architectures are named \"{name}\"")]
    DuplicateArchitecture { name: String },

    /// An architecture's `within` that names no surveyed element.
    #[error("conform.architecture \"{architecture}\": within = \"{within}\" names no element")]
    UnknownWithin {
        architecture: String,
        within: String,
    },

    /// A group that `layers` and `groups` disagree on.
    #[error("conform.architecture \"{architecture}\": group \"{group}\" {problem}")]
    LayerGroup {
        architecture: String,
        group: String,
        problem: LayerProblem,
    },

    /// An id placed twice: in two groups (or a group and `exempt`), or
    /// under another entry's member. `first_group` and `second_group` are
    /// `exempt` for an `exempt` entry.
    #[error(
        "conform.architecture \"{architecture}\": \"{second}\" in {second_group} overlaps \"{first}\" in {first_group}"
    )]
    OverlappingMembers {
        architecture: String,
        first_group: String,
        first: String,
        second_group: String,
        second: String,
    },

    /// A group or `exempt` entry that is not a member of the
    /// architecture's scope: a child of `within`, or a surveyed crate
    /// without it. A `tests` or `examples` element is in no scope.
    #[error(
        "conform.architecture \"{architecture}\": \"{id}\" in {group} is not a member of the architecture ({scope})"
    )]
    MemberOutOfScope {
        architecture: String,
        group: String,
        id: String,
        scope: String,
    },

    /// A `cycle_allow` naming fewer than two modules, which no cycle has.
    #[error(
        "conform.cycle_allow members = {members:?}: a cycle has at least two members; name every module in it"
    )]
    CycleAllowTooFew { members: Vec<String> },

    /// A `cycle_allow` with an empty reason, named by its members.
    #[error(
        "conform.cycle_allow for {members}: give a reason, so the cycle's exception says why it stays"
    )]
    CycleAllowWithoutReason { members: String },

    /// An `externals` table in an architecture with `within`: its
    /// members are modules, and a manifest belongs to a package.
    #[error(
        "conform.architecture \"{architecture}\": externals lists packages a group's members may depend on, and the members of within = \"{within}\" are not packages"
    )]
    ExternalsWithin {
        architecture: String,
        within: String,
    },

    /// An `externals` entry for a group the architecture does not
    /// declare.
    #[error(
        "conform.architecture \"{architecture}\": externals names group \"{group}\", which groups does not declare"
    )]
    ExternalsUnknownGroup { architecture: String, group: String },

    /// A `[[conform.allow]]` with an empty `reason`; an exception is a
    /// recorded decision, and the reason is the record.
    #[error(
        "conform.allow from \"{from}\" to \"{to}\" in \"{architecture}\" has no reason; write why the edge stays"
    )]
    AllowWithoutReason {
        architecture: String,
        from: String,
        to: String,
    },

    /// A `[[conform.allow]]` naming an architecture the config does not
    /// declare.
    #[error(
        "conform.allow from \"{from}\" to \"{to}\" names architecture \"{architecture}\", which is not declared (have {have})"
    )]
    AllowUnknownArchitecture {
        architecture: String,
        from: String,
        to: String,
        have: String,
    },

    /// No front-end recognized the root.
    #[error("no supported stack detected at {root}")]
    NoFrontend { root: PathBuf },

    /// A front-end failed; the source says which file or module.
    #[error("{frontend} front-end: {source}")]
    Frontend {
        frontend: String,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync + 'static>,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

/// How an architecture's `layers` and `groups` disagree about a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerProblem {
    /// `layers` names it and `groups` does not declare it.
    Undeclared,
    /// `groups` declares it and no layer holds it.
    Unlayered,
    /// `layers` names it more than once.
    Repeated,
}

impl std::fmt::Display for LayerProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            LayerProblem::Undeclared => "is in layers but not declared under groups",
            LayerProblem::Unlayered => "is declared under groups but in no layer",
            LayerProblem::Repeated => "is in more than one layer",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_relation_source_names_the_external_and_the_from() {
        let msg = Error::UnknownRelationSource {
            external: "node_driver".into(),
            from: "playwright_rs.nope".into(),
        }
        .to_string();
        assert!(msg.contains("node_driver"), "{msg}");
        assert!(msg.contains("playwright_rs.nope"), "{msg}");
    }

    #[test]
    fn a_pin_mismatch_gives_the_install_command_for_the_pinned_release() {
        let msg = Error::PinMismatch {
            path: "asbuilt.toml".into(),
            pinned: "0.3.0".into(),
            running: "0.2.0".into(),
        }
        .to_string();
        assert!(
            msg.contains("`cargo install asbuilt --version 0.3.0 --locked`"),
            "{msg}"
        );
    }

    #[test]
    fn a_duplicate_id_names_both_originals_and_the_collision() {
        let msg = Error::DuplicateId {
            id: "foo_bar".into(),
            first: "foo-bar".into(),
            second: "foo_bar".into(),
        }
        .to_string();
        assert!(
            msg.contains("\"foo-bar\"") && msg.contains("\"foo_bar\""),
            "{msg}"
        );
    }
}
