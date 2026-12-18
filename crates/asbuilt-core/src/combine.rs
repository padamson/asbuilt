//! Two models drawn as one: every element and relation either has,
//! rebuilt as a model the emitter writes, each marked by how it changed
//! from the earlier to the later, so a view laid out once shows both
//! revisions and what changed between them.

use std::collections::{BTreeMap, BTreeSet};

use crate::check::{Change, changes, items, line};
use crate::model::{
    Element, ElementKind, Model, Relation, RelationKind, SURVEY_KINDS, sanitize_id,
};
use crate::read::{Written, WrittenElement, WrittenRelation};

/// How an element or a relation changed from the earlier model to the
/// later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    Added,
    Removed,
    Changed,
    Unchanged,
}

/// An element's or a relation's mark, and the line the text format
/// writes for its change (`None` when it is unchanged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marked {
    pub mark: Mark,
    pub line: Option<String>,
}

/// The marks of a combined model: each element by its LikeC4 id, each
/// relation by its source's and target's.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Marks {
    pub elements: BTreeMap<String, Marked>,
    pub relations: BTreeMap<(String, String), Marked>,
}

/// The later model plus whatever only the earlier one has, and the mark
/// of each element and relation in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combined {
    pub model: Model,
    pub marks: Marks,
}

/// `before` and `after` as one model, or `None` when a relation's kind
/// is not one asbuilt writes or two ids are one as this release writes
/// them. `noun` names an element kind in the lines, as it does in the
/// text format.
///
/// ```
/// use asbuilt_core::combine::{Mark, combine};
/// use asbuilt_core::{Written, WrittenElement};
///
/// let module = WrittenElement {
///     kind: "component".into(),
///     title: "store".into(),
///     ..Default::default()
/// };
/// let mut after = Written::default();
/// after.elements.insert("app.store".into(), module);
/// let noun = |kind: &str| if kind == "component" { "module".into() } else { kind.to_string() };
///
/// let combined = combine(&Written::default(), &after, &noun).unwrap();
///
/// let store = &combined.marks.elements["app.store"];
/// assert_eq!(store.mark, Mark::Added);
/// assert_eq!(store.line.as_deref(), Some("+ module app.store"));
/// ```
pub fn combine(
    before: &Written,
    after: &Written,
    noun: &dyn Fn(&str) -> String,
) -> Option<Combined> {
    let (before, after) = (&canonical(before)?, &canonical(after)?);
    let mut marks = Marks::default();
    for change in changes(before, after) {
        let mark = match &change {
            Change::ElementAdded { .. } | Change::RelationAdded { .. } => Mark::Added,
            Change::ElementRemoved { .. } | Change::RelationRemoved { .. } => Mark::Removed,
            Change::ElementChanged { .. } | Change::RelationChanged { .. } => Mark::Changed,
        };
        let marked = Marked {
            mark,
            line: Some(line(&change, noun)),
        };
        match change {
            Change::ElementAdded { id, .. }
            | Change::ElementRemoved { id, .. }
            | Change::ElementChanged { id, .. } => {
                marks.elements.insert(id, marked);
            }
            Change::RelationAdded { from, to, .. }
            | Change::RelationRemoved { from, to, .. }
            | Change::RelationChanged { from, to, .. } => {
                marks.relations.insert((from, to), marked);
            }
        }
    }
    let unchanged = || Marked {
        mark: Mark::Unchanged,
        line: None,
    };
    let mut model = Model::default();
    for (id, written) in union(&before.elements, &after.elements) {
        model.elements.push(rebuild_element(id, written));
        marks.elements.entry(id.clone()).or_insert_with(unchanged);
    }
    let before_only = before
        .relations
        .iter()
        .filter(|(ends, _)| !after.relations.contains_key(*ends));
    let relations =
        (after.relations.iter().map(|r| (r, after))).chain(before_only.map(|r| (r, before)));
    for ((ends, written), side) in relations {
        let titled = [&ends.0, &ends.1]
            .into_iter()
            .any(|id| side.elements.get(id).is_some_and(|e| is_external(&e.kind)));
        model
            .relations
            .push(rebuild_relation(ends, written, titled)?);
        marks
            .relations
            .entry(ends.clone())
            .or_insert_with(unchanged);
    }
    model.normalize();
    Some(Combined { model, marks })
}

