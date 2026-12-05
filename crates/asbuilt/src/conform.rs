//! What `asbuilt conform` prints: a [`Report`] as text for a person (the
//! violations and exceptions on stdout, the verdict on stderr) or as one
//! JSON object for a program. Element kinds take the surveyed language's
//! noun, as `check` gives them, and ids are spelled as the `.c4` file
//! writes them, which is also a spelling `asbuilt.toml` resolves.

use asbuilt_core::conform::{
    ArchitectureReport, Breach, Cycle, CycleReport, Evidence, Exception, ExternalViolation,
    MappingProblem, Report, Rule, Severity, Violation,
};
use asbuilt_core::model::{DependencyTable, Relation, RelationKind, sanitize_id};

use crate::element_json;

/// The line the paste-ready `[[conform.allow]]` entries follow. An entry
/// matches by prefix, so it covers the edges under its two ids as well.
pub const PASTE_HEADER: &str =
    "# To accept, paste and give each a reason (an entry also covers the edges under its two ids):";

/// The line the paste-ready `[[conform.cycle_allow]]` entries follow.
pub const CYCLE_PASTE_HEADER: &str =
    "# To accept a cycle, paste and give it a reason (an entry names exactly the cycle's members):";

/// The text form: what goes to stdout and what goes to stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub out: String,
    pub err: String,
}

