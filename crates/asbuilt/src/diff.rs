//! `asbuilt diff`'s decisions, pure over owned values: the range it
//! compares, what changed between the model at each end, and the text,
//! JSON, and pull request comment that name it.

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

impl Comparison {
    /// Whether it names an element or relation that changed.
    pub fn lists_changes(&self) -> bool {
        matches!(self, Self::Changes { changes, .. } if !changes.is_empty())
    }
}

/// The model in `text`, `None` being a revision with no model, which
/// reads as an empty one; `None` when asbuilt did not write it.
pub(crate) fn read_back(text: Option<&str>) -> Option<Written> {
    text.map_or_else(|| Some(Written::default()), read)
}

/// The model `before` and `after` compared, `None` being a revision with
/// no model; `label` is the path in the patch's header.
pub fn compare_models(before: Option<&str>, after: Option<&str>, label: &str) -> Comparison {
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

/// How `diff` reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// The report on stdout; for a model asbuilt did not write, the patch
    /// on stdout and a note on stderr.
    Text,
    /// One JSON object on stdout; stderr only for errors.
    Json,
    /// The pull request comment on stdout; stderr only for errors.
    Markdown,
}

/// The first line of the pull request comment, by which the action finds
/// the one it posted.
pub(crate) const MARKER: &str = "<!-- asbuilt-diff -->";

/// The second line of a comment that names no element or relation, so the
/// action posts none where there is none to update.
pub(crate) const NO_CHANGE_MARKER: &str = "<!-- asbuilt-diff: no change -->";

/// The pull request comment: the marker, a heading naming the model, the
/// count, and the two commits compared, then the changes, elements before
/// relations and each by change.
pub fn markdown(
    model: &str,
    commits: (&str, &str),
    comparison: &Comparison,
    drawn_at: Option<&str>,
    noun: &dyn Fn(&str) -> String,
) -> String {
    let span = format!("`{}..{}`", short(commits.0), short(commits.1));
    let model = code_span(model);
    // `quiet`: nothing to list, so the action posts no comment for it.
    let (changes, quiet, what, only) = match comparison {
        Comparison::Same { .. } => {
            let (what, only) = heading_words(None);
            (&[][..], true, what, only)
        }
        Comparison::Changes { changes, .. } => {
            let (what, only) = heading_words(Some(changes));
            (&changes[..], changes.is_empty(), what, only)
        }
        Comparison::Unreadable { .. } => (
            &[][..],
            false,
            "not a model this release wrote".to_string(),
            "; see the file's diff",
        ),
    };
    let mut out = format!("{MARKER}\n");
    if quiet {
        out.push_str(NO_CHANGE_MARKER);
        out.push('\n');
    }
    out.push_str(&format!("**{model}: {what} in {span}**{only}\n"));
    if changes.is_empty() {
        return out;
    }
    let lines: Vec<String> = by_change(changes)
        .into_iter()
        .map(|change| check::line(change, noun))
        .collect();
    let budget = LIST_BYTES.min(COMMENT_BYTES.saturating_sub(out.len() + WRAPPING_BYTES));
    let shown = fitting(&lines, budget);
    // Every line starts with `+`, `-`, or `~`, and a closing fence starts
    // its line, so no line can close this one.
    let block = |lines: &[&str]| format!("```diff\n{}\n```\n", lines.join("\n"));
    let (open, folded) = shown.split_at(shown.len().min(LISTED_OPEN));
    if !open.is_empty() {
        out.push_str(&format!("\n{}", block(open)));
    }
    if !folded.is_empty() {
        out.push_str(&format!(
            "\n<details><summary>{} more</summary>\n\n{}\n</details>\n",
            folded.len(),
            block(folded)
        ));
    }
    if shown.len() < lines.len() {
        out.push_str(&format!(
            "\n{} not shown, to fit in a GitHub comment.\n",
            changes::count(lines.len() - shown.len())
        ));
    }
    if let Some(root) = drawn_at {
        let (arg, page) = if root.is_empty() {
            (String::new(), format!("{DRAWN_IN}/views.html"))
        } else {
            (
                format!(" {}", shell_word(root)),
                format!("{root}/{DRAWN_IN}/views.html"),
            )
        };
        let command = format!("asbuilt docs{arg} --diff-from {} -o {DRAWN_IN}", commits.0);
        out.push_str(&format!(
            "\nTo draw it, check out `{}` and run {} at the top of the repository: each curated view is drawn as this diff on {}.\n",
            commits.1,
            code_span(&command),
            code_span(&page)
        ));
    }
    out
}