/// Every entry of `after`, then every entry of `before` that `after`
/// lacks.
fn union<'a, K: Ord, V>(
    before: &'a BTreeMap<K, V>,
    after: &'a BTreeMap<K, V>,
) -> impl Iterator<Item = (&'a K, &'a V)> {
    after
        .iter()
        .chain(before.iter().filter(|(key, _)| !after.contains_key(key)))
}

/// `written` keyed by the ids this release writes, which an earlier
/// release may have spelled otherwise (a word LikeC4 has since reserved
/// gains a `_`); `None` when two of its ids become one.
fn canonical(written: &Written) -> Option<Written> {
    let key = |dotted: &str| sanitize_id(&id(dotted));
    let mut out = Written::default();
    for (id, element) in &written.elements {
        if out.elements.insert(key(id), element.clone()).is_some() {
            return None;
        }
    }
    for ((from, to), relation) in &written.relations {
        if out
            .relations
            .insert((key(from), key(to)), relation.clone())
            .is_some()
        {
            return None;
        }
    }
    Some(out)
}

fn is_external(kind: &str) -> bool {
    !SURVEY_KINDS.iter().any(|survey| survey.keyword() == kind)
}

fn id(dotted: &str) -> Vec<String> {
    dotted.split('.').map(str::to_string).collect()
}

fn rebuild_element(dotted: &str, written: &WrittenElement) -> Element {
    let kind = SURVEY_KINDS
        .into_iter()
        .find(|kind| kind.keyword() == written.kind)
        .unwrap_or_else(|| ElementKind::External(written.kind.clone()));
    Element {
        id: id(dotted),
        kind,
        title: written.title.clone(),
        description: written.description.clone(),
        technology: written.technology.clone(),
        path: written.path.clone(),
        tags: written.tags.clone(),
    }
}

/// The relation, its label split back into items, or kept whole when it
/// is the title of a relation to or from an external or when its items,
/// sorted and written again, would not spell it; `None` for a kind
/// asbuilt does not write.
fn rebuild_relation(
    (from, to): &(String, String),
    written: &WrittenRelation,
    titled: bool,
) -> Option<Relation> {
    let kind = RelationKind::ALL
        .into_iter()
        .find(|kind| kind.keyword() == written.kind)?;
    Some(Relation {
        source: id(from),
        target: id(to),
        kind,
        items: match &written.label {
            Some(label) if titled || !splits_back(label) => vec![label.clone()],
            label => items(label.as_deref()),
        },
        technology: written.technology.clone(),
    })
}

/// Whether `label`'s items are in the order, and as unique, as emit
/// writes them.
fn splits_back(label: &str) -> bool {
    items(Some(label)).windows(2).all(|pair| pair[0] < pair[1])
}

/// The most change lines an edge's tooltip lists before it counts the
/// rest.
const EDGE_LINES: usize = 10;