/// The report as text. On stdout: a block per violation (an external
/// package off its group's list among them), a line per mapping problem
/// and stale exception, the edges each exception excused, a block per
/// cycle and a line per cycle exception, then the paste-ready
/// `[[conform.allow]]` and `[[conform.cycle_allow]]` entries, and on a
/// passing run `<root_name> conforms to <architectures>`, or, with no
/// architecture, a line saying that only cycles were checked (or nothing,
/// under `cycles = "off"`). On stderr: a warning counting the cycles `warn` let
/// through, then, on a failing run, the verdict.
pub fn text(report: &Report, root_name: &str, noun: &dyn Fn(&str) -> String) -> Text {
    let mut blocks: Vec<String> = Vec::new();
    blocks.extend(
        report
            .architectures
            .iter()
            .flat_map(|a| a.violations.iter().map(|v| violation(v, &a.name))),
    );
    blocks.extend(
        report
            .architectures
            .iter()
            .flat_map(|a| a.externals.iter().map(|v| unlisted(v, &a.name))),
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
    let cycles = report.cycles.as_ref();
    if let Some(cycles) = cycles {
        blocks.extend(cycles.found.iter().map(cycle));
        blocks.extend(cycles.exceptions.iter().map(|e| {
            let members = e.members.join(", ");
            match &e.excused {
                None => format!(
                    "the cycle exception for {members} excuses nothing: no cycle has exactly these members; update them or remove it\n"
                ),
                Some(cycle) => format!(
                    "cycle among {members} excused by its exception ({}):\n{}",
                    e.reason,
                    relation_lines(&cycle.relations)
                ),
            }
        }));
    }
    let allows: Vec<String> = report
        .architectures
        .iter()
        .flat_map(|a| a.violations.iter().map(|v| allow_entry(v, &a.name)))
        .collect();
    if !allows.is_empty() {
        blocks.push(format!("{PASTE_HEADER}\n{}", allows.join("\n")));
    }
    let cycle_allows: Vec<String> = cycles
        .map(|c| c.found.iter().map(cycle_allow_entry).collect())
        .unwrap_or_default();
    if !cycle_allows.is_empty() {
        blocks.push(format!("{CYCLE_PASTE_HEADER}\n{}", cycle_allows.join("\n")));
    }

    let err = if report.conforms() {
        let names: Vec<&str> = report
            .architectures
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        match (names.as_slice(), cycles) {
            ([], Some(_)) => blocks.push(format!(
                "{root_name} declares no architecture; checked for cycles among modules only\n"
            )),
            ([], None) => {}
            _ => blocks.push(format!("{root_name} conforms to {}\n", names.join(", "))),
        }
        cycle_warning(cycles)
    } else {
        let mut verdict: Vec<String> = report
            .architectures
            .iter()
            .filter(|a| !a.conforms())
            .map(|a| {
                format!(
                    "{} of {}",
                    counted(a.problems(), "violation", "violations"),
                    a.name
                )
            })
            .collect();
        if let Some(cycles) = cycles {
            verdict.extend(cycle_verdict(cycles));
        }
        format!("{}asbuilt: {}\n", cycle_warning(cycles), verdict.join(", "))
    };
    Text {
        out: blocks.join("\n"),
        err,
    }
}

/// The cycle check's part of a failing verdict: the cycles that fail the
/// run, and the exceptions that excuse nothing.
fn cycle_verdict(cycles: &CycleReport) -> Vec<String> {
    [
        (cycles.failing(), "cycle", "cycles"),
        (
            cycles.stale(),
            "cycle exception that excuses nothing",
            "cycle exceptions that excuse nothing",
        ),
    ]
    .into_iter()
    .filter(|&(n, _, _)| n > 0)
    .map(|(n, one, many)| counted(n, one, many))
    .collect()
}

/// The stderr line for the cycles `warn` lets through, empty when there
/// are none.
fn cycle_warning(cycles: Option<&CycleReport>) -> String {
    match cycles.map_or(0, CycleReport::warned) {
        0 => String::new(),
        n => format!(
            "asbuilt: warning: {} among modules\n",
            counted(n, "cycle", "cycles")
        ),
    }
}

/// `n` and the noun that agrees with it: `1 cycle`, `2 cycles`.
fn counted(n: usize, one: &str, many: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

/// One cycle: its members, then each relation that closes it, indented.
fn cycle(cycle: &Cycle) -> String {
    let members: Vec<String> = cycle.members.iter().map(|m| sanitize_id(m)).collect();
    format!(
        "cycle among {}\n{}",
        members.join(", "),
        relation_lines(&cycle.relations)
    )
}

/// Each relation of a cycle on its own line, indented: its two ends, its
/// kind, and its items.
fn relation_lines(relations: &[Relation]) -> String {
    relations
        .iter()
        .map(|r| {
            format!(
                "  {} -> {}: {}\n",
                sanitize_id(&r.source),
                sanitize_id(&r.target),
                relation_line(r.kind, &r.items)
            )
        })
        .collect()
}

/// A `[[conform.cycle_allow]]` entry for one cycle, with an empty reason
/// so that pasting it unedited fails until someone writes one.
fn cycle_allow_entry(cycle: &Cycle) -> String {
    let members: Vec<String> = cycle
        .members
        .iter()
        .map(|m| quote(&sanitize_id(m)))
        .collect();
    format!(
        "[[conform.cycle_allow]]\nmembers = [{}]\nreason = \"\"\n",
        members.join(", ")
    )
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
    block.push_str(&evidence_lines(&v.evidence));
    block
}

/// An external package its group's list leaves out: the declaring crate
/// with its group, the package, the rule, then each manifest entry.
fn unlisted(v: &ExternalViolation, architecture: &str) -> String {
    let (group, package, rule) = (&v.group, &v.package, ExternalViolation::RULE);
    format!(
        "{} ({group}) -> {package}\n  breaks {rule} in {architecture}: {package} is not on {group}'s list\n{}",
        sanitize_id(&v.from),
        evidence_lines(&v.evidence)
    )
}

/// Each piece of evidence on its own line, indented under its violation.
fn evidence_lines(evidence: &[Evidence]) -> String {
    evidence
        .iter()
        .map(|e| format!("  {}\n", evidence_line(e)))
        .collect()
}

/// One piece of evidence on a line: a relation's kind and items, or the
/// manifest table and the package it declares, as `Cargo.toml` writes the
/// table (`[target.'cfg(unix)'.dependencies]` for one platform).
fn evidence_line(evidence: &Evidence) -> String {
    match evidence {
        Evidence::Relation { kind, items } => relation_line(*kind, items),
        Evidence::Manifest {
            table,
            package,
            platform,
        } => match platform {
            None => format!("[{}] {package}", table_name(*table)),
            Some(platform) => format!("[target.'{platform}'.{}] {package}", table_name(*table)),
        },
    }
}

/// A relation's kind and the items behind it, as a violation's evidence
/// and a cycle's edges print them.
fn relation_line(kind: RelationKind, items: &[String]) -> String {
    format!("{} {}", kind.keyword(), items.join(", "))
}

/// The table's name in `Cargo.toml`, the only manifest a front-end reads.
fn table_name(table: DependencyTable) -> &'static str {
    match table {
        DependencyTable::Normal => "dependencies",
        DependencyTable::Build => "build-dependencies",
    }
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
        MappingProblem::UnusedExternal { group, package } => format!(
            "externals of {group} in {architecture} lists {package}, which no member of {group} declares as an external crate; remove it\n"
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
    format!(
        "[[conform.allow]]\narchitecture = {}\nfrom = {}\nto = {}\nreason = \"\"\n",
        quote(architecture),
        quote(&sanitize_id(&v.from)),
        quote(&sanitize_id(&v.to))
    )
}

/// A TOML basic string: a JSON string, which TOML reads the same way.
fn quote(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

/// The report as one JSON object: `conforms`, then per architecture its
/// `name`, `conforms`, `violations` (an unlisted external package among
/// them, under the rule `externals`), `mapping` (`unplaced`,
/// `names_nothing`, and `unused_externals`), and `exceptions` (each with
/// `stale` and what it `excused`); then `cycles`, the setting the run
/// used (`off` when it did not look), `findings`, each cycle no
/// `cycle_allow` excused, and `cycle_exceptions`, each `cycle_allow` with
/// `stale`.
pub fn json(report: &Report, noun: &dyn Fn(&str) -> String) -> serde_json::Value {
    use serde_json::json;
    let findings: Vec<_> = report
        .cycles
        .iter()
        .flat_map(|c| c.found.iter().map(|f| cycle_json(f, c.severity)))
        .collect();
    let cycle_exceptions: Vec<_> = report
        .cycles
        .iter()
        .flat_map(|c| &c.exceptions)
        .map(|e| {
            json!({
                "members": e.members,
                "reason": e.reason,
                "stale": e.is_stale(),
                "relations": e
                    .excused
                    .iter()
                    .flat_map(|cycle| cycle.relations.iter().map(relation_json))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "conforms": report.conforms(),
        "architectures": report
            .architectures
            .iter()
            .map(|a| architecture_json(a, noun))
            .collect::<Vec<_>>(),
        "cycles": report
            .cycles
            .as_ref()
            .map_or("off", |c| c.severity.keyword()),
        "findings": findings,
        "cycle_exceptions": cycle_exceptions,
    })
}

/// One cycle as a finding: `finding` (`cycle`), its `severity` (`warn` or
/// `error`), its `members`, and each relation that closes it.
fn cycle_json(cycle: &Cycle, severity: Severity) -> serde_json::Value {
    serde_json::json!({
        "finding": "cycle",
        "severity": severity.keyword(),
        "members": cycle.members.iter().map(|m| sanitize_id(m)).collect::<Vec<_>>(),
        "relations": cycle.relations.iter().map(relation_json).collect::<Vec<_>>(),
    })
}

fn relation_json(r: &Relation) -> serde_json::Value {
    serde_json::json!({
        "from": sanitize_id(&r.source),
        "to": sanitize_id(&r.target),
        "kind": r.kind.keyword(),
        "items": r.items,
    })
}

fn architecture_json(a: &ArchitectureReport, noun: &dyn Fn(&str) -> String) -> serde_json::Value {
    use serde_json::json;
    let mut unplaced = Vec::new();
    let mut names_nothing = Vec::new();
    let mut unused_externals = Vec::new();
    for problem in &a.mapping {
        match problem {
            MappingProblem::Unplaced { id, kind } => {
                unplaced.push(element_json(&sanitize_id(id), kind.keyword(), noun))
            }
            MappingProblem::NamesNothing { group, entry } => {
                names_nothing.push(json!({"group": group, "entry": entry}))
            }
            MappingProblem::UnusedExternal { group, package } => {
                unused_externals.push(json!({"group": group, "package": package}))
            }
        }
    }
    let violations: Vec<_> = a
        .violations
        .iter()
        .map(violation_json)
        .chain(a.externals.iter().map(unlisted_json))
        .collect();
    json!({
        "name": a.name,
        "conforms": a.conforms(),
        "violations": violations,
        "mapping": {
            "unplaced": unplaced,
            "names_nothing": names_nothing,
            "unused_externals": unused_externals,
        },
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
/// a `source` (`relation`, with its `kind` and `items`, or `manifest`,
/// with its `table`, `package`, and `platform`).
fn violation_json(v: &Violation) -> serde_json::Value {
    use serde_json::json;
    let breach = match v.rule {
        Rule::Layers(breach) => breach.keyword(),
    };
    let evidence: Vec<_> = v.evidence.iter().map(evidence_json).collect();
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

/// An external package off its group's list: `rule` (`externals`), the
/// declaring crate and its group, the `package`, and the manifest
/// `evidence`.
fn unlisted_json(v: &ExternalViolation) -> serde_json::Value {
    serde_json::json!({
        "rule": ExternalViolation::RULE,
        "from": sanitize_id(&v.from),
        "from_group": v.group,
        "package": v.package,
        "evidence": v.evidence.iter().map(evidence_json).collect::<Vec<_>>(),
    })
}

fn evidence_json(evidence: &Evidence) -> serde_json::Value {
    use serde_json::json;
    match evidence {
        Evidence::Relation { kind, items } => json!({
            "source": "relation",
            "kind": kind.keyword(),
            "items": items,
        }),
        Evidence::Manifest {
            table,
            package,
            platform,
        } => json!({
            "source": "manifest",
            "table": table_name(*table),
            "package": package,
            "platform": platform,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asbuilt_core::conform::CycleException;

    #[test]
    fn each_dependency_table_is_named_as_cargo_toml_names_it() {
        assert_eq!(
            [DependencyTable::Normal, DependencyTable::Build].map(table_name),
            ["dependencies", "build-dependencies"]
        );
    }
    use asbuilt_core::ElementKind;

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
            externals: vec![],
            mapping: vec![],
            exceptions: vec![],
        }
    }

    fn report(architectures: Vec<ArchitectureReport>) -> Report {
        Report {
            architectures,
            cycles: None,
        }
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

    fn manifest(package: &str, platform: Option<&str>) -> Evidence {
        Evidence::Manifest {
            table: DependencyTable::Normal,
            package: package.into(),
            platform: platform.map(str::to_string),
        }
    }

    fn unlisted() -> ExternalViolation {
        ExternalViolation {
            from: id("domain"),
            group: "core".into(),
            package: "tokio".into(),
            evidence: vec![Evidence::Manifest {
                table: DependencyTable::Build,
                package: "tokio".into(),
                platform: None,
            }],
        }
    }

    #[test]
    fn manifest_evidence_names_its_table_and_package_indented() {
        let mut r = with_violation();
        r.architectures[0].violations[0].evidence = vec![manifest("app-top", None)];
        let out = render(&r).out;
        assert!(out.contains("\n  [dependencies] app-top\n"), "{out}");
    }

    #[test]
    fn manifest_evidence_for_one_platform_names_the_target_table() {
        let mut r = with_violation();
        r.architectures[0].violations[0].evidence = vec![manifest("app-top", Some("cfg(unix)"))];
        let out = render(&r).out;
        assert!(
            out.contains("\n  [target.'cfg(unix)'.dependencies] app-top\n"),
            "{out}"
        );
    }

    #[test]
    fn manifest_evidence_as_json_carries_its_table_package_and_platform() {
        let mut v = upward();
        v.evidence = vec![manifest("app-top", Some("cfg(unix)"))];
        assert_eq!(
            violation_json(&v)["evidence"],
            serde_json::json!([{
                "source": "manifest",
                "table": "dependencies",
                "package": "app-top",
                "platform": "cfg(unix)",
            }])
        );
    }

    #[test]
    fn an_unlisted_external_names_its_crate_group_and_package_then_its_table() {
        let mut a = architecture("crates");
        a.externals.push(unlisted());
        let out = render(&report(vec![a])).out;
        assert!(
            out.starts_with("domain (core) -> tokio\n")
                && out.contains("\n  breaks externals in crates: ")
                && out.contains("\n  [build-dependencies] tokio\n"),
            "{out}"
        );
    }

    #[test]
    fn an_unlisted_external_gets_no_paste_ready_exception() {
        let mut a = architecture("crates");
        a.externals.push(unlisted());
        let out = render(&report(vec![a])).out;
        assert!(!out.contains(PASTE_HEADER), "{out}");
    }

    #[test]
    fn an_unlisted_external_counts_in_the_verdict() {
        let mut a = architecture("crates");
        a.externals.push(unlisted());
        assert_eq!(
            render(&report(vec![a])).err,
            "asbuilt: 1 violation of crates\n"
        );
    }

    #[test]
    fn an_unlisted_external_as_json_is_a_violation_of_the_externals_rule() {
        let mut a = architecture("crates");
        a.violations.push(upward());
        a.externals.push(unlisted());
        assert_eq!(
            architecture_json(&a, &rust_noun)["violations"][1],
            serde_json::json!({
                "rule": "externals",
                "from": "domain",
                "from_group": "core",
                "package": "tokio",
                "evidence": [{
                    "source": "manifest",
                    "table": "build-dependencies",
                    "package": "tokio",
                    "platform": null,
                }],
            })
        );
    }

    #[test]
    fn an_unused_external_is_named_with_its_group() {
        let mut a = architecture("crates");
        a.mapping.push(MappingProblem::UnusedExternal {
            group: "core".into(),
            package: "thiserror".into(),
        });
        let out = render(&report(vec![a])).out;
        assert!(
            out.contains("thiserror") && out.contains("core") && out.contains(" crates"),
            "{out}"
        );
    }

    #[test]
    fn the_json_mapping_lists_unused_externals() {
        let mut a = architecture("crates");
        a.mapping.push(MappingProblem::UnusedExternal {
            group: "core".into(),
            package: "thiserror".into(),
        });
        assert_eq!(
            architecture_json(&a, &rust_noun)["mapping"]["unused_externals"],
            serde_json::json!([{"group": "core", "package": "thiserror"}])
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
                "unused_externals": [],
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

    fn cycle_of(a: &str, b: &str) -> Cycle {
        let relation = |from: &str, to: &str| Relation {
            source: id(from),
            target: id(to),
            kind: RelationKind::Calls,
            items: vec!["run".into()],
            technology: None,
        };
        Cycle {
            members: vec![id(a), id(b)],
            relations: vec![relation(a, b), relation(b, a)],
        }
    }

    fn stale_cycle_exception() -> CycleException {
        CycleException {
            members: vec!["app.x".into(), "app.y".into()],
            reason: "r".into(),
            excused: None,
        }
    }

    #[test]
    fn a_stale_cycle_exception_line_offers_updating_its_members_or_removing_it() {
        let report = with_cycles(
            vec![],
            Severity::Warn,
            vec![],
            vec![stale_cycle_exception()],
        );
        assert_eq!(
            render(&report).out,
            "the cycle exception for app.x, app.y excuses nothing: no cycle has exactly these members; update them or remove it\n"
        );
    }

    #[test]
    fn with_no_architecture_and_cycles_off_the_text_claims_no_cycle_check() {
        assert_eq!(render(&report(vec![])).out, "");
    }

    #[test]
    fn the_json_names_the_cycles_setting_the_run_used() {
        for (report, setting) in [
            (report(vec![]), "off"),
            (with_cycles(vec![], Severity::Warn, vec![], vec![]), "warn"),
            (
                with_cycles(vec![], Severity::Error, vec![], vec![]),
                "error",
            ),
        ] {
            assert_eq!(json(&report, &rust_noun)["cycles"], setting);
        }
    }

    /// `architectures`, with a cycle check of `severity` that found
    /// `found` and holds `exceptions`.
    fn with_cycles(
        architectures: Vec<ArchitectureReport>,
        severity: Severity,
        found: Vec<Cycle>,
        exceptions: Vec<CycleException>,
    ) -> Report {
        Report {
            architectures,
            cycles: Some(CycleReport {
                severity,
                found,
                exceptions,
            }),
        }
    }

    #[test]
    fn a_cycle_as_json_carries_its_severity_members_and_relations() {
        let report = with_cycles(
            vec![],
            Severity::Error,
            vec![cycle_of("app.a", "app.b")],
            vec![],
        );
        assert_eq!(
            json(&report, &rust_noun)["findings"],
            serde_json::json!([{
                "finding": "cycle",
                "severity": "error",
                "members": ["app.a", "app.b"],
                "relations": [
                    {"from": "app.a", "to": "app.b", "kind": "calls", "items": ["run"]},
                    {"from": "app.b", "to": "app.a", "kind": "calls", "items": ["run"]},
                ],
            }])
        );
    }

    #[test]
    fn the_verdict_counts_failing_cycles_and_stale_cycle_exceptions_after_the_architectures() {
        let mut core = architecture("core");
        core.violations.push(upward());
        let report = with_cycles(
            vec![core],
            Severity::Error,
            vec![cycle_of("app.a", "app.b"), cycle_of("app.c", "app.d")],
            vec![stale_cycle_exception(), stale_cycle_exception()],
        );
        assert_eq!(
            render(&report).err,
            "asbuilt: 1 violation of core, 2 cycles, 2 cycle exceptions that excuse nothing\n"
        );
    }

    #[test]
    fn one_failing_cycle_and_one_stale_cycle_exception_are_counted_in_the_singular() {
        let report = with_cycles(
            vec![],
            Severity::Error,
            vec![cycle_of("app.a", "app.b")],
            vec![stale_cycle_exception()],
        );
        assert_eq!(
            render(&report).err,
            "asbuilt: 1 cycle, 1 cycle exception that excuses nothing\n"
        );
    }

    #[test]
    fn warned_cycles_are_counted_in_one_warning_line() {
        let report = with_cycles(
            vec![architecture("core")],
            Severity::Warn,
            vec![cycle_of("app.a", "app.b"), cycle_of("app.c", "app.d")],
            vec![],
        );
        assert_eq!(
            render(&report).err,
            "asbuilt: warning: 2 cycles among modules\n"
        );
    }

    #[test]
    fn a_cycle_warning_precedes_the_verdict_of_a_failing_run() {
        let report = with_cycles(
            with_violation().architectures,
            Severity::Warn,
            vec![cycle_of("app.a", "app.b")],
            vec![],
        );
        assert_eq!(
            render(&report).err,
            "asbuilt: warning: 1 cycle among modules\nasbuilt: 1 violation of core\n"
        );
    }

    #[test]
    fn cycle_blocks_come_after_every_violation_block() {
        let report = with_cycles(
            with_violation().architectures,
            Severity::Warn,
            vec![cycle_of("app.a", "app.b")],
            vec![],
        );
        let out = render(&report).out;
        let (violation, cycle) = (
            out.find("app.low (low) -> app.top (top)"),
            out.find("cycle among app.a, app.b"),
        );
        assert!(
            matches!((violation, cycle), (Some(v), Some(c)) if v < c),
            "{out}"
        );
    }

    #[test]
    fn a_pasted_cycle_allow_for_a_member_with_a_dot_in_a_segment_resolves() {
        let cycle = Cycle {
            members: vec![vec!["app".into(), "my.mod".into()], id("app.b")],
            relations: vec![],
        };
        let entry = cycle_allow_entry(&cycle);
        let parsed: asbuilt_core::Config = format!("[conform]\n{entry}").parse().unwrap();
        assert_eq!(
            parsed.conform.unwrap().cycle_allow[0].members,
            ["app.my_mod", "app.b"]
        );
    }

    fn excusing(cycle: Cycle) -> CycleException {
        CycleException {
            members: vec!["app.a".into(), "app.b".into()],
            reason: "the handshake".into(),
            excused: Some(cycle),
        }
    }

    #[test]
    fn a_clean_run_still_lists_the_relations_a_cycle_exception_excused() {
        let report = with_cycles(
            vec![],
            Severity::Error,
            vec![],
            vec![excusing(cycle_of("app.a", "app.b"))],
        );
        assert_eq!(
            render(&report).out,
            "cycle among app.a, app.b excused by its exception (the handshake):\n  app.a -> app.b: calls run\n  app.b -> app.a: calls run\n\nrepo declares no architecture; checked for cycles among modules only\n"
        );
    }

    #[test]
    fn a_cycle_exception_as_json_carries_the_relations_it_excused() {
        let report = with_cycles(
            vec![],
            Severity::Warn,
            vec![],
            vec![excusing(cycle_of("app.a", "app.b"))],
        );
        assert_eq!(
            json(&report, &rust_noun)["cycle_exceptions"],
            serde_json::json!([{
                "members": ["app.a", "app.b"],
                "reason": "the handshake",
                "stale": false,
                "relations": [
                    {"from": "app.a", "to": "app.b", "kind": "calls", "items": ["run"]},
                    {"from": "app.b", "to": "app.a", "kind": "calls", "items": ["run"]},
                ],
            }])
        );
    }

    #[test]
    fn a_stale_cycle_exception_as_json_has_no_relations() {
        let report = with_cycles(
            vec![],
            Severity::Warn,
            vec![],
            vec![stale_cycle_exception()],
        );
        assert_eq!(
            json(&report, &rust_noun)["cycle_exceptions"],
            serde_json::json!([{
                "members": ["app.x", "app.y"],
                "reason": "r",
                "stale": true,
                "relations": [],
            }])
        );
    }
}
