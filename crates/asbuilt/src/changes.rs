//! How `check` and `diff` name what changed in a model: the count, one
//! line per change, and one JSON object per change.

use asbuilt_core::Change;

/// `1 change`, or `<n> changes`.
pub(crate) fn count(n: usize) -> String {
    match n {
        1 => "1 change".to_string(),
        n => format!("{n} changes"),
    }
}

/// Each change as a line, indented under the heading it follows.
pub(crate) fn lines<'a>(
    changes: &'a [Change],
    noun: &'a dyn Fn(&str) -> String,
) -> impl Iterator<Item = String> + 'a {
    changes
        .iter()
        .map(move |change| format!("  {}", line(change, noun)))
}

/// One change as a line: elements by the language's noun and id,
/// relations in the model file's arrow form, with a backslash and any
/// character [`one_line`] escapes written as its escape.
pub(crate) fn line(change: &Change, noun: &dyn Fn(&str) -> String) -> String {
    escape(&describe(change, noun), |c| {
        c == '\\' || breaks_or_reorders(c)
    })
}

/// `text` with each character that would break its line or reorder it
/// written as its escape (`\n` for a newline).
pub(crate) fn one_line(text: &str) -> String {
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

/// One change as JSON. `"change"` is `added`, `removed` or `changed`;
/// `"element"` is its id, kind and the language's noun, `"relation"` its
/// from, to and kind (the fresh one, or the committed one when removed).
/// A changed element or relation lists the `"fields"` that changed and
/// `"kind_was"`, the committed kind when the kind changed; a changed
/// relation's `"names"` are those its label `"gained"` and `"lost"`.
pub(crate) fn json(change: &Change, noun: &dyn Fn(&str) -> String) -> serde_json::Value {
    use serde_json::json;
    let element = |id: &str, kind: &str| crate::element_json(id, kind, noun);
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

/// The fields `check --format json` and `diff --format json` share:
/// whether the model read back, what changed (`null` when it did not),
/// and the diff (`null` when the texts match).
pub(crate) fn report_fields(
    changes: Option<&[Change]>,
    diff: Option<&str>,
    noun: &dyn Fn(&str) -> String,
) -> serde_json::Map<String, serde_json::Value> {
    let listed = changes.map(|changes| changes.iter().map(|c| json(c, noun)).collect::<Vec<_>>());
    let mut fields = serde_json::Map::new();
    fields.insert("readable".into(), changes.is_some().into());
    fields.insert("changes".into(), listed.into());
    fields.insert("diff".into(), diff.into());
    fields
}

/// Rust's nouns, as `check` and `diff` get them for a Cargo root.
#[cfg(test)]
pub(crate) fn rust_noun(kind: &str) -> String {
    use asbuilt_core::Frontend;
    asbuilt_rust::RustFrontend
        .noun(kind)
        .unwrap_or(kind)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use asbuilt_core::ElementField;

    fn line(change: Change) -> String {
        super::line(&change, &rust_noun)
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
    fn one_change_is_counted_in_the_singular() {
        assert_eq!(count(1), "1 change");
    }

    #[test]
    fn more_changes_are_counted_in_the_plural() {
        assert_eq!(count(3), "3 changes");
    }

    use serde_json::json;

    fn as_json(change: Change) -> serde_json::Value {
        super::json(&change, &rust_noun)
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
}