impl Marks {
    /// The mark of an edge from `from` to `to` that draws `drawn`, or,
    /// with `drawn` unknown, every relation between the two and what
    /// they contain.
    pub fn edge(
        &self,
        from: &str,
        to: &str,
        drawn: Option<&BTreeSet<(String, String)>>,
    ) -> Option<Marked> {
        let within = |id: &str, end: &str| {
            id.strip_prefix(end)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        };
        let behind: Vec<&Marked> = match drawn {
            Some(drawn) => drawn
                .iter()
                .filter_map(|ends| self.relations.get(ends))
                .collect(),
            None => self
                .relations
                .iter()
                .filter(|((source, target), _)| within(source, from) && within(target, to))
                .map(|(_, marked)| marked)
                .collect(),
        };
        let first = behind.first()?.mark;
        let mark = if behind.iter().all(|marked| marked.mark == first) {
            first
        } else {
            Mark::Changed
        };
        let lines: Vec<&str> = behind
            .iter()
            .filter_map(|marked| marked.line.as_deref())
            .collect();
        let mut shown: Vec<String> = lines
            .iter()
            .take(EDGE_LINES)
            .map(|l| l.to_string())
            .collect();
        if lines.len() > EDGE_LINES {
            shown.push(format!("and {} more", lines.len() - EDGE_LINES));
        }
        Some(Marked {
            mark,
            line: (!shown.is_empty()).then(|| shown.join("\n")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::ElementField;
    use crate::check::fixtures::{element, noun, relation, written};
    use crate::model::dotted;

    /// A crate whose module `gone` is removed, `new` added, and `kept`
    /// retitled, with `base` unchanged; a relation from `gone` removed,
    /// one from `new` added, `kept`'s to `base` gaining an item, and
    /// `base`'s to `kept` left alone.
    fn before() -> Written {
        written(
            &[
                ("app", element("container", "app")),
                ("app.base", element("component", "base")),
                ("app.gone", element("component", "gone")),
                ("app.kept", element("component", "kept")),
            ],
            &[
                ("app.gone", "app.kept", relation("calls", Some("Kept"))),
                ("app.kept", "app.base", relation("names", Some("Base"))),
                ("app.base", "app.kept", relation("uses", Some("Kept"))),
            ],
        )
    }

    fn after() -> Written {
        written(
            &[
                ("app", element("container", "app")),
                ("app.base", element("component", "base")),
                ("app.kept", element("component", "kept, renamed")),
                ("app.new", element("component", "new")),
            ],
            &[
                ("app.new", "app.kept", relation("calls", Some("Kept"))),
                (
                    "app.kept",
                    "app.base",
                    relation("names", Some("Base, Other")),
                ),
                ("app.base", "app.kept", relation("uses", Some("Kept"))),
            ],
        )
    }

    fn line_of(change: Change) -> String {
        line(&change, &noun)
    }

    fn combined() -> Combined {
        combine(&before(), &after(), &noun).expect("combined")
    }

    #[test]
    fn each_element_and_relation_is_drawn_once_with_its_change() {
        let combined = combined();
        let elements: Vec<(String, Option<Mark>)> = combined
            .model
            .elements
            .iter()
            .map(|e| {
                let id = dotted(&e.id);
                let mark = combined.marks.elements.get(&id).map(|m| m.mark);
                (id, mark)
            })
            .collect();
        let relations: Vec<(String, String, Option<Mark>)> = combined
            .model
            .relations
            .iter()
            .map(|r| {
                let ends = (dotted(&r.source), dotted(&r.target));
                let mark = combined.marks.relations.get(&ends).map(|m| m.mark);
                (ends.0, ends.1, mark)
            })
            .collect();

        assert_eq!(
            (elements, relations),
            (
                vec![
                    ("app".into(), Some(Mark::Unchanged)),
                    ("app.base".into(), Some(Mark::Unchanged)),
                    ("app.gone".into(), Some(Mark::Removed)),
                    ("app.kept".into(), Some(Mark::Changed)),
                    ("app.new".into(), Some(Mark::Added)),
                ],
                vec![
                    ("app.base".into(), "app.kept".into(), Some(Mark::Unchanged)),
                    ("app.gone".into(), "app.kept".into(), Some(Mark::Removed)),
                    ("app.kept".into(), "app.base".into(), Some(Mark::Changed)),
                    ("app.new".into(), "app.kept".into(), Some(Mark::Added)),
                ],
            )
        );
    }

    /// `after` with an external, a bin, tests, and examples, each with
    /// the fields emit writes, and a relation with a technology.
    fn after_with_every_kind() -> Written {
        let mut after = after();
        let mut driver = element("process", "Driver process");
        driver.description = Some("Runs 'the' driver.".into());
        driver.technology = Some("Node.js".into());
        driver.tags = vec!["external".into()];
        let mut main = element("bin", "main");
        main.tags = vec!["bin".into()];
        main.path = Some("app/src/main.rs".into());
        let mut tests = element("tests", "tests");
        tests.tags = vec!["tests".into()];
        let mut examples = element("examples", "examples");
        examples.tags = vec!["examples".into()];
        let mut app = element("container", "app");
        app.technology = Some("library crate".into());
        app.path = Some("app".into());
        for (id, e) in [
            ("node_driver", driver),
            ("app.main", main),
            ("app.tests", tests),
            ("app.examples", examples),
            ("app", app),
        ] {
            after.elements.insert(id.into(), e);
        }
        // An external relation's label is its title, whole: `, ` in it
        // does not part items.
        let mut spawns = relation("uses", Some("spawns, reads stdout"));
        spawns.technology = Some("stdio".into());
        after
            .relations
            .insert(("app.kept".into(), "node_driver".into()), spawns);
        after
    }

    #[test]
    fn the_combined_model_writes_back_as_the_later_model_and_what_only_the_earlier_has() {
        use crate::emit::{EmitOptions, emit};
        use crate::read::read;
        let after = after_with_every_kind();
        let mut expected = before();
        expected.elements.extend(after.elements.clone());
        expected.relations.extend(after.relations.clone());

        let model = combine(&before(), &after, &noun).expect("combined").model;
        let written = read(&emit(&model, &EmitOptions::for_output_path("model.c4")));

        assert_eq!(written, Some(expected));
    }

    #[test]
    fn a_surveyed_relation_s_label_is_split_back_into_its_items() {
        let model = combined().model;
        let kept_to_base = model
            .relations
            .iter()
            .find(|r| dotted(&r.source) == "app.kept" && dotted(&r.target) == "app.base")
            .map(|r| r.items.clone());

        assert_eq!(kept_to_base, Some(vec!["Base".into(), "Other".into()]));
    }

    #[test]
    fn an_id_an_earlier_release_wrote_is_read_as_this_release_writes_it() {
        // `sizing` became a LikeC4 keyword, so this release writes the
        // module `sizing_`: the two are one module, not a removal and an
        // addition.
        let before = written(
            &[
                ("app", element("container", "app")),
                ("app.base", element("component", "base")),
                ("app.sizing", element("component", "sizing")),
            ],
            &[("app.sizing", "app.base", relation("calls", Some("Base")))],
        );
        let after = written(
            &[
                ("app", element("container", "app")),
                ("app.base", element("component", "base")),
                ("app.sizing_", element("component", "sizing")),
            ],
            &[("app.sizing_", "app.base", relation("calls", Some("Base")))],
        );

        let marks = combine(&before, &after, &noun).expect("combined").marks;

        let marked: Vec<(String, Mark)> = marks
            .elements
            .iter()
            .map(|(id, m)| (id.clone(), m.mark))
            .chain(
                marks
                    .relations
                    .iter()
                    .map(|((from, to), m)| (format!("{from} -> {to}"), m.mark)),
            )
            .collect();
        assert_eq!(
            marked,
            [
                ("app".to_string(), Mark::Unchanged),
                ("app.base".to_string(), Mark::Unchanged),
                ("app.sizing_".to_string(), Mark::Unchanged),
                ("app.sizing_ -> app.base".to_string(), Mark::Unchanged),
            ]
        );
    }

    #[test]
    fn two_ids_this_release_writes_alike_have_no_combined_model() {
        let before = written(
            &[
                ("app", element("container", "app")),
                ("app.sizing", element("component", "sizing")),
                ("app.sizing_", element("component", "sizing_")),
            ],
            &[],
        );

        assert_eq!(combine(&before, &after(), &noun), None);
    }

    fn items_of(combined: &Combined, from: &str, to: &str) -> Option<Vec<String>> {
        combined
            .model
            .relations
            .iter()
            .find(|r| dotted(&r.source) == from && dotted(&r.target) == to)
            .map(|r| r.items.clone())
    }

    #[test]
    fn a_label_splitting_would_not_write_back_is_kept_whole() {
        for label in ["zed, Alpha", "Base, Base"] {
            let mut after = after();
            after.relations.insert(
                ("app.new".into(), "app.base".into()),
                relation("names", Some(label)),
            );

            let combined = combine(&before(), &after, &noun).expect("combined");

            assert_eq!(
                items_of(&combined, "app.new", "app.base"),
                Some(vec![label.to_string()]),
                "{label}"
            );
        }
    }

    #[test]
    fn a_relation_is_titled_by_the_model_it_comes_from() {
        // `ext` was an external when `gone` spawned it and is a crate now:
        // the removed relation's label is still the external's title, one
        // item though its pieces are in the order a split would keep.
        let mut before = before();
        before
            .elements
            .insert("ext".into(), element("process", "ext"));
        before.relations.insert(
            ("app.gone".into(), "ext".into()),
            relation("uses", Some("reads, spawns")),
        );
        let mut after = after();
        after
            .elements
            .insert("ext".into(), element("container", "ext"));

        let combined = combine(&before, &after, &noun).expect("combined");

        assert_eq!(
            items_of(&combined, "app.gone", "ext"),
            Some(vec!["reads, spawns".to_string()])
        );
    }

    // The two tests below build each expected line with `check::line`,
    // which owns the wording: what they hold is which change each element
    // and relation is given.
    #[test]
    fn each_element_s_line_is_the_text_format_s_for_its_change() {
        let lines: BTreeMap<String, Option<String>> = combined()
            .marks
            .elements
            .into_iter()
            .map(|(id, marked)| (id, marked.line))
            .collect();

        assert_eq!(
            lines,
            BTreeMap::from([
                ("app".into(), None),
                ("app.base".into(), None),
                (
                    "app.gone".into(),
                    Some(line_of(Change::ElementRemoved {
                        id: "app.gone".into(),
                        kind: "component".into(),
                    }))
                ),
                (
                    "app.kept".into(),
                    Some(line_of(Change::ElementChanged {
                        id: "app.kept".into(),
                        kind: "component".into(),
                        kind_was: None,
                        fields: vec![ElementField::Title],
                    }))
                ),
                (
                    "app.new".into(),
                    Some(line_of(Change::ElementAdded {
                        id: "app.new".into(),
                        kind: "component".into(),
                    }))
                ),
            ])
        );
    }

    #[test]
    fn each_relation_s_line_is_the_text_format_s_for_its_change() {
        let lines: BTreeMap<(String, String), Option<String>> = combined()
            .marks
            .relations
            .into_iter()
            .map(|(ends, marked)| (ends, marked.line))
            .collect();

        assert_eq!(
            lines,
            BTreeMap::from([
                (ends("app.base", "app.kept"), None),
                (
                    ends("app.gone", "app.kept"),
                    Some(line_of(Change::RelationRemoved {
                        from: "app.gone".into(),
                        to: "app.kept".into(),
                        kind: "calls".into(),
                    }))
                ),
                (
                    ends("app.kept", "app.base"),
                    Some(line_of(Change::RelationChanged {
                        from: "app.kept".into(),
                        to: "app.base".into(),
                        kind: "names".into(),
                        kind_was: None,
                        label: true,
                        gained: vec!["Other".into()],
                        lost: vec![],
                        technology: false,
                    }))
                ),
                (
                    ends("app.new", "app.kept"),
                    Some(line_of(Change::RelationAdded {
                        from: "app.new".into(),
                        to: "app.kept".into(),
                        kind: "calls".into(),
                    }))
                ),
            ])
        );
    }

    #[test]
    fn a_relation_of_a_kind_asbuilt_does_not_write_has_no_combined_model() {
        let mut after = after();
        after.relations.insert(
            ("app.new".into(), "app.base".into()),
            relation("draws", Some("x")),
        );

        assert_eq!(combine(&before(), &after, &noun), None);
    }

    fn ends(from: &str, to: &str) -> (String, String) {
        (from.to_string(), to.to_string())
    }

    fn marked(mark: Mark, line: Option<&str>) -> Marked {
        Marked {
            mark,
            line: line.map(str::to_string),
        }
    }

    /// Marks for relations into `ext` from `app`, from two of its
    /// modules, and from `apple`, a sibling whose id starts like it.
    fn marks(of: [Mark; 4]) -> Marks {
        let line = |mark: Mark, from: &str| match mark {
            Mark::Unchanged => None,
            _ => Some(format!("{mark:?} {from}")),
        };
        let relations = ["app", "app.a", "app.b", "apple"]
            .into_iter()
            .zip(of)
            .map(|(from, mark)| {
                let line = line(mark, from);
                (ends(from, "ext"), marked(mark, line.as_deref()))
            })
            .collect();
        Marks {
            relations,
            ..Default::default()
        }
    }

    fn edge_over(a: Mark, b: Mark) -> Option<Mark> {
        let drawn = BTreeSet::from([ends("app.a", "ext"), ends("app.b", "ext")]);
        marks([Mark::Unchanged, a, b, Mark::Unchanged])
            .edge("app", "ext", Some(&drawn))
            .map(|m| m.mark)
    }

    #[test]
    fn an_edge_whose_relations_share_a_mark_takes_it() {
        for mark in [Mark::Added, Mark::Removed, Mark::Changed, Mark::Unchanged] {
            assert_eq!(edge_over(mark, mark), Some(mark), "{mark:?}");
        }
    }

    #[test]
    fn an_edge_whose_relations_differ_is_changed() {
        use Mark::*;
        for (a, b) in [
            (Added, Removed),
            (Added, Unchanged),
            (Unchanged, Removed),
            (Changed, Unchanged),
        ] {
            assert_eq!(edge_over(a, b), Some(Changed), "{a:?} and {b:?}");
        }
    }

    #[test]
    fn an_edge_draws_only_the_relations_the_render_says_it_draws() {
        let drawn = BTreeSet::from([ends("app.a", "ext")]);

        let edge = marks([Mark::Removed, Mark::Added, Mark::Removed, Mark::Removed]).edge(
            "app",
            "ext",
            Some(&drawn),
        );

        assert_eq!(edge.map(|m| m.mark), Some(Mark::Added));
    }

    #[test]
    fn an_edge_the_render_says_nothing_of_draws_every_relation_within_its_ends() {
        // `apple` starts with `app` but is not inside it: counting it would
        // make the edge changed.
        let edge =
            marks([Mark::Added, Mark::Added, Mark::Added, Mark::Removed]).edge("app", "ext", None);

        assert_eq!(edge.map(|m| m.mark), Some(Mark::Added));
    }

    #[test]
    fn an_edge_drawing_only_unmarked_relations_has_no_mark() {
        let drawn = BTreeSet::from([ends("app.c", "ext")]);

        let edge = marks([Mark::Added; 4]).edge("app", "ext", Some(&drawn));

        assert_eq!(edge, None);
    }

    #[test]
    fn an_edge_with_no_relation_within_its_ends_has_no_mark() {
        let edge = marks([Mark::Added; 4]).edge("ext", "app", None);

        assert_eq!(edge, None);
    }

    fn added_into_ext(count: usize) -> Marks {
        let relations = (0..count)
            .map(|n| {
                let from = format!("app.m{n:02}");
                let line = format!("+ {from} -> ext");
                ((from, "ext".to_string()), marked(Mark::Added, Some(&line)))
            })
            .collect();
        Marks {
            relations,
            ..Default::default()
        }
    }

    #[test]
    fn an_edge_with_ten_changes_names_them_all() {
        let line = added_into_ext(10)
            .edge("app", "ext", None)
            .and_then(|m| m.line);

        let expected: Vec<String> = (0..10).map(|n| format!("+ app.m{n:02} -> ext")).collect();
        assert_eq!(line, Some(expected.join("\n")));
    }

    #[test]
    fn an_edge_s_line_names_ten_changes_and_counts_the_rest() {
        let relations = (0..12)
            .map(|n| {
                let from = format!("app.m{n:02}");
                let line = format!("+ {from} -> ext");
                ((from, "ext".to_string()), marked(Mark::Added, Some(&line)))
            })
            .collect();
        let marks = Marks {
            relations,
            ..Default::default()
        };

        let line = marks.edge("app", "ext", None).and_then(|m| m.line);

        let mut expected: Vec<String> = (0..10).map(|n| format!("+ app.m{n:02} -> ext")).collect();
        expected.push("and 2 more".into());
        assert_eq!(line, Some(expected.join("\n")));
    }

    #[test]
    fn an_edge_s_line_lists_the_changes_of_the_relations_it_draws() {
        let marks = marks([Mark::Added, Mark::Unchanged, Mark::Removed, Mark::Added]);

        assert_eq!(
            marks.edge("app", "ext", None),
            Some(marked(Mark::Changed, Some("Added app\nRemoved app.b")))
        );
    }

    #[test]
    fn an_edge_whose_relations_are_unchanged_has_no_line() {
        let marks = marks([Mark::Unchanged; 4]);

        assert_eq!(
            marks.edge("app", "ext", None),
            Some(marked(Mark::Unchanged, None))
        );
    }
}
