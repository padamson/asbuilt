//! How `check` and `diff` name what changed in a model: the count, one
//! line per change (the core's [`line`], which the docs tree's tooltips
//! share), and one JSON object per change.

use asbuilt_core::Change;
use asbuilt_core::check::line;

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
