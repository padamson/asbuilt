//! `asbuilt diff`'s decisions, pure over owned values: the range it
//! compares, what changed between the model at each end, and the text
//! that names it.

use asbuilt_core::{Change, Outcome, Written, check, compare, read};

use crate::changes;

/// The two revisions of a `diff` argument, as typed (`HEAD` for an empty
/// side), and whether the earlier end is their merge base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Range<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub from_merge_base: bool,
}

/// `<a>..<b>` or `<a>...<b>`, as `git diff` reads them; `None` for an
/// argument with neither.
pub fn parse_range(arg: &str) -> Option<Range<'_>> {
    let (from, to, from_merge_base) = match arg.split_once("...") {
        Some((from, to)) => (from, to, true),
        None => {
            let (from, to) = arg.split_once("..")?;
            (from, to, false)
        }
    };
    Some(Range {
        from: if from.is_empty() { "HEAD" } else { from },
        to: if to.is_empty() { "HEAD" } else { to },
        from_merge_base,
    })
}

/// What changed in the model between two revisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Comparison {
    /// The same text at both revisions.
    Same,
    /// Every element and relation added, removed, or changed.
    Changes(Vec<Change>),
    /// A model asbuilt did not write, so only its lines can be compared:
    /// the unified diff between the two texts.
    Unreadable { patch: String },
}

/// The model `before` and `after` compared, `None` being a revision with
/// no model; `label` is the path in the patch's header.
pub fn compare_models(before: Option<&str>, after: Option<&str>, label: &str) -> Comparison {
    let patch = match compare(before.unwrap_or(""), after.unwrap_or(""), label) {
        Outcome::Current => return Comparison::Same,
        Outcome::Drift(patch) => patch,
    };
    let read_back = |text: Option<&str>| text.map_or_else(|| Some(Written::default()), read);
    match (read_back(before), read_back(after)) {
        (Some(before), Some(after)) => Comparison::Changes(check::changes(&before, &after)),
        _ => Comparison::Unreadable { patch },
    }
}

