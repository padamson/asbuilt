//! What `asbuilt conform` prints: a [`Report`] as text for a person (the
//! violations and exceptions on stdout, the verdict on stderr) or as one
//! JSON object for a program. Element kinds take the surveyed language's
//! noun, as `check` gives them, and ids are spelled as the `.c4` file
//! writes them, which is also a spelling `asbuilt.toml` resolves.

use asbuilt_core::conform::{
    ArchitectureReport, Breach, Evidence, Exception, MappingProblem, Report, Rule, Violation,
};
use asbuilt_core::model::sanitize_id;

use crate::element_json;

/// The line the paste-ready `[[conform.allow]]` entries follow. An entry
/// matches by prefix, so it covers the edges under its two ids as well.
pub const PASTE_HEADER: &str =
    "# To accept, paste and give each a reason (an entry also covers the edges under its two ids):";

/// The text form: what goes to stdout and what goes to stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub out: String,
    pub err: String,
}

/// The report as text. With problems: a block per violation, a line per
/// mapping problem and stale exception, the edges each exception excused,
/// then a paste-ready `[[conform.allow]]` entry per violation; the verdict
/// on stderr. Without: the excused edges and `<root_name> conforms to
/// <architectures>` on stdout, and nothing on stderr.
pub fn text(report: &Report, root_name: &str, noun: &dyn Fn(&str) -> String) -> Text {
    let mut blocks: Vec<String> = Vec::new();
    blocks.extend(
        report
            .architectures
            .iter()
            .flat_map(|a| a.violations.iter().map(|v| violation(v, &a.name))),
    );
    blocks.extend(report.architectures.iter().flat_map(|a| {
        a.mapping
            .iter()
            .map(|problem| mapping(problem, &a.name, noun))
    }));
    blocks.extend(report.architectures.iter().flat_map(|a| {
        a.exceptions.iter().filter(|e| e.is_stale()).map(|e| {
            format!(
                "the exception from {} to {} in {} excuses nothing; remove it\n",
                e.from, e.to, a.name
            )
        })
    }));
    blocks.extend(report.architectures.iter().flat_map(|architecture| {
        architecture
            .exceptions
            .iter()
            .filter(|e| !e.is_stale())
            .map(|e| excused(e, &architecture.name))
    }));
    let allows: Vec<String> = report
        .architectures
        .iter()
        .flat_map(|a| a.violations.iter().map(|v| allow_entry(v, &a.name)))
        .collect();
    if !allows.is_empty() {
        blocks.push(format!("{PASTE_HEADER}\n{}", allows.join("\n")));
    }

    let err = if report.conforms() {
        let names: Vec<&str> = report
            .architectures
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        blocks.push(format!("{root_name} conforms to {}\n", names.join(", ")));
        String::new()
    } else {
        let verdict: Vec<String> = report
            .architectures
            .iter()
            .filter(|a| !a.conforms())
            .map(|a| match a.problems() {
                1 => format!("1 violation of {}", a.name),
                n => format!("{n} violations of {}", a.name),
            })
            .collect();
        format!("asbuilt: {}\n", verdict.join(", "))
    };
    Text {
        out: blocks.join("\n"),
        err,
    }
}

/// One violation: the edge with each end's group, the rule it breaks,
/// then the evidence, indented.
fn violation(v: &Violation, architecture: &str) -> String {
    let (from, to) = (&v.from_group, &v.to_group);
    let why = match v.rule {
        Rule::Layers(Breach::Upward) => format!("{from} is below {to}"),
        Rule::Layers(Breach::SameLayer) => format!("{from} and {to} share a layer"),
    };
    let rule = format!("breaks {} in {architecture}: {why}", v.rule.keyword());
    let mut block = format!(
        "{} ({}) -> {} ({})\n  {rule}\n",
        sanitize_id(&v.from),
        v.from_group,
        sanitize_id(&v.to),
        v.to_group
    );
    for evidence in &v.evidence {
        match evidence {
            Evidence::Relation { kind, items } => {
                block.push_str(&format!("  {} {}\n", kind.keyword(), items.join(", ")));
            }
        }
    }
    block
}

