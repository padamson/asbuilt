//! The drift check: the committed model against a fresh survey, as a
//! unified diff when they differ, and as the changes behind it (an
//! element added, a relation's items) when the committed model is one
//! asbuilt wrote. Line endings are normalized first so a consumer with
//! `autocrlf` gets a clean check.

use similar::TextDiff;

use crate::read::{Written, WrittenElement, WrittenRelation, normalize, read};

/// What the comparison found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Current,
    /// A unified diff from the committed text to the fresh one.
    Drift(String),
}

/// Compare the committed text with the fresh survey; `label` is the
/// path shown in the diff header.
pub fn compare(committed: &str, fresh: &str, label: &str) -> Outcome {
    let committed = normalize(committed);
    let fresh = normalize(fresh);
    if committed == fresh {
        return Outcome::Current;
    }
    let diff = TextDiff::from_lines(&committed, &fresh)
        .unified_diff()
        .header(&format!("a/{label}"), &format!("b/{label}"))
        .to_string();
    Outcome::Drift(diff)
}

/// One difference between the committed model and a fresh survey, named
/// by what changed rather than which lines did. Ids are as the file
/// writes them; kinds are the specification's keywords.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    ElementAdded {
        id: String,
        kind: String,
    },
    ElementRemoved {
        id: String,
        kind: String,
    },
    /// An element in both, with the fields that differ in the order emit
    /// writes them; `kind` is the fresh one, `kind_was` the committed one
    /// when it changed.
    ElementChanged {
        id: String,
        kind: String,
        kind_was: Option<String>,
        fields: Vec<ElementField>,
    },
    RelationAdded {
        from: String,
        to: String,
        kind: String,
    },
    RelationRemoved {
        from: String,
        to: String,
        kind: String,
    },
    /// A relation in both: its fresh kind and the committed one when it
    /// changed, whether its label changed and the names it gained and
    /// lost, and whether its technology changed. The names are the label
    /// split on `, ` (a surveyed relation's items, an external's title in
    /// its pieces), so they describe a label change; a reorder or a repeat
    /// changes the label with none gained or lost.
    RelationChanged {
        from: String,
        to: String,
        kind: String,
        kind_was: Option<String>,
        label: bool,
        gained: Vec<String>,
        lost: Vec<String>,
        technology: bool,
    },
}

/// An element field that can change, in the order emit writes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ElementField {
    Kind,
    Title,
    Description,
    Technology,
    Path,
    Tags,
}

impl ElementField {
    /// The field's name in the `.c4` file.
    pub fn name(self) -> &'static str {
        match self {
            ElementField::Kind => "kind",
            ElementField::Title => "title",
            ElementField::Description => "description",
            ElementField::Technology => "technology",
            ElementField::Path => "path",
            ElementField::Tags => "tags",
        }
    }
}

/// One change as a line: elements by the language's noun and id,
/// relations in the model file's arrow form, with a backslash and any
/// character [`one_line`] escapes written as its escape.
pub fn line(change: &Change, noun: &dyn Fn(&str) -> String) -> String {
    escape(&describe(change, noun), |c| {
        c == '\\' || breaks_or_reorders(c)
    })
}

/// `text` with each character that would break its line or reorder it
/// written as its escape (`\n` for a newline).
pub fn one_line(text: &str) -> String {
    escape(text, breaks_or_reorders)
}