/// The text report: a heading naming the model, the range as typed, and
/// the two commits compared, then one line per change. `None` for
/// `changes` is the same model at both.
pub fn text(
    model: &str,
    range: &str,
    commits: (&str, &str),
    changes: Option<&[Change]>,
    noun: &dyn Fn(&str) -> String,
) -> String {
    let short = |sha: &str| sha.chars().take(7).collect::<String>();
    let (what, only) = match changes {
        None => ("no change".to_string(), ""),
        Some([]) => (
            "no element or relation changed".to_string(),
            "; only the specification or views did",
        ),
        Some(changes) => (changes::count(changes.len()), ""),
    };
    let mut out = format!(
        "{model}: {what} in {range} ({}..{}){only}\n",
        short(commits.0),
        short(commits.1)
    );
    for line in changes::lines(changes.unwrap_or_default(), noun) {
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model asbuilt wrote: the CLI fixture's.
    const MODEL: &str = include_str!("../tests/fixtures/consumer/docs/architecture/model.c4");

    fn noun(kind: &str) -> String {
        format!("<{kind}>")
    }

    /// The fixture's elements and relations, counted by reading it back.
    fn fixture_size() -> usize {
        let written = read(MODEL).expect("the fixture is a model asbuilt wrote");
        written.elements.len() + written.relations.len()
    }

    #[test]
    fn a_missing_model_reads_as_one_with_nothing_in_it() {
        let Comparison::Changes(changes) = compare_models(None, Some(MODEL), "m.c4") else {
            panic!("the fixture is a model asbuilt wrote");
        };

        let not_added: Vec<&Change> = changes
            .iter()
            .filter(|c| {
                !matches!(
                    c,
                    Change::ElementAdded { .. } | Change::RelationAdded { .. }
                )
            })
            .collect();
        assert!(not_added.is_empty(), "{not_added:#?}");
        assert_eq!(changes.len(), fixture_size(), "{changes:#?}");
    }

    #[test]
    fn a_model_gone_at_the_later_revision_reads_as_everything_removed() {
        let Comparison::Changes(changes) = compare_models(Some(MODEL), None, "m.c4") else {
            panic!("the fixture is a model asbuilt wrote");
        };

        let not_removed: Vec<&Change> = changes
            .iter()
            .filter(|c| {
                !matches!(
                    c,
                    Change::ElementRemoved { .. } | Change::RelationRemoved { .. }
                )
            })
            .collect();
        assert!(not_removed.is_empty(), "{not_removed:#?}");
        assert_eq!(changes.len(), fixture_size(), "{changes:#?}");
    }

    #[test]
    fn one_model_at_both_revisions_is_the_same() {
        assert_eq!(
            compare_models(Some(MODEL), Some(MODEL), "m.c4"),
            Comparison::Same
        );
    }

    #[test]
    fn a_model_whose_views_alone_changed_has_no_changes() {
        let retitled = MODEL.replacen("title 'Overview'", "title 'Everything'", 1);

        assert_eq!(
            compare_models(Some(MODEL), Some(&retitled), "m.c4"),
            Comparison::Changes(Vec::new())
        );
    }

    #[test]
    fn one_model_asbuilt_did_not_write_at_both_revisions_is_the_same() {
        let mine = MODEL.replacen("// GENERATED by asbuilt.", "// mine.", 1);

        assert_eq!(
            compare_models(Some(&mine), Some(&mine), "m.c4"),
            Comparison::Same
        );
    }

    #[test]
    fn a_model_asbuilt_did_not_write_compares_by_its_lines() {
        let mine = MODEL.replacen("// GENERATED by asbuilt.", "// mine.", 1);

        let comparison = compare_models(Some(MODEL), Some(&mine), "m.c4");

        let Comparison::Unreadable { patch } = comparison else {
            panic!("expected Unreadable, got {comparison:?}");
        };
        assert_eq!(
            patch.lines().take(2).collect::<Vec<_>>(),
            ["--- a/m.c4", "+++ b/m.c4"]
        );
    }

    fn added(id: &str) -> Change {
        Change::ElementAdded {
            id: id.into(),
            kind: "component".into(),
        }
    }

    fn heading(changes: Option<&[Change]>) -> String {
        let report = text("m.c4", "a..b", ("1234567", "abcdefa"), changes, &noun);
        report.lines().next().unwrap_or_default().to_string()
    }

    #[test]
    fn the_heading_counts_the_changes_in_the_range() {
        assert_eq!(
            heading(Some(&[added("a.b"), added("a.c")])),
            "m.c4: 2 changes in a..b (1234567..abcdefa)"
        );
    }

    #[test]
    fn the_same_model_at_both_is_no_change() {
        assert_eq!(heading(None), "m.c4: no change in a..b (1234567..abcdefa)");
    }

    #[test]
    fn a_change_to_the_views_alone_is_named_as_one() {
        assert_eq!(
            heading(Some(&[])),
            "m.c4: no element or relation changed in a..b (1234567..abcdefa); only the specification or views did"
        );
    }

    #[test]
    fn the_commits_are_named_by_seven_characters() {
        let report = text("m.c4", "a..b", ("1234567890", "abcdefabcd"), None, &noun);

        assert_eq!(report, "m.c4: no change in a..b (1234567..abcdefa)\n");
    }

    #[test]
    fn each_change_is_a_line_under_the_heading() {
        let report = text(
            "m.c4",
            "a..b",
            ("1234567", "abcdefa"),
            Some(&[added("a.b"), added("a.c")]),
            &noun,
        );

        assert_eq!(
            report.lines().skip(1).collect::<Vec<_>>(),
            ["  + <component> a.b", "  + <component> a.c"]
        );
    }

    fn range<'a>(from: &'a str, to: &'a str, from_merge_base: bool) -> Option<Range<'a>> {
        Some(Range {
            from,
            to,
            from_merge_base,
        })
    }

    #[test]
    fn two_dots_compare_the_two_revisions() {
        assert_eq!(parse_range("main..topic"), range("main", "topic", false));
    }

    #[test]
    fn three_dots_compare_from_the_merge_base() {
        assert_eq!(parse_range("main...topic"), range("main", "topic", true));
    }

    #[test]
    fn an_empty_side_is_head() {
        assert_eq!(parse_range("..topic"), range("HEAD", "topic", false));
        assert_eq!(parse_range("main..."), range("main", "HEAD", true));
    }

    #[test]
    fn a_revision_without_dots_is_not_a_range() {
        assert_eq!(parse_range("main"), None);
    }
}