fn mapping(problem: &MappingProblem, architecture: &str, noun: &dyn Fn(&str) -> String) -> String {
    match problem {
        MappingProblem::Unplaced { id, kind } => format!(
            "{} {} is in no group of {architecture}; place it in a group or under exempt\n",
            noun(kind.keyword()),
            sanitize_id(id)
        ),
        MappingProblem::NamesNothing { group, entry } => format!(
            "{} in {architecture} names {entry}, which is not in the model\n",
            group.as_deref().unwrap_or("exempt")
        ),
    }
}

fn excused(exception: &Exception, architecture: &str) -> String {
    let mut block = format!(
        "excused in {architecture} by the exception from {} to {} ({}):\n",
        exception.from, exception.to, exception.reason
    );
    for v in &exception.excused {
        block.push_str(&format!(
            "  {} -> {}\n",
            sanitize_id(&v.from),
            sanitize_id(&v.to)
        ));
    }
    block
}

/// A `[[conform.allow]]` entry for one violation, with an empty reason so
/// that pasting it unedited fails until someone writes one. Values are
/// JSON strings, which TOML reads as basic strings.
fn allow_entry(v: &Violation, architecture: &str) -> String {
    let quote = |s: &str| serde_json::Value::from(s).to_string();
    format!(
        "[[conform.allow]]\narchitecture = {}\nfrom = {}\nto = {}\nreason = \"\"\n",
        quote(architecture),
        quote(&sanitize_id(&v.from)),
        quote(&sanitize_id(&v.to))
    )
}

/// The report as one JSON object: `conforms`, then per architecture its
/// `name`, `conforms`, `violations`, `mapping` (`unplaced` and
/// `names_nothing`), and `exceptions` (each with `stale` and what it
/// `excused`).
pub fn json(report: &Report, noun: &dyn Fn(&str) -> String) -> serde_json::Value {
    serde_json::json!({
        "conforms": report.conforms(),
        "architectures": report
            .architectures
            .iter()
            .map(|a| architecture_json(a, noun))
            .collect::<Vec<_>>(),
    })
}

