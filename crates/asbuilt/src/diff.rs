//! `asbuilt diff`'s decisions, pure over owned values: the range it
//! compares, what changed between the model at each end, and the text and
//! JSON that name it.

use asbuilt_core::{Change, Outcome, Written, check, compare, read};

use crate::{Text, changes};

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
    /// The same text at both revisions, and whether it is a model
    /// asbuilt wrote.
    Same { readable: bool },
    /// Every element and relation added, removed, or changed, and the
    /// unified diff between the two texts.
    Changes { changes: Vec<Change>, patch: String },
    /// A model asbuilt did not write, so only its lines can be compared:
    /// the unified diff between the two texts.
    Unreadable { patch: String },
}

/// The model `before` and `after` compared, `None` being a revision with
/// no model; `label` is the path in the patch's header.
pub fn compare_models(before: Option<&str>, after: Option<&str>, label: &str) -> Comparison {
    let read_back = |text: Option<&str>| text.map_or_else(|| Some(Written::default()), read);
    let models = read_back(before).zip(read_back(after));
    match (
        compare(before.unwrap_or(""), after.unwrap_or(""), label),
        models,
    ) {
        (Outcome::Current, models) => Comparison::Same {
            readable: models.is_some(),
        },
        (Outcome::Drift(patch), Some((before, after))) => Comparison::Changes {
            changes: check::changes(&before, &after),
            patch,
        },
        (Outcome::Drift(patch), None) => Comparison::Unreadable { patch },
    }
}

/// The JSON report: `check --format json`'s fields under each end of
/// `range` as typed and the commit compared there (the merge base, for
/// the earlier end of `<a>...<b>`), with `changed` in place of `current`.
pub fn json(
    model: &str,
    range: &Range<'_>,
    commits: (&str, &str),
    comparison: &Comparison,
    noun: &dyn Fn(&str) -> String,
) -> serde_json::Value {
    let (changes, patch) = match comparison {
        Comparison::Same { readable } => (readable.then_some(&[][..]), None),
        Comparison::Changes { changes, patch } => (Some(&changes[..]), Some(patch.as_str())),
        Comparison::Unreadable { patch } => (None, Some(patch.as_str())),
    };
    let mut report = changes::report_fields(changes, patch, noun);
    report.insert("model".into(), model.into());
    report.insert(
        "from".into(),
        serde_json::json!({"rev": range.from, "commit": commits.0}),
    );
    report.insert(
        "to".into(),
        serde_json::json!({"rev": range.to, "commit": commits.1}),
    );
    report.insert("changed".into(), patch.is_some().into());
    serde_json::Value::Object(report)
}