/// `word` as one word to a POSIX shell: as it is when every character is
/// one a shell leaves alone, else single-quoted.
fn shell_word(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._/-+=:@,%".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// Where the comment's command writes the tree it draws, from the root.
const DRAWN_IN: &str = "asbuilt-diff";

/// The changes the comment lists before it folds the rest away.
const LISTED_OPEN: usize = 50;

/// The most bytes of change lines a comment lists.
const LIST_BYTES: usize = 60_000;

/// GitHub refuses a comment past 65,536 characters; a byte count never
/// counts fewer.
const COMMENT_BYTES: usize = 65_536;

/// Room for what wraps the list: its fences, the fold, the line that
/// counts what was left out, and the command that draws it.
const WRAPPING_BYTES: usize = 512;

/// What a heading says changed, and what follows it: for `None`, the
/// same model at both.
fn heading_words(changes: Option<&[Change]>) -> (String, &'static str) {
    match changes {
        None => ("no change".to_string(), ""),
        Some([]) => (
            "no element or relation changed".to_string(),
            "; only the specification or views did",
        ),
        Some(changes) => (changes::count(changes.len()), ""),
    }
}

/// A commit as the reports name it: its first seven characters.
fn short(sha: &str) -> String {
    sha.chars().take(7).collect()
}

/// Elements before relations, and within each, added, then removed, then
/// changed, each in the order given.
fn by_change(changes: &[Change]) -> Vec<&Change> {
    let rank = |change: &Change| match change {
        Change::ElementAdded { .. } => 0,
        Change::ElementRemoved { .. } => 1,
        Change::ElementChanged { .. } => 2,
        Change::RelationAdded { .. } => 3,
        Change::RelationRemoved { .. } => 4,
        Change::RelationChanged { .. } => 5,
    };
    let mut ordered: Vec<&Change> = changes.iter().collect();
    ordered.sort_by_key(|change| rank(change));
    ordered
}

/// The lines, in order, that fit in `budget` bytes, each with its
/// newline, leaving out any that would not.
fn fitting(lines: &[String], budget: usize) -> Vec<&str> {
    let mut used = 0;
    lines
        .iter()
        .filter(|line| {
            let fits = used + line.len() < budget;
            if fits {
                used += line.len() + 1;
            }
            fits
        })
        .map(String::as_str)
        .collect()
}

/// `text` as inline code that no backtick in it can close.
fn code_span(text: &str) -> String {
    let text = check::one_line(text);
    let delimiter = "`".repeat(longest_backtick_run(&text) + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{delimiter}{pad}{text}{pad}{delimiter}")
}

/// The longest run of backticks in `text`.
fn longest_backtick_run(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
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
    let (what, only) = heading_words(changes);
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

    fn comment(comparison: &Comparison) -> String {
        comment_drawn_at(comparison, Some(""))
    }

    fn comment_drawn_at(comparison: &Comparison, drawn_at: Option<&str>) -> String {
        markdown(
            "m.c4",
            ("1234567890", "abcdefabcd"),
            comparison,
            drawn_at,
            &noun,
        )
    }

    /// The lines inside the comment's fenced blocks, one per change.
    fn listed(comment: &str) -> Vec<&str> {
        let mut inside = false;
        let mut lines = Vec::new();
        for line in comment.lines() {
            if line.starts_with("```") {
                inside = !inside;
            } else if inside {
                lines.push(line);
            }
        }
        lines
    }

    fn many(n: usize) -> Comparison {
        changed((0..n).map(|i| added(&format!("a.m{i}"))).collect())
    }

    #[test]
    fn the_comment_starts_with_its_marker_whatever_was_compared() {
        for comparison in [SAME, changed(Vec::new()), many(1), unreadable()] {
            let comment = comment(&comparison);

            assert_eq!(
                comment.lines().next(),
                Some(MARKER),
                "{comparison:?}:\n{comment}"
            );
        }
    }

    #[test]
    fn the_comment_heads_its_list_with_the_model_the_count_and_the_commits() {
        let comment = comment(&many(2));

        assert_eq!(
            comment.lines().nth(1),
            Some("**`m.c4`: 2 changes in `1234567..abcdefa`**"),
            "{comment}"
        );
    }

    #[test]
    fn the_comment_lists_elements_then_relations_each_by_change() {
        let relation = |from: &str| (from.to_string(), "b".to_string(), "calls".to_string());
        let (from, to, kind) = relation("r.changed");
        let relation_changed = Change::RelationChanged {
            from,
            to,
            kind,
            kind_was: None,
            label: false,
            gained: vec![],
            lost: vec![],
            technology: true,
        };
        let (from, to, kind) = relation("r.removed");
        let relation_removed = Change::RelationRemoved { from, to, kind };
        let (from, to, kind) = relation("r.added");
        let relation_added = Change::RelationAdded { from, to, kind };
        let element_changed = Change::ElementChanged {
            id: "e.changed".into(),
            kind: "component".into(),
            kind_was: None,
            fields: vec![asbuilt_core::ElementField::Title],
        };
        let element_removed = Change::ElementRemoved {
            id: "e.removed".into(),
            kind: "component".into(),
        };

        // Every kind in the reverse of its place, so a tie or a swap of
        // any two moves a line; the two additions keep the order given.
        let comment = comment(&changed(vec![
            relation_changed,
            relation_removed,
            relation_added,
            element_changed,
            element_removed,
            added("e.second"),
            added("e.first"),
        ]));

        assert_eq!(
            listed(&comment),
            [
                "+ <component> e.second",
                "+ <component> e.first",
                "- <component> e.removed",
                "~ <component> e.changed: title",
                "+ r.added -[calls]-> b",
                "- r.removed -[calls]-> b",
                "~ r.changed -> b: technology",
            ],
            "{comment}"
        );
    }

    #[test]
    fn fifty_changes_are_listed_without_a_fold() {
        let comment = comment(&many(50));

        assert_eq!(
            (listed(&comment).len(), comment.contains("<details>")),
            (50, false),
            "{comment}"
        );
    }

    #[test]
    fn past_fifty_changes_the_rest_are_folded() {
        let comment = comment(&many(52));

        let (open, folded) = comment
            .split_once("<details><summary>2 more</summary>")
            .unwrap_or_else(|| panic!("no fold naming the two it holds:\n{comment}"));
        assert_eq!(
            (listed(open).len(), listed(folded)),
            (50, vec!["+ <component> a.m50", "+ <component> a.m51"]),
            "{comment}"
        );
    }

    #[test]
    fn the_folded_list_is_set_off_from_its_summary_by_a_blank_line() {
        let comment = comment(&many(52));

        // GitHub renders Markdown inside `<details>` only after a blank
        // line; without one the list shows as raw text.
        assert!(
            comment.contains("<summary>2 more</summary>\n\n```diff\n"),
            "{comment}"
        );
    }

    /// 400 changes of about 200 bytes each: more than a comment holds.
    fn too_many() -> Comparison {
        let long = "m".repeat(200);
        changed((0..400).map(|i| added(&format!("{long}{i}"))).collect())
    }

    /// What the comment's line counting the changes it left out counts.
    fn left_out(comment: &str) -> Option<&str> {
        comment
            .lines()
            .find_map(|line| line.split_once(" not shown").map(|(count, _)| count))
    }

    #[test]
    fn a_list_past_github_s_limit_is_cut_to_fit_in_a_comment() {
        let comment = comment(&too_many());

        // GitHub refuses a comment past 65,536 characters.
        assert!(comment.len() <= 65_536, "{} bytes", comment.len());
    }

    #[test]
    fn a_cut_list_says_how_many_changes_it_left_out() {
        let comment = comment(&too_many());

        let shown = listed(&comment).len();
        assert_eq!(
            left_out(&comment),
            Some(changes::count(400 - shown).as_str()),
            "{shown} shown"
        );
    }

    #[test]
    fn a_line_too_long_for_the_comment_leaves_out_only_itself() {
        let long = "m".repeat(70_000);

        let comment = comment(&changed(vec![
            added("a.first"),
            added(&long),
            added("a.last"),
        ]));

        assert_eq!(
            listed(&comment),
            ["+ <component> a.first", "+ <component> a.last"],
            "{}",
            comment.len()
        );
    }

    #[test]
    fn a_long_backtick_run_does_not_take_the_comment_past_github_s_limit() {
        let run = format!("a.{}", "`".repeat(30_000));
        let mut changes: Vec<Change> = (0..120).map(|i| added(&format!("{:0225}", i))).collect();
        changes.push(added(&run));

        let comment = comment(&changed(changes));

        assert!(comment.len() <= 65_536, "{} bytes", comment.len());
    }

    #[test]
    fn a_long_model_path_does_not_take_the_comment_past_github_s_limit() {
        let comment = markdown(
            &"m".repeat(10_000),
            ("1234567890", "abcdefabcd"),
            &too_many(),
            Some(""),
            &noun,
        );

        assert!(comment.len() <= 65_536, "{} bytes", comment.len());
    }

    #[test]
    fn a_first_line_too_long_for_the_comment_leaves_no_empty_list() {
        let comment = comment(&changed(vec![added(&"m".repeat(70_000))]));

        assert_eq!(
            comment.lines().filter(|l| l.starts_with("```")).count(),
            0,
            "{}",
            comment.lines().rev().take(4).collect::<Vec<_>>().join("\n")
        );
    }

    /// `n` changes whose lines are 239 bytes each, so 250 of them with
    /// their newlines are exactly the 60,000 bytes a comment lists.
    fn at_the_budget(n: usize) -> Comparison {
        changed((0..n).map(|i| added(&format!("{i:0225}"))).collect())
    }

    #[test]
    fn a_list_that_fills_the_budget_exactly_is_listed_whole() {
        let comment = comment(&at_the_budget(250));

        assert_eq!(listed(&comment).len(), 250, "{}", comment.len());
    }

    #[test]
    fn a_list_one_line_past_the_budget_leaves_that_line_out() {
        let comment = comment(&at_the_budget(251));

        assert_eq!(left_out(&comment), Some("1 change"));
    }

    #[test]
    fn a_cut_list_s_heading_counts_every_change() {
        let comment = comment(&at_the_budget(251));

        assert_eq!(
            comment.lines().nth(1),
            Some("**`m.c4`: 251 changes in `1234567..abcdefa`**")
        );
    }

    #[test]
    fn lines_fit_up_to_the_budget_counting_each_newline() {
        let lines = ["aaa".to_string(), "bbb".to_string()];

        assert_eq!(
            [fitting(&lines, 8), fitting(&lines, 7), fitting(&lines, 3)],
            [vec!["aaa", "bbb"], vec!["aaa"], vec![]]
        );
    }

    #[test]
    fn a_line_past_the_budget_leaves_room_for_the_lines_after_it() {
        let lines = ["aaa".to_string(), "bbbbbbbb".to_string(), "ccc".to_string()];

        assert_eq!(fitting(&lines, 8), ["aaa", "ccc"]);
    }

    #[test]
    fn a_comment_that_names_no_element_or_relation_is_marked_as_no_change() {
        for comparison in [SAME, changed(Vec::new())] {
            let comment = comment(&comparison);

            // The action matches this line, so it is spelled out.
            assert_eq!(
                comment.lines().nth(1),
                Some("<!-- asbuilt-diff: no change -->"),
                "{comparison:?}:\n{comment}"
            );
        }
    }

    #[test]
    fn a_comment_with_something_to_say_is_not_marked_as_no_change() {
        for comparison in [many(1), unreadable()] {
            let comment = comment(&comparison);

            assert!(
                !comment.contains(NO_CHANGE_MARKER),
                "{comparison:?}:\n{comment}"
            );
        }
    }

    #[test]
    fn a_change_to_the_views_alone_is_told_apart_from_no_change_in_the_comment() {
        assert_ne!(
            comment(&SAME).lines().nth(2),
            comment(&changed(Vec::new())).lines().nth(2)
        );
    }

    /// The code spans in `line`, in order.
    fn code_spans(line: &str) -> Vec<&str> {
        line.split('`').skip(1).step_by(2).collect()
    }

    const DRAW: &str = "asbuilt docs --diff-from 1234567890 -o asbuilt-diff";

    #[test]
    fn only_a_comparison_that_names_a_change_lists_changes() {
        let lists: Vec<bool> = [SAME, changed(Vec::new()), unreadable(), many(1)]
            .iter()
            .map(Comparison::lists_changes)
            .collect();

        assert_eq!(lists, [false, false, false, true]);
    }

    #[test]
    fn a_comment_that_lists_changes_ends_with_the_command_that_draws_them() {
        for comparison in [many(1), many(LISTED_OPEN + 1), too_many()] {
            let comment = comment(&comparison);

            let last = comment.lines().last().unwrap_or_default();
            assert!(code_spans(last).contains(&DRAW), "{comment}");
        }
    }

    #[test]
    fn a_comment_that_lists_no_change_gives_no_command() {
        for comparison in [SAME, changed(Vec::new()), unreadable()] {
            let comment = comment(&comparison);

            assert!(!comment.contains("--diff-from"), "{comment}");
        }
    }

    /// The code spans of the comment's last line.
    fn last_spans(comment: &str) -> Vec<&str> {
        code_spans(comment.lines().last().unwrap_or_default())
    }

    #[test]
    fn the_command_names_where_it_writes_the_curated_views_page() {
        let comment = comment(&many(1));

        assert!(
            last_spans(&comment).contains(&"asbuilt-diff/views.html"),
            "{comment}"
        );
    }

    #[test]
    fn the_command_is_run_with_the_later_commit_checked_out() {
        let comment = comment(&many(1));

        assert!(last_spans(&comment).contains(&"abcdefabcd"), "{comment}");
    }

    #[test]
    fn the_command_names_a_root_below_the_repository_s_top() {
        let comment = comment_drawn_at(&many(1), Some("services/api"));

        assert_eq!(
            last_spans(&comment)[1..],
            [
                "asbuilt docs services/api --diff-from 1234567890 -o asbuilt-diff",
                "services/api/asbuilt-diff/views.html"
            ],
            "{comment}"
        );
    }

    #[test]
    fn a_root_a_shell_would_split_is_quoted_in_the_command() {
        let comment = comment_drawn_at(&many(1), Some("my app's"));

        assert_eq!(
            last_spans(&comment)[1],
            "asbuilt docs 'my app'\\''s' --diff-from 1234567890 -o asbuilt-diff",
            "{comment}"
        );
    }

    #[test]
    fn a_comment_whose_later_commit_has_no_model_gives_no_command() {
        let comment = comment_drawn_at(&many(1), None);

        assert!(!comment.contains("--diff-from"), "{comment}");
    }

    #[test]
    fn an_unreadable_model_s_comment_is_its_marker_and_one_line() {
        let comment = comment(&unreadable());

        assert_eq!(comment.lines().count(), 2, "{comment}");
    }

    #[test]
    fn every_comment_names_the_model_and_the_commits_in_its_heading() {
        for comparison in [SAME, changed(Vec::new()), unreadable(), many(1)] {
            let comment = comment(&comparison);

            let heading = comment
                .lines()
                .find(|line| line.starts_with("**"))
                .unwrap_or_default();
            assert!(
                heading.starts_with("**`m.c4`: ") && heading.contains(" `1234567..abcdefa`**"),
                "{comparison:?}:\n{comment}"
            );
        }
    }

    #[test]
    fn a_path_that_starts_or_ends_with_a_backtick_is_set_off_by_spaces() {
        assert_eq!(
            [code_span("m.c4"), code_span("`m"), code_span("m`")],
            ["`m.c4`", "`` `m ``", "`` m` ``"]
        );
    }

    #[test]
    fn a_name_with_a_newline_stays_on_its_change_s_line() {
        let relabeled = Change::RelationChanged {
            from: "a".into(),
            to: "b".into(),
            kind: "calls".into(),
            kind_was: None,
            label: true,
            gained: vec!["x\n@someone".into()],
            lost: vec![],
            technology: false,
        };

        let comment = comment(&changed(vec![relabeled]));

        assert_eq!(listed(&comment), ["~ a -> b: + x\\n@someone"], "{comment}");
    }

    #[test]
    fn a_model_path_with_backticks_stays_in_its_code_span() {
        let comment = markdown(
            "m`@someone`.c4",
            ("1234567890", "abcdefabcd"),
            &many(1),
            Some(""),
            &noun,
        );

        assert_eq!(
            comment.lines().nth(1),
            Some("**``m`@someone`.c4``: 1 change in `1234567..abcdefa`**"),
            "{comment}"
        );
    }

    #[test]
    fn a_name_with_backticks_cannot_close_the_list() {
        let comment = comment(&changed(vec![added("a.```b"), added("a.c")]));

        assert_eq!(
            listed(&comment),
            ["+ <component> a.```b", "+ <component> a.c"],
            "{comment}"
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
