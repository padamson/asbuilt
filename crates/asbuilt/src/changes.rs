//! How `check` and `diff` name what changed in a model: the count, and
//! one line per change.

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
        .map(move |change| format!("  {}", describe(change, noun)))
}

/// One change as a line: elements by the language's noun and id,
/// relations in the model file's arrow form.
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
        describe(&change, &rust_noun)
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

    #[test]
    fn one_change_is_counted_in_the_singular() {
        assert_eq!(count(1), "1 change");
    }

    #[test]
    fn more_changes_are_counted_in_the_plural() {
        assert_eq!(count(3), "3 changes");
    }
}