/// A control character, a line or paragraph separator, or a bidirectional
/// embedding, override, or isolate.
fn breaks_or_reorders(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

fn escape(text: &str, escaped: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if escaped(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

fn describe(change: &Change, noun: &dyn Fn(&str) -> String) -> String {
    match change {
        Change::ElementAdded { id, kind } => format!("+ {} {id}", noun(kind)),
        Change::ElementRemoved { id, kind } => format!("- {} {id}", noun(kind)),
        Change::ElementChanged {
            id,
            kind,
            kind_was: _,
            fields,
        } => {
            let fields: Vec<&str> = fields.iter().map(|f| f.name()).collect();
            format!("~ {} {id}: {}", noun(kind), fields.join(", "))
        }
        Change::RelationAdded { from, to, kind } => format!("+ {from} -[{kind}]-> {to}"),
        Change::RelationRemoved { from, to, kind } => format!("- {from} -[{kind}]-> {to}"),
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
            let mut parts = Vec::new();
            if let Some(was) = kind_was {
                parts.push(format!("{was} to {kind}"));
            }
            parts.extend(gained.iter().map(|name| format!("+ {name}")));
            parts.extend(lost.iter().map(|name| format!("- {name}")));
            if *label && gained.is_empty() && lost.is_empty() {
                parts.push("label".to_string());
            }
            if *technology {
                parts.push("technology".to_string());
            }
            format!("~ {from} -> {to}: {}", parts.join(", "))
        }
    }
}

/// The changes from the committed text to the fresh one, or `None` when
/// either is not a model asbuilt wrote (the diff is then all there is).
pub fn summarize(committed: &str, fresh: &str) -> Option<Vec<Change>> {
    Some(changes(&read(committed)?, &read(fresh)?))
}

/// Every element added, removed or changed, then every relation, each in
/// id order.
pub fn changes(committed: &Written, fresh: &Written) -> Vec<Change> {
    let mut out = Vec::new();
    for (id, element) in &fresh.elements {
        match committed.elements.get(id) {
            None => out.push(Change::ElementAdded {
                id: id.clone(),
                kind: element.kind.clone(),
            }),
            Some(before) => {
                let fields = element_fields(before, element);
                if !fields.is_empty() {
                    out.push(Change::ElementChanged {
                        id: id.clone(),
                        kind: element.kind.clone(),
                        kind_was: (before.kind != element.kind).then(|| before.kind.clone()),
                        fields,
                    });
                }
            }
        }
    }
    for (id, element) in &committed.elements {
        if !fresh.elements.contains_key(id) {
            out.push(Change::ElementRemoved {
                id: id.clone(),
                kind: element.kind.clone(),
            });
        }
    }
    sort_by_id(&mut out);
    let mut relations = Vec::new();
    for ((from, to), relation) in &fresh.relations {
        let pair = (from.clone(), to.clone());
        match committed.relations.get(&pair) {
            None => relations.push(Change::RelationAdded {
                from: from.clone(),
                to: to.clone(),
                kind: relation.kind.clone(),
            }),
            Some(before) => {
                if let Some(change) = relation_change(from, to, before, relation) {
                    relations.push(change);
                }
            }
        }
    }
    for ((from, to), relation) in &committed.relations {
        if !fresh.relations.contains_key(&(from.clone(), to.clone())) {
            relations.push(Change::RelationRemoved {
                from: from.clone(),
                to: to.clone(),
                kind: relation.kind.clone(),
            });
        }
    }
    sort_by_id(&mut relations);
    out.extend(relations);
    out
}

/// Element changes by id, relation changes by source then target.
fn sort_by_id(changes: &mut [Change]) {
    changes.sort_by(|a, b| key(a).cmp(&key(b)));
}

fn key(change: &Change) -> (&str, &str) {
    match change {
        Change::ElementAdded { id, .. }
        | Change::ElementRemoved { id, .. }
        | Change::ElementChanged { id, .. } => (id, ""),
        Change::RelationAdded { from, to, .. }
        | Change::RelationRemoved { from, to, .. }
        | Change::RelationChanged { from, to, .. } => (from, to),
    }
}

fn element_fields(before: &WrittenElement, after: &WrittenElement) -> Vec<ElementField> {
    [
        (ElementField::Kind, before.kind != after.kind),
        (ElementField::Title, before.title != after.title),
        (
            ElementField::Description,
            before.description != after.description,
        ),
        (
            ElementField::Technology,
            before.technology != after.technology,
        ),
        (ElementField::Path, before.path != after.path),
        (ElementField::Tags, before.tags != after.tags),
    ]
    .into_iter()
    .filter_map(|(field, differs)| differs.then_some(field))
    .collect()
}

fn relation_change(
    from: &str,
    to: &str,
    before: &WrittenRelation,
    after: &WrittenRelation,
) -> Option<Change> {
    let (old, new) = (
        items(before.label.as_deref()),
        items(after.label.as_deref()),
    );
    let gained: Vec<String> = new.iter().filter(|n| !old.contains(n)).cloned().collect();
    let lost: Vec<String> = old.iter().filter(|n| !new.contains(n)).cloned().collect();
    let kind_was = (before.kind != after.kind).then(|| before.kind.clone());
    let label = before.label != after.label;
    let technology = before.technology != after.technology;
    if kind_was.is_none() && !label && !technology {
        return None;
    }
    Some(Change::RelationChanged {
        from: from.to_string(),
        to: to.to_string(),
        kind: after.kind.clone(),
        kind_was,
        label,
        gained,
        lost,
        technology,
    })
}

/// A relation's label split into the items emit joined to write it.
pub(crate) fn items(label: Option<&str>) -> Vec<String> {
    label
        .map(|label| label.split(", ").map(str::to_string).collect())
        .unwrap_or_default()
}

/// Written models to compare, built by hand, for this module's tests and
/// those of the modules that compare models.
#[cfg(test)]
pub(crate) mod fixtures {
    use crate::read::{Written, WrittenElement, WrittenRelation};

    /// Rust's nouns for the two kinds the tests name, as the CLI gets them
    /// from its front-end; any other kind keeps its name.
    pub(crate) fn noun(kind: &str) -> String {
        match kind {
            "container" => "crate",
            "component" => "module",
            other => other,
        }
        .to_string()
    }

    pub(crate) fn element(kind: &str, title: &str) -> WrittenElement {
        WrittenElement {
            kind: kind.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    pub(crate) fn relation(kind: &str, label: Option<&str>) -> WrittenRelation {
        WrittenRelation {
            kind: kind.into(),
            label: label.map(str::to_string),
            technology: None,
        }
    }

    pub(crate) fn written(
        elements: &[(&str, WrittenElement)],
        relations: &[(&str, &str, WrittenRelation)],
    ) -> Written {
        Written {
            elements: elements
                .iter()
                .map(|(id, e)| (id.to_string(), e.clone()))
                .collect(),
            relations: relations
                .iter()
                .map(|(from, to, r)| ((from.to_string(), to.to_string()), r.clone()))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    fn line(change: Change) -> String {
        super::line(&change, &noun)
    }

    #[test]
    fn an_added_element_is_named_by_the_language_s_noun() {
        assert_eq!(
            line(Change::ElementAdded {
                id: "app.store".into(),
                kind: "component".into()
            }),
            "+ module app.store"
        );
    }

    #[test]
    fn a_removed_element_of_a_kind_without_a_noun_keeps_the_kind() {
        assert_eq!(
            line(Change::ElementRemoved {
                id: "node_driver".into(),
                kind: "process".into()
            }),
            "- process node_driver"
        );
    }

    #[test]
    fn a_changed_element_lists_its_fields() {
        assert_eq!(
            line(Change::ElementChanged {
                id: "app".into(),
                kind: "container".into(),
                kind_was: None,
                fields: vec![ElementField::Description, ElementField::Tags]
            }),
            "~ crate app: description, tags"
        );
    }

    #[test]
    fn an_added_relation_is_written_in_the_model_s_arrow_form() {
        assert_eq!(
            line(Change::RelationAdded {
                from: "app.client".into(),
                to: "app.store".into(),
                kind: "calls".into()
            }),
            "+ app.client -[calls]-> app.store"
        );
    }

    #[test]
    fn a_removed_relation_is_written_in_the_model_s_arrow_form() {
        assert_eq!(
            line(Change::RelationRemoved {
                from: "app.client".into(),
                to: "app.server".into(),
                kind: "calls".into()
            }),
            "- app.client -[calls]-> app.server"
        );
    }

    #[test]
    fn a_changed_relation_lists_its_kind_names_and_technology() {
        assert_eq!(
            line(Change::RelationChanged {
                from: "a".into(),
                to: "b".into(),
                kind: "constructs".into(),
                kind_was: Some("calls".into()),
                label: true,
                gained: vec!["New".into()],
                lost: vec!["old".into()],
                technology: true
            }),
            "~ a -> b: calls to constructs, + New, - old, technology"
        );
    }

    #[test]
    fn a_relation_whose_technology_alone_changed_says_only_technology() {
        assert_eq!(
            line(Change::RelationChanged {
                from: "a".into(),
                to: "b".into(),
                kind: "uses".into(),
                kind_was: None,
                label: false,
                gained: vec![],
                lost: vec![],
                technology: true
            }),
            "~ a -> b: technology"
        );
    }

    #[test]
    fn a_relabeled_relation_with_no_name_gained_or_lost_says_label() {
        assert_eq!(
            line(Change::RelationChanged {
                from: "a".into(),
                to: "b".into(),
                kind: "uses".into(),
                kind_was: None,
                label: true,
                gained: vec![],
                lost: vec![],
                technology: false
            }),
            "~ a -> b: label"
        );
    }

    fn gaining(name: &str) -> String {
        line(Change::RelationChanged {
            from: "a".into(),
            to: "b".into(),
            kind: "uses".into(),
            kind_was: None,
            label: true,
            gained: vec![name.into()],
            lost: vec![],
            technology: false,
        })
    }

    #[test]
    fn a_name_s_other_characters_are_written_as_they_are() {
        assert_eq!(gaining("café \"x\" 'y'"), "~ a -> b: + café \"x\" 'y'");
    }

    #[test]
    fn a_backslash_in_a_name_is_told_apart_from_an_escape() {
        assert_eq!(gaining("x\\ny"), "~ a -> b: + x\\\\ny");
    }

    #[test]
    fn a_name_with_a_line_separator_or_a_direction_override_keeps_its_line_in_order() {
        for c in [
            '\u{2028}', '\u{2029}', '\u{202a}', '\u{202e}', '\u{2066}', '\u{2069}',
        ] {
            assert_eq!(
                gaining(&format!("x{c}y")),
                format!("~ a -> b: + x{}y", c.escape_default()),
                "U+{:04X}",
                u32::from(c)
            );
        }
    }

    #[test]
    fn a_name_with_a_control_character_stays_on_its_change_s_line() {
        assert_eq!(
            line(Change::RelationChanged {
                from: "a".into(),
                to: "b".into(),
                kind: "uses".into(),
                kind_was: None,
                label: true,
                gained: vec!["x\n::error::y\u{1b}[31m".into()],
                lost: vec![],
                technology: false
            }),
            "~ a -> b: + x\\n::error::y\\u{1b}[31m"
        );
    }

    #[test]
    fn identical_text_is_current() {
        assert_eq!(compare("a\nb\n", "a\nb\n", "m.c4"), Outcome::Current);
    }

    #[test]
    fn crlf_in_the_committed_text_is_not_drift() {
        assert_eq!(compare("a\r\nb\r\n", "a\nb\n", "m.c4"), Outcome::Current);
    }

    #[test]
    fn a_changed_line_is_drift_with_both_versions_and_the_label_in_the_header() {
        match compare("a\nb\nc\n", "a\nB\nc\n", "docs/model.c4") {
            Outcome::Drift(diff) => {
                assert!(
                    diff.starts_with("--- a/docs/model.c4\n+++ b/docs/model.c4\n"),
                    "{diff}"
                );
                assert!(diff.contains("\n-b\n"), "{diff}");
                assert!(diff.contains("\n+B\n"), "{diff}");
            }
            other => panic!("expected Drift, got {other:?}"),
        }
    }

    #[test]
    fn an_added_line_is_drift() {
        assert!(matches!(compare("a\n", "a\nb\n", "m"), Outcome::Drift(_)));
    }

    fn base() -> Written {
        written(
            &[
                ("app", element("container", "app")),
                ("app.server", element("component", "server")),
            ],
            &[(
                "app",
                "app.server",
                relation("calls", Some("Server, serve")),
            )],
        )
    }

    #[test]
    fn identical_models_have_no_changes() {
        assert_eq!(changes(&base(), &base()), vec![]);
    }

    #[test]
    fn an_element_only_in_the_fresh_model_is_added() {
        let mut fresh = base();
        fresh
            .elements
            .insert("app.client".into(), element("component", "client"));
        assert_eq!(
            changes(&base(), &fresh),
            vec![Change::ElementAdded {
                id: "app.client".into(),
                kind: "component".into()
            }]
        );
    }

    #[test]
    fn an_element_only_in_the_committed_model_is_removed() {
        let mut committed = base();
        committed
            .elements
            .insert("app.old".into(), element("component", "old"));
        assert_eq!(
            changes(&committed, &base()),
            vec![Change::ElementRemoved {
                id: "app.old".into(),
                kind: "component".into()
            }]
        );
    }

    #[test]
    fn an_element_s_changed_fields_are_named_in_emit_s_order() {
        let mut fresh = base();
        let server = fresh.elements.get_mut("app.server").unwrap();
        server.path = Some("app/src/server/mod.rs".into());
        server.description = Some("Serves.".into());
        assert_eq!(
            changes(&base(), &fresh),
            vec![Change::ElementChanged {
                id: "app.server".into(),
                kind: "component".into(),
                kind_was: None,
                fields: vec![ElementField::Description, ElementField::Path]
            }]
        );
    }

    #[test]
    fn an_element_s_kind_change_names_both_kinds() {
        let mut fresh = base();
        fresh.elements.get_mut("app.server").unwrap().kind = "bin".into();
        assert_eq!(
            changes(&base(), &fresh),
            vec![Change::ElementChanged {
                id: "app.server".into(),
                kind: "bin".into(),
                kind_was: Some("component".into()),
                fields: vec![ElementField::Kind]
            }]
        );
    }

    #[test]
    fn a_relation_only_in_the_fresh_model_is_added() {
        let mut fresh = base();
        fresh.relations.insert(
            ("app.server".into(), "app".into()),
            relation("names", Some("App")),
        );
        assert_eq!(
            changes(&base(), &fresh),
            vec![Change::RelationAdded {
                from: "app.server".into(),
                to: "app".into(),
                kind: "names".into()
            }]
        );
    }

    #[test]
    fn a_relation_only_in_the_committed_model_is_removed() {
        let mut fresh = base();
        fresh.relations.clear();
        assert_eq!(
            changes(&base(), &fresh),
            vec![Change::RelationRemoved {
                from: "app".into(),
                to: "app.server".into(),
                kind: "calls".into()
            }]
        );
    }

    #[test]
    fn a_relation_s_label_change_names_what_it_gained_and_lost() {
        let mut fresh = base();
        fresh.relations.insert(
            ("app".into(), "app.server".into()),
            relation("calls", Some("Server, start")),
        );
        assert_eq!(
            changes(&base(), &fresh),
            vec![Change::RelationChanged {
                from: "app".into(),
                to: "app.server".into(),
                kind: "calls".into(),
                kind_was: None,
                label: true,
                gained: vec!["start".into()],
                lost: vec!["serve".into()],
                technology: false
            }]
        );
    }

    #[test]
    fn a_relation_s_kind_change_names_both_kinds() {
        let mut fresh = base();
        fresh.relations.insert(
            ("app".into(), "app.server".into()),
            relation("constructs", Some("Server, serve")),
        );
        assert_eq!(
            changes(&base(), &fresh),
            vec![Change::RelationChanged {
                from: "app".into(),
                to: "app.server".into(),
                kind: "constructs".into(),
                kind_was: Some("calls".into()),
                label: false,
                gained: vec![],
                lost: vec![],
                technology: false
            }]
        );
    }

    #[test]
    fn a_relation_s_technology_change_is_flagged() {
        let mut fresh = base();
        fresh
            .relations
            .get_mut(&("app".to_string(), "app.server".to_string()))
            .unwrap()
            .technology = Some("stdio".into());
        assert_eq!(
            changes(&base(), &fresh),
            vec![Change::RelationChanged {
                from: "app".into(),
                to: "app.server".into(),
                kind: "calls".into(),
                kind_was: None,
                label: false,
                gained: vec![],
                lost: vec![],
                technology: true
            }]
        );
    }

    #[test]
    fn element_changes_come_first_in_id_order_then_relations() {
        // The removed id sorts before the added one, which the order the
        // two are found in would not give.
        let mut fresh = base();
        fresh.elements.remove("app.server");
        fresh
            .elements
            .insert("app.z".into(), element("component", "z"));
        fresh.relations.clear();
        assert_eq!(
            changes(&base(), &fresh),
            vec![
                Change::ElementRemoved {
                    id: "app.server".into(),
                    kind: "component".into()
                },
                Change::ElementAdded {
                    id: "app.z".into(),
                    kind: "component".into()
                },
                Change::RelationRemoved {
                    from: "app".into(),
                    to: "app.server".into(),
                    kind: "calls".into()
                },
            ]
        );
    }

    #[test]
    fn a_committed_text_asbuilt_did_not_write_has_no_summary() {
        assert_eq!(summarize("not a model\n", "not a model either\n"), None);
    }

    #[test]
    fn a_label_that_changes_without_gaining_or_losing_a_name_is_a_change() {
        let mut committed = base();
        committed.relations.insert(
            ("app".into(), "app.server".into()),
            relation("uses", Some("reads, writes, writes")),
        );
        let mut fresh = base();
        fresh.relations.insert(
            ("app".into(), "app.server".into()),
            relation("uses", Some("reads, writes")),
        );
        assert_eq!(
            changes(&committed, &fresh),
            vec![Change::RelationChanged {
                from: "app".into(),
                to: "app.server".into(),
                kind: "uses".into(),
                kind_was: None,
                label: true,
                gained: vec![],
                lost: vec![],
                technology: false
            }]
        );
    }

    #[test]
    fn every_element_field_is_named_as_the_file_writes_it() {
        assert_eq!(
            [
                ElementField::Kind,
                ElementField::Title,
                ElementField::Description,
                ElementField::Technology,
                ElementField::Path,
                ElementField::Tags,
            ]
            .map(ElementField::name),
            ["kind", "title", "description", "technology", "path", "tags"]
        );
    }
}
