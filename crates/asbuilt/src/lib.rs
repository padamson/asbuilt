//! The `asbuilt` CLI crate: `main.rs` parses arguments, and this
//! library runs the subcommands (`commands`), renders what `conform`
//! found (`conform`) and what `diff` compared (`diff`), and makes every
//! call to Git (`git`) and to the pinned LikeC4 (`likec4`).
//!
//! Everything downstream of the model (validation, export, rendering)
//! is LikeC4's, reached by shelling out to `npx likec4` at one pinned
//! version. That pin lives here so the binary and the tests that need
//! LikeC4 read the same constant.

#![doc(
    html_logo_url = "https://padamson.github.io/asbuilt/mark.svg",
    html_favicon_url = "https://padamson.github.io/asbuilt/mark.svg"
)]

mod changes;
pub mod commands;
pub mod conform;
pub mod diff;
pub mod git;
pub mod likec4;
mod probe;

/// The LikeC4 release every `npx likec4` call is pinned to, unless
/// `[likec4]` in `asbuilt.toml` names another. The emitter facts in
/// `asbuilt-core` were verified against this version.
pub const LIKEC4_VERSION: &str = "1.61.1";

/// A report as text: what goes to stdout and what goes to stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub out: String,
    pub err: String,
}

/// An element as the JSON reports of `check`, `conform`, and `diff` name
/// one: its `id`, its `kind`, and the surveyed language's `noun` for that
/// kind.
pub(crate) fn element_json(
    id: &str,
    kind: &str,
    noun: &dyn Fn(&str) -> String,
) -> serde_json::Value {
    serde_json::json!({"id": id, "kind": kind, "noun": noun(kind)})
}

/// The pinned release's package spec, handed to `npx --yes -p`, so every
/// call resolves the same release.
///
/// ```
/// assert_eq!(
///     asbuilt::likec4_package(),
///     format!("likec4@{}", asbuilt::LIKEC4_VERSION)
/// );
/// ```
pub fn likec4_package() -> String {
    format!("likec4@{LIKEC4_VERSION}")
}

#[cfg(test)]
mod tests {
    // The doctest above makes the same claim, but cargo-mutants runs
    // nextest, which does not run doctests; this is the test that kills
    // a mutated package spec.
    /// The reserved-word list is derived by hand from one grammar and
    /// nothing re-derives it, so the pin cannot move without it.
    #[test]
    fn the_reserved_words_were_derived_from_the_pinned_release() {
        assert_eq!(
            asbuilt_core::model::RESERVED_GRAMMAR_VERSION,
            super::LIKEC4_VERSION
        );
    }

    #[test]
    fn the_package_spec_pins_the_verified_release() {
        assert_eq!(
            super::likec4_package(),
            format!("likec4@{}", super::LIKEC4_VERSION)
        );
    }
}