/// The text report: a heading naming the model, the range as typed, and
/// the two commits compared, then one line per change; for a model
/// asbuilt did not write, the patch, with a note on stderr.
pub fn text(
    model: &str,
    range: &str,
    commits: (&str, &str),
    comparison: &Comparison,
    noun: &dyn Fn(&str) -> String,
) -> Text {
    let changes = match comparison {
        Comparison::Same { .. } => None,
        Comparison::Changes { changes, .. } => Some(&changes[..]),
        Comparison::Unreadable { patch } => {
            return Text {
                out: patch.clone(),
                err: format!("{model}: not a model this release wrote in {range}; see the diff\n"),
            };
        }
    };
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
    Text {
        out,
        err: String::new(),
    }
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
        let Comparison::Changes { changes, .. } = compare_models(None, Some(MODEL), "m.c4") else {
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
        let Comparison::Changes { changes, .. } = compare_models(Some(MODEL), None, "m.c4") else {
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
            Comparison::Same { readable: true }
        );
    }

    #[test]
    fn a_model_whose_views_alone_changed_has_no_changes() {
        let retitled = MODEL.replacen("title 'Overview'", "title 'Everything'", 1);

        let comparison = compare_models(Some(MODEL), Some(&retitled), "m.c4");

        let Comparison::Changes { changes, .. } = comparison else {
            panic!("expected Changes, got {comparison:?}");
        };
        assert_eq!(changes, []);
    }

    #[test]
    fn a_readable_model_s_changes_come_with_the_diff_of_its_lines() {
        let retitled = MODEL.replacen("title 'Overview'", "title 'Everything'", 1);

        let comparison = compare_models(Some(MODEL), Some(&retitled), "m.c4");

        let Comparison::Changes { patch, .. } = comparison else {
            panic!("expected Changes, got {comparison:?}");
        };
        assert_eq!(
            patch.lines().take(2).collect::<Vec<_>>(),
            ["--- a/m.c4", "+++ b/m.c4"]
        );
    }

    #[test]
    fn one_model_asbuilt_did_not_write_at_both_revisions_is_the_same_and_unreadable() {
        let mine = MODEL.replacen("// GENERATED by asbuilt.", "// mine.", 1);

        assert_eq!(
            compare_models(Some(&mine), Some(&mine), "m.c4"),
            Comparison::Same { readable: false }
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

    const SAME: Comparison = Comparison::Same { readable: true };

    fn changed(changes: Vec<Change>) -> Comparison {
        Comparison::Changes {
            changes,
            patch: "--- a/m.c4\n".into(),
        }
    }

    fn unreadable() -> Comparison {
        Comparison::Unreadable {
            patch: "--- a/m.c4\n".into(),
        }
    }

    fn report_text(commits: (&str, &str), comparison: &Comparison) -> Text {
        text("m.c4", "a..b", commits, comparison, &noun)
    }

    fn heading(comparison: &Comparison) -> String {
        let report = report_text(("1234567", "abcdefa"), comparison);
        report.out.lines().next().unwrap_or_default().to_string()
    }

    #[test]
    fn the_heading_counts_the_changes_in_the_range() {
        assert_eq!(
            heading(&changed(vec![added("a.b"), added("a.c")])),
            "m.c4: 2 changes in a..b (1234567..abcdefa)"
        );
    }

    #[test]
    fn the_same_model_at_both_is_no_change() {
        assert_eq!(heading(&SAME), "m.c4: no change in a..b (1234567..abcdefa)");
    }

    #[test]
    fn a_change_to_the_views_alone_is_named_as_one() {
        assert_eq!(
            heading(&changed(Vec::new())),
            "m.c4: no element or relation changed in a..b (1234567..abcdefa); only the specification or views did"
        );
    }

    #[test]
    fn the_commits_are_named_by_seven_characters() {
        let report = report_text(("1234567890", "abcdefabcd"), &SAME);

        assert_eq!(report.out, "m.c4: no change in a..b (1234567..abcdefa)\n");
    }

    #[test]
    fn each_change_is_a_line_under_the_heading() {
        let report = report_text(
            ("1234567", "abcdefa"),
            &changed(vec![added("a.b"), added("a.c")]),
        );

        assert_eq!(
            report.out.lines().skip(1).collect::<Vec<_>>(),
            ["  + <component> a.b", "  + <component> a.c"]
        );
    }

    #[test]
    fn a_found_model_s_text_says_nothing_on_stderr() {
        let report = report_text(("1234567", "abcdefa"), &changed(vec![added("a.b")]));

        assert_eq!(report.err, "");
    }

    #[test]
    fn an_unreadable_model_s_text_is_its_patch() {
        let report = report_text(("1234567", "abcdefa"), &unreadable());

        assert_eq!(report.out, "--- a/m.c4\n");
    }

    #[test]
    fn an_unreadable_model_s_text_names_the_model_and_range_on_stderr() {
        let report = report_text(("1234567", "abcdefa"), &unreadable());

        assert!(
            report.err.starts_with("m.c4: ") && report.err.contains(" a..b"),
            "{}",
            report.err
        );
    }

    fn report(comparison: &Comparison) -> serde_json::Value {
        let range = Range {
            from: "main",
            to: "HEAD",
            from_merge_base: false,
        };
        json(
            "m.c4",
            &range,
            ("1234567890", "abcdefabcd"),
            comparison,
            &noun,
        )
    }

    #[test]
    fn the_json_names_each_revision_as_typed_and_the_commit_it_resolved_to() {
        let report = report(&SAME);

        assert_eq!(
            (&report["from"], &report["to"]),
            (
                &serde_json::json!({"rev": "main", "commit": "1234567890"}),
                &serde_json::json!({"rev": "HEAD", "commit": "abcdefabcd"})
            )
        );
    }

    #[test]
    fn the_same_model_at_both_is_unchanged_with_no_diff() {
        let report = report(&SAME);

        assert_eq!(
            (&report["changed"], &report["changes"], &report["diff"]),
            (
                &serde_json::json!(false),
                &serde_json::json!([]),
                &serde_json::Value::Null
            )
        );
    }

    #[test]
    fn the_same_unreadable_model_at_both_is_unchanged_with_no_changes_to_name() {
        let report = report(&Comparison::Same { readable: false });

        assert_eq!(
            (
                &report["changed"],
                &report["readable"],
                &report["changes"],
                &report["diff"]
            ),
            (
                &serde_json::json!(false),
                &serde_json::json!(false),
                &serde_json::Value::Null,
                &serde_json::Value::Null
            )
        );
    }

    #[test]
    fn changes_are_listed_as_check_lists_them_beside_the_diff() {
        let report = report(&changed(vec![added("a.b")]));

        assert_eq!(
            (
                &report["changed"],
                &report["readable"],
                &report["changes"],
                &report["diff"]
            ),
            (
                &serde_json::json!(true),
                &serde_json::json!(true),
                &serde_json::json!([crate::changes::json(&added("a.b"), &noun)]),
                &serde_json::json!("--- a/m.c4\n")
            )
        );
    }

    #[test]
    fn a_change_to_the_views_alone_is_changed_with_no_changes() {
        let report = report(&changed(Vec::new()));

        assert_eq!(
            (&report["changed"], &report["changes"]),
            (&serde_json::json!(true), &serde_json::json!([]))
        );
    }

    #[test]
    fn an_unreadable_model_is_changed_with_no_changes_to_name_and_the_diff() {
        let report = report(&unreadable());

        assert_eq!(
            (
                &report["changed"],
                &report["readable"],
                &report["changes"],
                &report["diff"]
            ),
            (
                &serde_json::json!(true),
                &serde_json::json!(false),
                &serde_json::Value::Null,
                &serde_json::json!("--- a/m.c4\n")
            )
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