fn architecture_json(a: &ArchitectureReport, noun: &dyn Fn(&str) -> String) -> serde_json::Value {
    use serde_json::json;
    let mut unplaced = Vec::new();
    let mut names_nothing = Vec::new();
    for problem in &a.mapping {
        match problem {
            MappingProblem::Unplaced { id, kind } => {
                unplaced.push(element_json(&sanitize_id(id), kind.keyword(), noun))
            }
            MappingProblem::NamesNothing { group, entry } => {
                names_nothing.push(json!({"group": group, "entry": entry}))
            }
        }
    }
    json!({
        "name": a.name,
        "conforms": a.conforms(),
        "violations": a.violations.iter().map(violation_json).collect::<Vec<_>>(),
        "mapping": {"unplaced": unplaced, "names_nothing": names_nothing},
        "exceptions": a.exceptions.iter().map(|e| json!({
            "from": e.from,
            "to": e.to,
            "reason": e.reason,
            "stale": e.is_stale(),
            "excused": e.excused.iter().map(violation_json).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

/// One violation: `rule` (`layers`), `breach` (`upward` or `same_layer`),
/// both ends and their groups, and `evidence`, a list whose entries carry
/// a `source` (`relation`, with its `kind` and `items`).
fn violation_json(v: &Violation) -> serde_json::Value {
    use serde_json::json;
    let breach = match v.rule {
        Rule::Layers(breach) => breach.keyword(),
    };
    let evidence: Vec<_> = v
        .evidence
        .iter()
        .map(|evidence| match evidence {
            Evidence::Relation { kind, items } => json!({
                "source": "relation",
                "kind": kind.keyword(),
                "items": items,
            }),
        })
        .collect();
    json!({
        "rule": v.rule.keyword(),
        "breach": breach,
        "from": sanitize_id(&v.from),
        "to": sanitize_id(&v.to),
        "from_group": v.from_group,
        "to_group": v.to_group,
        "evidence": evidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use asbuilt_core::{ElementKind, RelationKind};

    fn id(s: &str) -> Vec<String> {
        s.split('.').map(str::to_string).collect()
    }

    fn upward() -> Violation {
        Violation {
            rule: Rule::Layers(Breach::Upward),
            from: id("app.low"),
            to: id("app.top"),
            from_group: "low".into(),
            to_group: "top".into(),
            evidence: vec![Evidence::Relation {
                kind: RelationKind::Calls,
                items: vec!["Item".into(), "run".into()],
            }],
        }
    }

    fn architecture(name: &str) -> ArchitectureReport {
        ArchitectureReport {
            name: name.into(),
            violations: vec![],
            mapping: vec![],
            exceptions: vec![],
        }
    }

    fn report(architectures: Vec<ArchitectureReport>) -> Report {
        Report { architectures }
    }

    fn rust_noun(kind: &str) -> String {
        match kind {
            "component" => "module".into(),
            other => other.into(),
        }
    }

    // The violation block, the verdict, and the clean line are the
    // format cli.md documents, so those tests pin them whole; the other
    // lines are pinned on the ids and names they carry.
    fn render(report: &Report) -> Text {
        text(report, "repo", &rust_noun)
    }

    fn with_violation() -> Report {
        let mut a = architecture("core");
        a.violations.push(upward());
        report(vec![a])
    }

    #[test]
    fn a_violation_block_names_the_edge_with_each_ends_group() {
        let out = render(&with_violation()).out;
        assert!(out.starts_with("app.low (low) -> app.top (top)\n"), "{out}");
    }

    #[test]
    fn an_upward_violation_says_which_group_is_below_which() {
        let out = render(&with_violation()).out;
        assert!(out.contains("in core: low is below top\n"), "{out}");
    }

    #[test]
    fn a_same_layer_violation_says_the_groups_share_a_layer() {
        let mut r = with_violation();
        r.architectures[0].violations[0].rule = Rule::Layers(Breach::SameLayer);
        let out = render(&r).out;
        assert!(
            out.contains("in core: low and top share a layer\n"),
            "{out}"
        );
    }

    #[test]
    fn a_violation_lists_its_relation_kind_and_items_indented() {
        let out = render(&with_violation()).out;
        assert!(out.contains("\n  calls Item, run\n"), "{out}");
    }

    #[test]
    fn the_verdict_counts_each_failing_architectures_problems_on_stderr() {
        let mut core = architecture("core");
        core.violations = vec![upward(), upward()];
        let mut crates = architecture("crates");
        crates.mapping.push(MappingProblem::NamesNothing {
            group: None,
            entry: "gone".into(),
        });
        let clean = architecture("clean");
        assert_eq!(
            render(&report(vec![core, crates, clean])).err,
            "asbuilt: 2 violations of core, 1 violation of crates\n"
        );
    }

    #[test]
    fn a_paste_ready_allow_with_an_empty_reason_follows_the_violations() {
        let out = render(&with_violation()).out;
        let paste = out
            .split_once(&format!("{PASTE_HEADER}\n"))
            .map(|(_, rest)| rest)
            .unwrap_or_else(|| panic!("no paste block in:\n{out}"));
        let parsed: asbuilt_core::Config = format!("[conform]\n{paste}").parse().unwrap();
        assert_eq!(
            parsed.conform.unwrap().allow,
            vec![asbuilt_core::Allow {
                architecture: "core".into(),
                from: "app.low".into(),
                to: "app.top".into(),
                reason: String::new(),
            }]
        );
    }

    #[test]
    fn a_clean_report_says_the_root_conforms_to_each_architecture_and_writes_no_stderr() {
        let text = render(&report(vec![architecture("crates"), architecture("core")]));
        assert_eq!(
            (text.out.as_str(), text.err.as_str()),
            ("repo conforms to crates, core\n", "")
        );
    }

    #[test]
    fn an_unplaced_element_is_named_by_the_languages_noun() {
        let mut a = architecture("core");
        a.mapping.push(MappingProblem::Unplaced {
            id: id("app.new"),
            kind: ElementKind::Component,
        });
        let out = render(&report(vec![a])).out;
        assert!(
            out.starts_with("module app.new ") && out.contains(" core"),
            "{out}"
        );
    }

    #[test]
    fn an_entry_that_names_nothing_is_named_with_its_group() {
        let mut a = architecture("core");
        a.mapping.push(MappingProblem::NamesNothing {
            group: Some("data".into()),
            entry: "app.gone".into(),
        });
        let out = render(&report(vec![a])).out;
        assert!(
            out.starts_with("data in core ") && out.contains("app.gone"),
            "{out}"
        );
    }

    #[test]
    fn a_stale_exception_is_named_by_its_ends() {
        let mut a = architecture("core");
        a.exceptions.push(Exception {
            from: "app.low".into(),
            to: "app.top".into(),
            reason: "why".into(),
            excused: vec![],
        });
        let out = render(&report(vec![a])).out;
        assert!(
            out.contains("app.low") && out.contains("app.top") && out.contains(" core "),
            "{out}"
        );
    }

    #[test]
    fn a_clean_run_still_lists_the_edges_an_exception_excused() {
        let mut a = architecture("core");
        a.exceptions.push(Exception {
            from: "app.low".into(),
            to: "app".into(),
            reason: "the v1 path".into(),
            excused: vec![upward()],
        });
        let out = render(&report(vec![a])).out;
        assert!(
            out.contains("(the v1 path):\n  app.low -> app.top\n"),
            "{out}"
        );
    }

    #[test]
    fn ids_are_spelled_as_the_c4_file_writes_them() {
        let mut v = upward();
        v.to = id("app.view");
        assert_eq!(violation_json(&v)["to"], "app.view_");
    }

    #[test]
    fn a_pasted_entry_for_an_id_with_a_dot_in_a_segment_resolves() {
        // `dotted` would print `app.my.app`, which splits into three
        // segments and names nothing.
        let mut v = upward();
        v.from = vec!["app".into(), "my.app".into()];
        let entry = allow_entry(&v, "core");
        let parsed: asbuilt_core::Config = format!("[conform]\n{entry}").parse().unwrap();
        assert_eq!(parsed.conform.unwrap().allow[0].from, "app.my_app");
    }

    #[test]
    fn violations_of_every_architecture_come_before_any_mapping_problem() {
        let mut crates = architecture("crates");
        crates.mapping.push(MappingProblem::NamesNothing {
            group: None,
            entry: "gone".into(),
        });
        let mut core = architecture("core");
        core.violations.push(upward());
        let out = render(&report(vec![crates, core])).out;
        assert!(out.starts_with("app.low (low) -> app.top (top)\n"), "{out}");
    }

    #[test]
    fn a_violation_as_json_carries_its_rule_ends_groups_and_relation_evidence() {
        assert_eq!(
            violation_json(&upward()),
            serde_json::json!({
                "rule": "layers",
                "breach": "upward",
                "from": "app.low",
                "to": "app.top",
                "from_group": "low",
                "to_group": "top",
                "evidence": [{"source": "relation", "kind": "calls", "items": ["Item", "run"]}],
            })
        );
    }

    #[test]
    fn a_same_layer_violation_as_json_says_so() {
        let mut v = upward();
        v.rule = Rule::Layers(Breach::SameLayer);
        assert_eq!(violation_json(&v)["breach"], "same_layer");
    }

    #[test]
    fn the_json_mapping_splits_unplaced_elements_from_entries_naming_nothing() {
        let mut a = architecture("core");
        a.mapping = vec![
            MappingProblem::Unplaced {
                id: id("app.new"),
                kind: ElementKind::Component,
            },
            MappingProblem::NamesNothing {
                group: None,
                entry: "app.gone".into(),
            },
        ];
        assert_eq!(
            architecture_json(&a, &rust_noun)["mapping"],
            serde_json::json!({
                "unplaced": [{"id": "app.new", "kind": "component", "noun": "module"}],
                "names_nothing": [{"group": null, "entry": "app.gone"}],
            })
        );
    }

    #[test]
    fn a_stale_exception_in_json_has_no_excused_edges_and_says_stale() {
        let mut a = architecture("core");
        a.exceptions.push(Exception {
            from: "a".into(),
            to: "b".into(),
            reason: "r".into(),
            excused: vec![],
        });
        let json = architecture_json(&a, &rust_noun);
        assert_eq!(
            (
                &json["exceptions"][0]["stale"],
                &json["exceptions"][0]["excused"],
                &json["conforms"]
            ),
            (
                &serde_json::json!(true),
                &serde_json::json!([]),
                &serde_json::json!(false)
            )
        );
    }
}
