//! The architecture check behind `asbuilt conform`: the groups and
//! layers declared under `[conform]`, held against the relations a survey
//! found and the dependencies each package declares, and each group's
//! `externals` list held against the external packages its members
//! declare. A rule is checked on each relation on its own (a path through
//! another element is not followed). Beside the rules it finds each cycle
//! among sibling modules, which does follow paths. The result is a
//! [`Report`] of values the CLI formats.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use crate::config::{Allow, Architecture, ConformConfig, CycleAllow, Cycles};
use crate::error::{Error, LayerProblem, Result};
use crate::model::{
    Dependency, DependencyTable, Element, ElementKind, Id, Model, Relation, RelationKind,
    is_lineal, sanitize_segment,
};

/// What `conform` found: one entry per declared architecture, in the
/// config's order, and the cycles among sibling modules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub architectures: Vec<ArchitectureReport>,
    /// `None` when `cycles = "off"`.
    pub cycles: Option<CycleReport>,
}

impl Report {
    /// Whether every architecture conforms and no cycle fails the run.
    pub fn conforms(&self) -> bool {
        self.architectures.iter().all(ArchitectureReport::conforms)
            && self.cycles.as_ref().is_none_or(|c| c.problems() == 0)
    }
}

/// The cycle check: each cycle among sibling modules that no
/// `cycle_allow` excuses, and each `cycle_allow`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CycleReport {
    pub severity: Severity,
    /// Sorted by their members.
    pub found: Vec<Cycle>,
    pub exceptions: Vec<CycleException>,
}

impl CycleReport {
    /// The cycles that fail the run: all of them under `Severity::Error`,
    /// none under `Severity::Warn`.
    pub fn failing(&self) -> usize {
        match self.severity {
            Severity::Error => self.found.len(),
            Severity::Warn => 0,
        }
    }

    /// The exceptions that excuse nothing.
    pub fn stale(&self) -> usize {
        self.exceptions.iter().filter(|e| e.is_stale()).count()
    }

    /// The cycles reported without failing the run: all of them under
    /// `Severity::Warn`, none under `Severity::Error`.
    pub fn warned(&self) -> usize {
        self.found.len() - self.failing()
    }

    /// Everything in the cycle check that fails the run.
    pub fn problems(&self) -> usize {
        self.failing() + self.stale()
    }
}

/// What a finding does to the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Warn,
    Error,
}

impl Severity {
    /// The severity's name as the config and the JSON write it.
    pub fn keyword(self) -> &'static str {
        match self {
            Severity::Warn => "warn",
            Severity::Error => "error",
        }
    }
}

/// Sibling modules that reach one another through `implements`,
/// `constructs`, and `calls` relations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cycle {
    /// Sorted.
    pub members: Vec<Id>,
    /// Each relation from one member, or a module under it, to another:
    /// every edge of the cycle, sorted by its ends.
    pub relations: Vec<Relation>,
}

/// A `[[conform.cycle_allow]]` entry and the cycle it excused: the one
/// with exactly its members. One that excused none is stale, and fails
/// the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CycleException {
    pub members: Vec<String>,
    pub reason: String,
    pub excused: Option<Cycle>,
}

impl CycleException {
    pub fn is_stale(&self) -> bool {
        self.excused.is_none()
    }
}

/// One architecture's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchitectureReport {
    pub name: String,
    /// The edges that break a rule and no exception excuses.
    pub violations: Vec<Violation>,
    /// The external packages a group's `externals` list leaves out.
    pub externals: Vec<ExternalViolation>,
    /// Where the groups and the model disagree.
    pub mapping: Vec<MappingProblem>,
    /// Each exception for this architecture, with what it excused.
    pub exceptions: Vec<Exception>,
}

impl ArchitectureReport {
    /// Violations, mapping problems, and stale exceptions together:
    /// everything that fails the run.
    pub fn problems(&self) -> usize {
        self.violations.len()
            + self.externals.len()
            + self.mapping.len()
            + self.exceptions.iter().filter(|e| e.is_stale()).count()
    }

    pub fn conforms(&self) -> bool {
        self.problems() == 0
    }
}

/// A relation that breaks a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub rule: Rule,
    pub from: Id,
    pub to: Id,
    pub from_group: String,
    pub to_group: String,
    pub evidence: Vec<Evidence>,
}

/// The rule a violation breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    Layers(Breach),
}

impl Rule {
    /// The rule's name as the config and the JSON write it.
    pub fn keyword(self) -> &'static str {
        match self {
            Rule::Layers(_) => "layers",
        }
    }
}

/// How an edge breaks `layers`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Breach {
    /// From a group to one in a higher layer.
    Upward,
    /// Between two groups listed together in one layer.
    SameLayer,
}

impl Breach {
    /// The breach's name as the JSON writes it.
    pub fn keyword(self) -> &'static str {
        match self {
            Breach::Upward => "upward",
            Breach::SameLayer => "same_layer",
        }
    }
}

/// What makes the edge: a relation the survey found, with the strongest
/// kind and the item names behind it, or a dependency a manifest
/// declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evidence {
    Relation {
        kind: RelationKind,
        items: Vec<String>,
    },
    Manifest {
        table: DependencyTable,
        package: String,
        platform: Option<String>,
    },
}

impl ExternalViolation {
    /// The rule's name as the config and the JSON write it.
    pub const RULE: &'static str = "externals";
}

impl Evidence {
    fn of(dependency: &Dependency) -> Self {
        Evidence::Manifest {
            table: dependency.table,
            package: dependency.package.clone(),
            platform: dependency.platform.clone(),
        }
    }
}

/// A package a member declares as a dependency that its group's
/// `externals` list does not name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalViolation {
    pub from: Id,
    pub group: String,
    pub package: String,
    /// Each manifest entry that declares it.
    pub evidence: Vec<Evidence>,
}

/// Where the declared groups and the surveyed model disagree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MappingProblem {
    /// A member of the scope in no group and not `exempt`.
    Unplaced { id: Id, kind: ElementKind },
    /// A group (or `exempt`, when `group` is `None`) entry that names no
    /// element, as written.
    NamesNothing {
        group: Option<String>,
        entry: String,
    },
    /// An `externals` entry that no member of its group declares.
    UnusedExternal { group: String, package: String },
}

/// A `[[conform.allow]]` entry and the violations it excused. One that
/// excused none is stale, and fails the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exception {
    pub from: String,
    pub to: String,
    pub reason: String,
    pub excused: Vec<Violation>,
}

impl Exception {
    pub fn is_stale(&self) -> bool {
        self.excused.is_empty()
    }
}

/// Check `model` against every architecture in `config`.
///
/// An error is a config the model cannot be checked against (a group in
/// no layer, an id placed twice, an exception with no reason); anything
/// the code does is in the [`Report`].
///
/// ```
/// use asbuilt_core::conform::{Breach, Rule, conform};
/// use asbuilt_core::{Config, Element, ElementKind, Model, Relation, RelationKind};
///
/// let module = |id: &str| Element {
///     id: id.split('.').map(String::from).collect(),
///     kind: ElementKind::Component,
///     title: id.to_string(),
///     description: None,
///     technology: None,
///     path: None,
///     tags: vec![],
/// };
/// let model = Model {
///     elements: ["app", "app.cli", "app.core", "app.util"].map(module).to_vec(),
///     relations: vec![Relation {
///         source: vec!["app".into(), "util".into()],
///         target: vec!["app".into(), "cli".into()],
///         kind: RelationKind::Calls,
///         items: vec!["run".into()],
///         technology: None,
///     }],
///     ..Default::default()
/// };
/// let config: Config = r#"
/// [[conform.architecture]]
/// name = "app"
/// within = "app"
/// layers = ["top", "middle", "bottom"]
/// groups = { top = ["app.cli"], middle = ["app.core"], bottom = ["app.util"] }
/// "#
/// .parse()
/// .unwrap();
///
/// let report = conform(&model, config.conform.as_ref().unwrap()).unwrap();
///
/// let violation = &report.architectures[0].violations[0];
/// assert_eq!(violation.rule, Rule::Layers(Breach::Upward));
/// assert_eq!((violation.from_group.as_str(), violation.to_group.as_str()), ("bottom", "top"));
/// assert!(!report.conforms());
/// ```
pub fn conform(model: &Model, config: &ConformConfig) -> Result<Report> {
    config.validate()?;
    let index = Index::new(model);
    let architectures = config
        .architecture
        .iter()
        .map(|architecture| {
            let allows: Vec<&Allow> = config
                .allow
                .iter()
                .filter(|allow| allow.architecture == architecture.name)
                .collect();
            check(&index, architecture, &allows)
        })
        .collect::<Result<_>>()?;
    let cycles = match config.cycles {
        Cycles::Off => None,
        Cycles::Warn => Some(Severity::Warn),
        Cycles::Error => Some(Severity::Error),
    }
    .map(|severity| cycle_report(&index, severity, &config.cycle_allow));
    Ok(Report {
        architectures,
        cycles,
    })
}

/// The cycles among sibling modules, less those a `cycle_allow` names
/// exactly, and each `cycle_allow` with whether it matched.
fn cycle_report(index: &Index, severity: Severity, allows: &[CycleAllow]) -> CycleReport {
    let mut found: Vec<(BTreeSet<Key>, Cycle)> = cycles(index)
        .into_iter()
        .map(|cycle| (cycle.members.iter().map(|m| key_of(m)).collect(), cycle))
        .collect();
    let exceptions = allows
        .iter()
        .map(|allow| {
            let named = allow_keys(allow);
            let excused = found
                .iter()
                .position(|(keys, _)| *keys == named)
                .map(|i| found.remove(i).1);
            CycleException {
                members: allow.members.clone(),
                reason: allow.reason.clone(),
                excused,
            }
        })
        .collect();
    CycleReport {
        severity,
        found: found.into_iter().map(|(_, cycle)| cycle).collect(),
        exceptions,
    }
}

/// The members a `cycle_allow` names, in the spelling ids compare in.
fn allow_keys(allow: &CycleAllow) -> BTreeSet<Key> {
    allow.members.iter().map(|m| key_of_entry(m)).collect()
}

/// Each set of sibling modules that reach one another through
/// `implements`, `constructs`, and `calls` relations, a relation between
/// modules under two siblings counting for the siblings.
fn cycles(index: &Index) -> Vec<Cycle> {
    let mut edges: BTreeMap<(Key, Key), Vec<&Relation>> = BTreeMap::new();
    for (source, target, relation) in &index.relations {
        if relation.kind.is_strong()
            && let Some(pair) = siblings(index, source, target)
        {
            edges.entry(pair).or_default().push(relation);
        }
    }
    let mut next: BTreeMap<&Key, BTreeSet<&Key>> = BTreeMap::new();
    for (from, to) in edges.keys() {
        next.entry(from).or_default().insert(to);
    }
    let reach: BTreeMap<&Key, BTreeSet<&Key>> = next
        .keys()
        .map(|&node| (node, reachable(&next, node)))
        .collect();

    let mut placed: BTreeSet<&Key> = BTreeSet::new();
    let mut found = Vec::new();
    for (&node, reached) in &reach {
        if placed.contains(node) {
            continue;
        }
        // A node is in a cycle with each node it reaches that reaches it
        // back, itself included when it is in a cycle at all.
        let cycle: BTreeSet<&Key> = reached
            .iter()
            .copied()
            .filter(|&other| reach.get(other).is_some_and(|back| back.contains(node)))
            .collect();
        if cycle.is_empty() {
            continue;
        }
        let mut relations: Vec<Relation> = edges
            .iter()
            .filter(|((from, to), _)| cycle.contains(from) && cycle.contains(to))
            .flat_map(|(_, relations)| relations.iter().map(|&r| r.clone()))
            .collect();
        relations.sort_by(|a, b| (&a.source, &a.target).cmp(&(&b.source, &b.target)));
        found.push(Cycle {
            members: cycle
                .iter()
                .map(|&key| index.elements[key].id.clone())
                .collect(),
            relations,
        });
        placed.extend(cycle);
    }
    found
}

/// The two sibling modules an edge `source -> target` runs between: the
/// ancestors of each end just below the deepest element they share. `None`
/// when either end is at or above that element, when they share nothing
/// (two crates, which Cargo keeps acyclic), or when either sibling is not a
/// module or is at or under a `tests` or `examples` element.
fn siblings(index: &Index, source: &Key, target: &Key) -> Option<(Key, Key)> {
    let shared = source
        .iter()
        .zip(target)
        .take_while(|(a, b)| a == b)
        .count();
    if shared == 0 || is_lineal(source, target) {
        return None;
    }
    let is_module = |key: &[String]| {
        index
            .elements
            .get(key)
            .is_some_and(|e| e.kind == ElementKind::Component)
            && !index.is_test_or_example(key)
    };
    let (from, to) = (&source[..=shared], &target[..=shared]);
    (is_module(from) && is_module(to)).then(|| (from.to_vec(), to.to_vec()))
}

/// Every node a path from `start` reaches, `start` among them only when
/// a path leads back to it.
fn reachable<'k>(next: &BTreeMap<&'k Key, BTreeSet<&'k Key>>, start: &'k Key) -> BTreeSet<&'k Key> {
    let mut reached = BTreeSet::new();
    let mut stack: Vec<&Key> = next.get(start).into_iter().flatten().copied().collect();
    while let Some(node) = stack.pop() {
        if reached.insert(node) {
            stack.extend(next.get(node).into_iter().flatten().copied());
        }
    }
    reached
}

impl ConformConfig {
    /// The checks that need no model: architecture names are unique,
    /// each architecture's `layers` and `groups` name the same groups
    /// once each, each exception names a declared architecture and
    /// gives a reason, and each `cycle_allow` names at least two distinct
    /// members and gives a reason (whatever `cycles` says). [`conform`]
    /// runs it first; the CLI runs it on every load, so a broken
    /// `[conform]` fails `survey` and `check` too.
    pub fn validate(&self) -> Result<()> {
        let mut names = BTreeSet::new();
        for architecture in &self.architecture {
            if !names.insert(architecture.name.as_str()) {
                return Err(Error::DuplicateArchitecture {
                    name: architecture.name.clone(),
                });
            }
            check_layers(architecture)?;
            check_externals(architecture)?;
        }
        for allow in &self.allow {
            if !names.contains(allow.architecture.as_str()) {
                return Err(Error::AllowUnknownArchitecture {
                    architecture: allow.architecture.clone(),
                    from: allow.from.clone(),
                    to: allow.to.clone(),
                    have: names.iter().copied().collect::<Vec<_>>().join(", "),
                });
            }
            if allow.reason.trim().is_empty() {
                return Err(Error::AllowWithoutReason {
                    architecture: allow.architecture.clone(),
                    from: allow.from.clone(),
                    to: allow.to.clone(),
                });
            }
        }
        for allow in &self.cycle_allow {
            if allow_keys(allow).len() < 2 {
                return Err(Error::CycleAllowTooFew {
                    members: allow.members.clone(),
                });
            }
            if allow.reason.trim().is_empty() {
                return Err(Error::CycleAllowWithoutReason {
                    members: allow.members.join(", "),
                });
            }
        }
        Ok(())
    }
}

/// An id in the spelling both sides compare in: each segment as LikeC4
/// writes it, so `my-crate` and `my_crate` are the same id.
type Key = Vec<String>;

fn key_of(id: &[String]) -> Key {
    id.iter().map(|segment| sanitize_segment(segment)).collect()
}

fn key_of_entry(entry: &str) -> Key {
    entry.split('.').map(sanitize_segment).collect()
}

/// Whether the edge `from -> to` lies under the pair `(over_from,
/// over_to)`: each end at or under its id.
fn under((over_from, over_to): (&Key, &Key), from: &Key, to: &Key) -> bool {
    from.starts_with(over_from) && to.starts_with(over_to)
}

/// The model's elements, relations, and dependencies by key, built once
/// for every architecture.
struct Index<'m> {
    elements: BTreeMap<Key, &'m Element>,
    relations: Vec<(Key, Key, &'m Relation)>,
    dependencies: Vec<(Key, &'m Dependency)>,
}

impl<'m> Index<'m> {
    fn new(model: &'m Model) -> Self {
        Index {
            elements: model.elements.iter().map(|e| (key_of(&e.id), e)).collect(),
            relations: model
                .relations
                .iter()
                .map(|r| (key_of(&r.source), key_of(&r.target), r))
                .collect(),
            dependencies: model
                .dependencies
                .iter()
                .map(|d| (key_of(&d.from), d))
                .collect(),
        }
    }

    /// Whether `key` is at or under a `tests` or `examples` element,
    /// which no scope holds.
    fn is_test_or_example(&self, key: &[String]) -> bool {
        (1..=key.len()).any(|len| {
            self.elements
                .get(&key[..len])
                .is_some_and(|e| matches!(e.kind, ElementKind::Tests | ElementKind::Examples))
        })
    }
}

/// Where an in-scope element sits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement<'a> {
    Group(&'a str),
    Exempt,
    Unplaced,
}

/// A group or `exempt` entry: the group it is under (`None` for
/// `exempt`), as written, and its key.
struct Entry<'a> {
    group: Option<&'a str>,
    written: &'a str,
    key: Key,
}

impl Entry<'_> {
    fn label(&self) -> String {
        self.group.unwrap_or("exempt").to_string()
    }
}

/// An architecture's scope: its members are the children of `within`,
/// or the surveyed crates without it.
struct Scope<'i, 'm> {
    index: &'i Index<'m>,
    within: Option<Key>,
    /// `within` as written, for an error.
    within_written: Option<&'i str>,
}

impl<'i, 'm> Scope<'i, 'm> {
    fn new(index: &'i Index<'m>, architecture: &'i Architecture) -> Result<Self> {
        let within = match &architecture.within {
            None => None,
            Some(within) => {
                let key = key_of_entry(within);
                if !index.elements.contains_key(&key) {
                    return Err(Error::UnknownWithin {
                        architecture: architecture.name.clone(),
                        within: within.clone(),
                    });
                }
                Some(key)
            }
        };
        Ok(Scope {
            index,
            within,
            within_written: architecture.within.as_deref(),
        })
    }

    /// Whether `key` lies in the scope, whether or not it names an
    /// element: at or under `within` (`within` itself is never placed, so
    /// an edge from it is never checked), or under a surveyed crate when
    /// there is no `within` (an external is top-level and not a crate, so
    /// it is in no scope), and not at or under a `tests` or `examples`
    /// element.
    fn holds(&self, key: &Key) -> bool {
        let under_root = match &self.within {
            Some(within) => key.starts_with(within),
            None => self
                .index
                .elements
                .get(&key[..1])
                .is_none_or(|e| e.kind == ElementKind::Container),
        };
        under_root && !self.index.is_test_or_example(key)
    }

    /// Whether `key` is a member: in the scope, at the members' depth.
    fn has_member(&self, key: &Key) -> bool {
        let depth = self.within.as_ref().map_or(1, |within| within.len() + 1);
        key.len() == depth && self.holds(key)
    }

    /// The text that says what the members are, for an error.
    fn describe(&self) -> String {
        match self.within_written {
            Some(within) => format!("the children of {within}"),
            None => "the surveyed crates".to_string(),
        }
    }
}

/// Where `key` sits: in the group of the entry it is at or under, or
/// `exempt`, or nowhere.
fn placement<'a>(entries: &[Entry<'a>], key: &Key) -> Placement<'a> {
    entries
        .iter()
        .find(|entry| key.starts_with(&entry.key))
        .map_or(Placement::Unplaced, |entry| match entry.group {
            Some(group) => Placement::Group(group),
            None => Placement::Exempt,
        })
}

fn check(
    index: &Index,
    architecture: &Architecture,
    allows: &[&Allow],
) -> Result<ArchitectureReport> {
    let name = &architecture.name;
    let layer_of = layer_index(architecture);
    let scope = Scope::new(index, architecture)?;

    let entries: Vec<Entry> = architecture
        .groups
        .iter()
        .flat_map(|(group, members)| {
            members.iter().map(move |written| Entry {
                group: Some(group.as_str()),
                written: written.as_str(),
                key: key_of_entry(written),
            })
        })
        .chain(architecture.exempt.iter().map(|written| Entry {
            group: None,
            written: written.as_str(),
            key: key_of_entry(written),
        }))
        .collect();

    for (i, first) in entries.iter().enumerate() {
        for second in &entries[i + 1..] {
            if is_lineal(&first.key, &second.key) {
                return Err(Error::OverlappingMembers {
                    architecture: name.clone(),
                    first_group: first.label(),
                    first: first.written.to_string(),
                    second_group: second.label(),
                    second: second.written.to_string(),
                });
            }
        }
    }
    for entry in &entries {
        if !scope.has_member(&entry.key) {
            return Err(Error::MemberOutOfScope {
                architecture: name.clone(),
                group: entry.label(),
                id: entry.written.to_string(),
                scope: scope.describe(),
            });
        }
    }

    let placement = |key: &Key| placement(&entries, key);

    let mut mapping: Vec<MappingProblem> = index
        .elements
        .iter()
        .filter(|(key, _)| scope.has_member(key) && placement(key) == Placement::Unplaced)
        .map(|(_, element)| MappingProblem::Unplaced {
            id: element.id.clone(),
            kind: element.kind.clone(),
        })
        .collect();
    mapping.extend(
        entries
            .iter()
            .filter(|entry| !index.elements.contains_key(&entry.key))
            .map(|entry| MappingProblem::NamesNothing {
                group: entry.group.map(str::to_string),
                entry: entry.written.to_string(),
            }),
    );

    // The groups at an edge's two ends and how it breaks `layers`, or
    // `None` for an edge the rule allows or does not see.
    let breach = |from: &Key, to: &Key| -> Option<(Breach, &str, &str)> {
        if !scope.holds(from) || !scope.holds(to) {
            return None;
        }
        let (Placement::Group(from_group), Placement::Group(to_group)) =
            (placement(from), placement(to))
        else {
            return None;
        };
        if from_group == to_group {
            return None;
        }
        let breach = match layer_of[from_group].cmp(&layer_of[to_group]) {
            Ordering::Less => return None,
            Ordering::Greater => Breach::Upward,
            Ordering::Equal => Breach::SameLayer,
        };
        Some((breach, from_group, to_group))
    };
    let violation = |(breach, from_group, to_group): (Breach, &str, &str),
                     from: &Id,
                     to: &Id,
                     evidence: Vec<Evidence>| Violation {
        rule: Rule::Layers(breach),
        from: from.clone(),
        to: to.clone(),
        from_group: from_group.to_string(),
        to_group: to_group.to_string(),
        evidence,
    };

    let mut found: Vec<(Key, Key, Violation)> = Vec::new();
    for (from, to, relation) in &index.relations {
        if let Some(broken) = breach(from, to) {
            let evidence = vec![Evidence::Relation {
                kind: relation.kind,
                items: relation.items.clone(),
            }];
            let v = violation(broken, &relation.source, &relation.target, evidence);
            found.push((from.clone(), to.clone(), v));
        }
    }

    // Where the members are packages, each declared dependency on another
    // is an edge too. A `[dependencies]` entry is evidence on every
    // relation between the same two packages that breaks the rule. What no
    // relation backs is a violation of its own, and that includes every
    // build dependency, since the survey reads no build script. Under
    // `within` no member is a package.
    struct Declared<'a> {
        from: &'a Id,
        to: &'a Id,
        normal: Vec<Evidence>,
        build: Vec<Evidence>,
    }
    let mut declared: BTreeMap<(Key, Key), Declared> = BTreeMap::new();
    for (from, dependency) in &index.dependencies {
        if let Some(to) = &dependency.element {
            let entry = declared
                .entry((from.clone(), key_of(to)))
                .or_insert_with(|| Declared {
                    from: &dependency.from,
                    to,
                    normal: Vec::new(),
                    build: Vec::new(),
                });
            match dependency.table {
                DependencyTable::Normal => entry.normal.push(Evidence::of(dependency)),
                DependencyTable::Build => entry.build.push(Evidence::of(dependency)),
            }
        }
    }
    for ((from, to), entry) in declared {
        let Some(broken) = breach(&from, &to) else {
            continue;
        };
        let mut backed = false;
        for (relation_from, relation_to, v) in &mut found {
            if under((&from, &to), relation_from, relation_to) {
                v.evidence.extend(entry.normal.iter().cloned());
                backed = true;
            }
        }
        let unbacked: Vec<Evidence> = if backed {
            entry.build
        } else {
            entry.normal.into_iter().chain(entry.build).collect()
        };
        if !unbacked.is_empty() {
            let v = violation(broken, entry.from, entry.to, unbacked);
            found.push((from, to, v));
        }
    }
    found.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));

    let (externals, unused) = unlisted_externals(index, architecture, &entries);
    mapping.extend(unused);

    let allow_keys: Vec<(Key, Key)> = allows
        .iter()
        .map(|allow| (key_of_entry(&allow.from), key_of_entry(&allow.to)))
        .collect();
    let mut excused: Vec<Vec<Violation>> = vec![Vec::new(); allows.len()];
    let mut violations = Vec::new();
    for (from, to, violation) in found {
        let matching: Vec<usize> = (0..allows.len())
            .filter(|&i| under((&allow_keys[i].0, &allow_keys[i].1), &from, &to))
            .collect();
        match matching.split_last() {
            None => violations.push(violation),
            Some((&last, rest)) => {
                for &i in rest {
                    excused[i].push(violation.clone());
                }
                excused[last].push(violation);
            }
        }
    }
    let exceptions = allows
        .iter()
        .zip(excused)
        .map(|(allow, excused)| Exception {
            from: allow.from.clone(),
            to: allow.to.clone(),
            reason: allow.reason.clone(),
            excused,
        })
        .collect();

    Ok(ArchitectureReport {
        name: name.clone(),
        violations,
        externals,
        mapping,
        exceptions,
    })
}

/// Each external package a member declares that its group's `externals`
/// list leaves out, and each listed package no member of the group
/// declares.
fn unlisted_externals(
    index: &Index,
    architecture: &Architecture,
    entries: &[Entry],
) -> (Vec<ExternalViolation>, Vec<MappingProblem>) {
    let mut unlisted: BTreeMap<(Key, &str), ExternalViolation> = BTreeMap::new();
    let mut listed_and_declared: BTreeSet<(&str, &str)> = BTreeSet::new();
    for (from, dependency) in &index.dependencies {
        if dependency.element.is_some() {
            continue;
        }
        let Placement::Group(group) = placement(entries, from) else {
            continue;
        };
        let Some(list) = architecture.externals.get(group) else {
            continue;
        };
        let package = dependency.package.as_str();
        if let Some(listed) = list.iter().find(|listed| same_package(listed, package)) {
            listed_and_declared.insert((group, listed));
            continue;
        }
        unlisted
            .entry((from.clone(), package))
            .or_insert_with(|| ExternalViolation {
                from: dependency.from.clone(),
                group: group.to_string(),
                package: package.to_string(),
                evidence: Vec::new(),
            })
            .evidence
            .push(Evidence::of(dependency));
    }
    let unused = architecture
        .externals
        .iter()
        .flat_map(|(group, list)| {
            list.iter()
                .filter(|package| {
                    !listed_and_declared.contains(&(group.as_str(), package.as_str()))
                })
                .map(|package| MappingProblem::UnusedExternal {
                    group: group.clone(),
                    package: package.clone(),
                })
        })
        .collect();
    (unlisted.into_values().collect(), unused)
}

/// Whether two package names are one, with `-` and `_` taken as the same
/// character, as crates.io takes them.
fn same_package(a: &str, b: &str) -> bool {
    let fold = |c: char| if c == '_' { '-' } else { c };
    a.chars().map(fold).eq(b.chars().map(fold))
}

/// `layers` and `groups` name the same groups, each once.
fn check_layers(architecture: &Architecture) -> Result<()> {
    let problem = |group: &str, problem| Error::LayerGroup {
        architecture: architecture.name.clone(),
        group: group.to_string(),
        problem,
    };
    let mut layered = BTreeSet::new();
    for group in architecture.layers.iter().flat_map(|layer| &layer.0) {
        if !architecture.groups.contains_key(group) {
            return Err(problem(group, LayerProblem::Undeclared));
        }
        if !layered.insert(group.as_str()) {
            return Err(problem(group, LayerProblem::Repeated));
        }
    }
    match architecture
        .groups
        .keys()
        .find(|group| !layered.contains(group.as_str()))
    {
        Some(group) => Err(problem(group, LayerProblem::Unlayered)),
        None => Ok(()),
    }
}

/// `externals` lists packages for groups the architecture declares, and
/// only where the members are packages.
fn check_externals(architecture: &Architecture) -> Result<()> {
    if let Some(within) = &architecture.within
        && !architecture.externals.is_empty()
    {
        return Err(Error::ExternalsWithin {
            architecture: architecture.name.clone(),
            within: within.clone(),
        });
    }
    if let Some(group) = architecture
        .externals
        .keys()
        .find(|group| !architecture.groups.contains_key(*group))
    {
        return Err(Error::ExternalsUnknownGroup {
            architecture: architecture.name.clone(),
            group: group.clone(),
        });
    }
    Ok(())
}

/// Each group's layer, top first, in a validated architecture.
fn layer_index(architecture: &Architecture) -> BTreeMap<&str, usize> {
    architecture
        .layers
        .iter()
        .enumerate()
        .flat_map(|(index, layer)| layer.0.iter().map(move |group| (group.as_str(), index)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn id(s: &str) -> Id {
        s.split('.').map(str::to_string).collect()
    }

    fn element(s: &str, kind: ElementKind) -> Element {
        Element {
            id: id(s),
            kind,
            title: s.to_string(),
            description: None,
            technology: None,
            path: None,
            tags: vec![],
        }
    }

    fn calls(source: &str, target: &str) -> Relation {
        Relation {
            source: id(source),
            target: id(target),
            kind: RelationKind::Calls,
            items: vec!["f".into()],
            technology: None,
        }
    }

    /// One crate, `app`, with a module per name; the crate is a
    /// `Container` and the rest are `Component`s.
    fn crate_with(modules: &[&str], relations: Vec<Relation>) -> Model {
        let mut elements = vec![element("app", ElementKind::Container)];
        elements.extend(
            modules
                .iter()
                .map(|m| element(&format!("app.{m}"), ElementKind::Component)),
        );
        Model {
            elements,
            relations,
            ..Default::default()
        }
    }

    fn config(text: &str) -> ConformConfig {
        let config: Config = text.parse().unwrap();
        config.conform.expect("a [conform] table")
    }

    /// `app`'s modules in three layers: `top` (app.top), `mid` (app.mid),
    /// `low` (app.low), with `extra` appended to the architecture table.
    fn layered(extra: &str) -> ConformConfig {
        config(&format!(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = ["top", "mid", "low"]
{extra}
[conform.architecture.groups]
top = ["app.top"]
mid = ["app.mid"]
low = ["app.low"]
"#
        ))
    }

    fn run(model: &Model, config: &ConformConfig) -> ArchitectureReport {
        let mut report = conform(model, config).unwrap();
        assert_eq!(report.architectures.len(), 1, "{report:?}");
        report.architectures.remove(0)
    }

    fn error(model: &Model, config: &ConformConfig) -> Error {
        match conform(model, config) {
            Err(e) => e,
            Ok(report) => panic!("expected a config error, got {report:?}"),
        }
    }

    #[test]
    fn an_edge_down_a_layer_conforms() {
        let model = crate_with(&["top", "mid", "low"], vec![calls("app.top", "app.low")]);
        assert_eq!(run(&model, &layered("")).violations, vec![]);
    }

    #[test]
    fn an_edge_up_a_layer_is_a_violation_naming_its_ends_groups_and_relation() {
        let model = crate_with(&["top", "mid", "low"], vec![calls("app.low", "app.mid")]);
        assert_eq!(
            run(&model, &layered("")).violations,
            vec![Violation {
                rule: Rule::Layers(Breach::Upward),
                from: id("app.low"),
                to: id("app.mid"),
                from_group: "low".into(),
                to_group: "mid".into(),
                evidence: vec![Evidence::Relation {
                    kind: RelationKind::Calls,
                    items: vec!["f".into()],
                }],
            }]
        );
    }

    #[test]
    fn an_edge_between_groups_sharing_a_layer_is_a_violation() {
        let model = crate_with(&["a", "b"], vec![calls("app.a", "app.b")]);
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = [["a", "b"]]
groups = { a = ["app.a"], b = ["app.b"] }
"#,
        );
        let rules: Vec<Rule> = run(&model, &config)
            .violations
            .iter()
            .map(|v| v.rule)
            .collect();
        assert_eq!(rules, [Rule::Layers(Breach::SameLayer)]);
    }

    #[test]
    fn an_edge_within_a_group_conforms() {
        let model = crate_with(
            &["top", "mid", "low", "low2"],
            vec![calls("app.low", "app.low2")],
        );
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = ["top", "mid", "low"]
groups = { top = ["app.top"], mid = ["app.mid"], low = ["app.low", "app.low2"] }
"#,
        );
        assert_eq!(run(&model, &config).violations, vec![]);
    }

    #[test]
    fn a_module_under_a_member_is_in_its_group() {
        let model = crate_with(
            &["top", "mid", "low", "low.deep"],
            vec![calls("app.low.deep", "app.top")],
        );
        let groups: Vec<_> = run(&model, &layered(""))
            .violations
            .iter()
            .map(|v| (v.from_group.clone(), v.to_group.clone()))
            .collect();
        assert_eq!(groups, [("low".to_string(), "top".to_string())]);
    }

    #[test]
    fn a_member_does_not_hold_a_sibling_that_shares_its_name_as_a_prefix() {
        // `app.lowx` is not under `app.low`: were it, the edge would sit
        // inside `low` and pass.
        let model = crate_with(
            &["top", "mid", "low", "lowx"],
            vec![calls("app.low", "app.lowx")],
        );
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = ["top", "mid", "low"]
groups = { top = ["app.top", "app.lowx"], mid = ["app.mid"], low = ["app.low"] }
"#,
        );
        let groups: Vec<_> = run(&model, &config)
            .violations
            .iter()
            .map(|v| v.to_group.clone())
            .collect();
        assert_eq!(groups, ["top"]);
    }

    #[test]
    fn with_within_a_child_in_no_group_is_unplaced() {
        let model = crate_with(&["top", "mid", "low", "new"], vec![]);
        assert_eq!(
            run(&model, &layered("")).mapping,
            vec![MappingProblem::Unplaced {
                id: id("app.new"),
                kind: ElementKind::Component,
            }]
        );
    }

    #[test]
    fn with_within_another_crate_is_outside_the_scope() {
        let mut model = crate_with(&["top", "mid", "low"], vec![]);
        model.elements.extend([
            element("other", ElementKind::Container),
            element("other.inner", ElementKind::Component),
        ]);
        assert_eq!(run(&model, &layered("")).mapping, vec![]);
    }

    #[test]
    fn without_within_a_crate_in_no_group_is_unplaced() {
        let model = Model {
            elements: vec![
                element("a", ElementKind::Container),
                element("b", ElementKind::Container),
                element("b.inner", ElementKind::Component),
            ],
            ..Default::default()
        };
        let config = config(
            r#"
[[conform.architecture]]
name = "crates"
layers = ["a"]
groups = { a = ["a"] }
"#,
        );
        assert_eq!(
            run(&model, &config).mapping,
            vec![MappingProblem::Unplaced {
                id: id("b"),
                kind: ElementKind::Container,
            }]
        );
    }

    #[test]
    fn without_within_the_crates_are_the_members() {
        let model = Model {
            elements: vec![
                element("a", ElementKind::Container),
                element("a.m", ElementKind::Component),
                element("b", ElementKind::Container),
            ],
            relations: vec![calls("b", "a.m")],
            ..Default::default()
        };
        let config = config(
            r#"
[[conform.architecture]]
name = "crates"
layers = ["a", "b"]
groups = { a = ["a"], b = ["b"] }
"#,
        );
        let pairs: Vec<_> = run(&model, &config)
            .violations
            .iter()
            .map(|v| (v.from_group.clone(), v.to_group.clone()))
            .collect();
        assert_eq!(pairs, [("b".to_string(), "a".to_string())]);
    }

    #[test]
    fn a_tests_element_needs_no_group() {
        let mut model = crate_with(&["top", "mid", "low"], vec![]);
        model
            .elements
            .push(element("app.tests", ElementKind::Tests));
        assert_eq!(run(&model, &layered("")).mapping, vec![]);
    }

    #[test]
    fn an_examples_element_needs_no_group() {
        let mut model = crate_with(&["top", "mid", "low"], vec![]);
        model
            .elements
            .push(element("app.examples", ElementKind::Examples));
        assert_eq!(run(&model, &layered("")).mapping, vec![]);
    }

    #[test]
    fn a_relation_from_a_tests_element_is_never_a_violation() {
        // Over crates, `app.tests` sits under a placed crate: without the
        // scope check its call up into `other` would break `layers`.
        let model = Model {
            elements: vec![
                element("app", ElementKind::Container),
                element("app.tests", ElementKind::Tests),
                element("other", ElementKind::Container),
            ],
            relations: vec![calls("app.tests", "other")],
            ..Default::default()
        };
        let config = config(
            r#"
[[conform.architecture]]
name = "crates"
layers = ["top", "low"]
groups = { top = ["other"], low = ["app"] }
"#,
        );
        assert_eq!(run(&model, &config).violations, vec![]);
    }

    #[test]
    fn an_edge_to_an_external_is_never_checked() {
        let mut model = crate_with(&["top", "mid", "low"], vec![calls("app.low", "cargo")]);
        model
            .elements
            .push(element("cargo", ElementKind::External("process".into())));
        let config = config(
            r#"
[[conform.architecture]]
name = "crates"
layers = ["app"]
groups = { app = ["app"] }
"#,
        );
        assert!(run(&model, &config).conforms());
    }

    #[test]
    fn the_children_of_an_unplaced_member_are_not_reported_again() {
        let model = crate_with(&["top", "mid", "low", "new", "new.child"], vec![]);
        let unplaced: Vec<_> = run(&model, &layered(""))
            .mapping
            .into_iter()
            .map(|problem| match problem {
                MappingProblem::Unplaced { id, .. } => id,
                other => panic!("expected Unplaced, got {other:?}"),
            })
            .collect();
        assert_eq!(unplaced, [id("app.new")]);
    }

    #[test]
    fn a_group_entry_that_names_no_element_is_a_mapping_problem() {
        let model = crate_with(&["top", "mid"], vec![]);
        assert_eq!(
            run(&model, &layered("")).mapping,
            vec![MappingProblem::NamesNothing {
                group: Some("low".into()),
                entry: "app.low".into(),
            }]
        );
    }

    #[test]
    fn an_exempt_entry_that_names_no_element_is_a_mapping_problem() {
        let model = crate_with(&["top", "mid", "low"], vec![]);
        assert_eq!(
            run(&model, &layered(r#"exempt = ["app.gone"]"#)).mapping,
            vec![MappingProblem::NamesNothing {
                group: None,
                entry: "app.gone".into(),
            }]
        );
    }

    #[test]
    fn an_edge_from_an_exempt_member_is_not_checked() {
        let model = crate_with(
            &["top", "mid", "low", "util"],
            vec![calls("app.util", "app.top")],
        );
        assert!(run(&model, &layered(r#"exempt = ["app.util"]"#)).conforms());
    }

    #[test]
    fn an_edge_to_an_exempt_member_is_not_checked() {
        let model = crate_with(
            &["top", "mid", "low", "util"],
            vec![calls("app.low", "app.util")],
        );
        // Without the exemption `util` would be unplaced, not a layer
        // violation; this pins that the exemption places it.
        assert!(run(&model, &layered(r#"exempt = ["app.util"]"#)).conforms());
    }

    #[test]
    fn a_member_written_as_likec4_spells_it_resolves() {
        let model = Model {
            elements: vec![
                element("my-crate", ElementKind::Container),
                element("my-crate.m", ElementKind::Component),
            ],
            ..Default::default()
        };
        let config = config(
            r#"
[[conform.architecture]]
name = "crates"
layers = ["one"]
groups = { one = ["my_crate"] }
"#,
        );
        assert!(run(&model, &config).conforms());
    }

    #[test]
    fn a_member_written_with_a_hyphen_resolves_against_the_models_spelling() {
        let model = Model {
            elements: vec![element("my_crate", ElementKind::Container)],
            ..Default::default()
        };
        let config = config(
            r#"
[[conform.architecture]]
name = "crates"
layers = ["one"]
groups = { one = ["my-crate"] }
"#,
        );
        assert!(run(&model, &config).conforms());
    }

    #[test]
    fn without_within_an_entry_naming_a_missing_crate_names_nothing() {
        let model = Model {
            elements: vec![element("a", ElementKind::Container)],
            ..Default::default()
        };
        let config = config(
            r#"
[[conform.architecture]]
name = "crates"
layers = ["a"]
groups = { a = ["a", "gone"] }
"#,
        );
        assert_eq!(
            run(&model, &config).mapping,
            vec![MappingProblem::NamesNothing {
                group: Some("a".into()),
                entry: "gone".into(),
            }]
        );
    }

    #[test]
    fn an_id_in_two_groups_is_a_config_error_naming_both() {
        let model = crate_with(&["top", "mid", "low"], vec![]);
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = ["top", "low"]
groups = { top = ["app.top", "app.mid"], low = ["app.low", "app.mid"] }
"#,
        );
        assert!(matches!(
            error(&model, &config),
            Error::OverlappingMembers { first_group, first, second_group, second, .. }
                if (first_group.as_str(), first.as_str(), second_group.as_str(), second.as_str())
                    == ("low", "app.mid", "top", "app.mid")
        ));
    }

    #[test]
    fn an_id_over_another_groups_member_is_a_config_error_naming_both() {
        let model = crate_with(&["top", "mid", "low", "low.deep"], vec![]);
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = ["a", "b"]
groups = { a = ["app.low.deep"], b = ["app.low"] }
"#,
        );
        assert!(matches!(
            error(&model, &config),
            Error::OverlappingMembers { first, second, .. }
                if (first.as_str(), second.as_str()) == ("app.low.deep", "app.low")
        ));
    }

    #[test]
    fn a_group_entry_below_a_member_is_a_config_error() {
        let model = crate_with(&["top", "mid", "low", "low.deep"], vec![]);
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = ["top", "mid", "low"]
groups = { top = ["app.top"], mid = ["app.mid"], low = ["app.low.deep"] }
"#,
        );
        assert!(matches!(
            error(&model, &config),
            Error::MemberOutOfScope { id, .. } if id == "app.low.deep"
        ));
    }

    #[test]
    fn an_id_under_another_groups_member_is_a_config_error() {
        let model = crate_with(&["top", "mid", "low", "low.deep"], vec![]);
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = ["top", "mid", "low"]
groups = { top = ["app.top", "app.low.deep"], mid = ["app.mid"], low = ["app.low"] }
"#,
        );
        assert!(matches!(
            error(&model, &config),
            Error::OverlappingMembers { first, second, .. }
                if (first.as_str(), second.as_str()) == ("app.low", "app.low.deep")
        ));
    }

    #[test]
    fn an_exempt_id_in_a_group_is_a_config_error_naming_exempt() {
        let model = crate_with(&["top", "mid", "low"], vec![]);
        assert!(matches!(
            error(&model, &layered(r#"exempt = ["app.low"]"#)),
            Error::OverlappingMembers { second_group, .. } if second_group == "exempt"
        ));
    }

    #[test]
    fn a_group_entry_outside_within_is_a_config_error() {
        let mut model = crate_with(&["top", "mid", "low"], vec![]);
        model
            .elements
            .push(element("other", ElementKind::Container));
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = ["top"]
groups = { top = ["app.top", "app.mid", "app.low", "other"] }
"#,
        );
        assert!(matches!(
            error(&model, &config),
            Error::MemberOutOfScope { group, id, scope, .. }
                if (group.as_str(), id.as_str(), scope.as_str()) == ("top", "other", "the children of app")
        ));
    }

    #[test]
    fn within_itself_is_outside_its_scope() {
        let model = crate_with(&["top", "mid", "low"], vec![]);
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = ["all"]
groups = { all = ["app"] }
"#,
        );
        assert!(matches!(
            error(&model, &config),
            Error::MemberOutOfScope { id, .. } if id == "app"
        ));
    }

    #[test]
    fn a_tests_element_in_a_group_is_a_config_error() {
        let mut model = crate_with(&["top", "mid", "low"], vec![]);
        model
            .elements
            .push(element("app.tests", ElementKind::Tests));
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = ["top", "mid", "low"]
groups = { top = ["app.top", "app.tests"], mid = ["app.mid"], low = ["app.low"] }
"#,
        );
        assert!(matches!(
            error(&model, &config),
            Error::MemberOutOfScope { id, .. } if id == "app.tests"
        ));
    }

    #[test]
    fn a_within_that_names_no_element_is_a_config_error() {
        let model = crate_with(&["top"], vec![]);
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "nope"
layers = ["top"]
groups = { top = ["nope.top"] }
"#,
        );
        assert!(matches!(
            error(&model, &config),
            Error::UnknownWithin { within, .. } if within == "nope"
        ));
    }

    fn layer_problem(layers: &str, groups: &str) -> (String, LayerProblem) {
        let model = crate_with(&["a", "b"], vec![]);
        let config = config(&format!(
            "[[conform.architecture]]\nname = \"app\"\nwithin = \"app\"\nlayers = {layers}\ngroups = {groups}\n"
        ));
        match error(&model, &config) {
            Error::LayerGroup { group, problem, .. } => (group, problem),
            other => panic!("expected LayerGroup, got {other:?}"),
        }
    }

    #[test]
    fn a_layer_naming_an_undeclared_group_is_a_config_error() {
        assert_eq!(
            layer_problem(r#"["a", "c"]"#, r#"{ a = ["app.a"] }"#),
            ("c".to_string(), LayerProblem::Undeclared)
        );
    }

    #[test]
    fn a_group_in_no_layer_is_a_config_error() {
        assert_eq!(
            layer_problem(r#"["a"]"#, r#"{ a = ["app.a"], b = ["app.b"] }"#),
            ("b".to_string(), LayerProblem::Unlayered)
        );
    }

    #[test]
    fn a_group_in_two_layers_is_a_config_error() {
        assert_eq!(
            layer_problem(
                r#"["a", ["b", "a"]]"#,
                r#"{ a = ["app.a"], b = ["app.b"] }"#
            ),
            ("a".to_string(), LayerProblem::Repeated)
        );
    }

    #[test]
    fn two_architectures_with_one_name_are_a_config_error() {
        let model = crate_with(&["top", "mid", "low"], vec![]);
        let mut config = layered("");
        config.architecture.push(config.architecture[0].clone());
        assert!(matches!(
            error(&model, &config),
            Error::DuplicateArchitecture { name } if name == "app"
        ));
    }

    /// Crates `top`, `low`, and `base`, each with a module `m`.
    fn three_crates(relations: Vec<Relation>, dependencies: Vec<Dependency>) -> Model {
        let mut elements = Vec::new();
        for name in ["top", "low", "base"] {
            elements.push(element(name, ElementKind::Container));
            elements.push(element(&format!("{name}.m"), ElementKind::Component));
        }
        Model {
            elements,
            relations,
            dependencies,
            ..Default::default()
        }
    }

    /// The three crates in three layers, top first, with `extra` appended
    /// to the architecture table.
    fn crate_layers(extra: &str) -> ConformConfig {
        config(&format!(
            r#"
[[conform.architecture]]
name = "crates"
layers = ["top", "low", "base"]
groups = {{ top = ["top"], low = ["low"], base = ["base"] }}
{extra}
"#
        ))
    }

    fn on_crate(from: &str, to: &str, table: DependencyTable) -> Dependency {
        Dependency {
            from: id(from),
            package: format!("{to}-pkg"),
            element: Some(id(to)),
            table,
            platform: None,
        }
    }

    fn on_external(from: &str, package: &str, table: DependencyTable) -> Dependency {
        Dependency {
            from: id(from),
            package: package.into(),
            element: None,
            table,
            platform: None,
        }
    }

    fn manifest(package: &str, table: DependencyTable) -> Evidence {
        Evidence::Manifest {
            table,
            package: package.into(),
            platform: None,
        }
    }

    #[test]
    fn a_declared_dependency_up_a_layer_no_relation_backs_is_a_violation() {
        let model = three_crates(
            vec![],
            vec![on_crate("low", "top", DependencyTable::Normal)],
        );
        assert_eq!(
            run(&model, &crate_layers("")).violations,
            vec![Violation {
                rule: Rule::Layers(Breach::Upward),
                from: id("low"),
                to: id("top"),
                from_group: "low".into(),
                to_group: "top".into(),
                evidence: vec![manifest("top-pkg", DependencyTable::Normal)],
            }]
        );
    }

    #[test]
    fn manifest_evidence_keeps_the_entrys_platform() {
        let mut dependency = on_crate("low", "top", DependencyTable::Normal);
        dependency.platform = Some("cfg(windows)".into());
        let model = three_crates(vec![], vec![dependency]);
        let evidence: Vec<_> = run(&model, &crate_layers(""))
            .violations
            .into_iter()
            .flat_map(|v| v.evidence)
            .collect();
        assert_eq!(
            evidence,
            [Evidence::Manifest {
                table: DependencyTable::Normal,
                package: "top-pkg".into(),
                platform: Some("cfg(windows)".into()),
            }]
        );
    }

    #[test]
    fn a_declaration_is_evidence_on_every_relation_between_its_crates() {
        let model = three_crates(
            vec![calls("low.m", "top.m"), calls("low.m", "top")],
            vec![on_crate("low", "top", DependencyTable::Normal)],
        );
        let last: Vec<_> = run(&model, &crate_layers(""))
            .violations
            .into_iter()
            .map(|v| v.evidence.last().cloned())
            .collect();
        assert_eq!(
            last,
            [
                Some(manifest("top-pkg", DependencyTable::Normal)),
                Some(manifest("top-pkg", DependencyTable::Normal))
            ]
        );
    }

    #[test]
    fn violations_are_ordered_by_their_ends_whether_a_relation_or_a_declaration_made_them() {
        let model = three_crates(
            vec![calls("low.m", "top.m")],
            vec![on_crate("base", "top", DependencyTable::Normal)],
        );
        let ends: Vec<_> = run(&model, &crate_layers(""))
            .violations
            .into_iter()
            .map(|v| (v.from, v.to))
            .collect();
        assert_eq!(ends, [(id("base"), id("top")), (id("low.m"), id("top.m"))]);
    }

    #[test]
    fn a_declared_dependency_down_a_layer_conforms() {
        let model = three_crates(
            vec![],
            vec![on_crate("top", "base", DependencyTable::Build)],
        );
        assert!(run(&model, &crate_layers("")).conforms());
    }

    #[test]
    fn a_relation_and_a_declaration_between_the_same_crates_are_one_violation() {
        let model = three_crates(
            vec![calls("low.m", "top.m")],
            vec![on_crate("low", "top", DependencyTable::Normal)],
        );
        let evidence: Vec<_> = run(&model, &crate_layers(""))
            .violations
            .into_iter()
            .map(|v| v.evidence)
            .collect();
        assert_eq!(
            evidence,
            [vec![
                Evidence::Relation {
                    kind: RelationKind::Calls,
                    items: vec!["f".into()],
                },
                manifest("top-pkg", DependencyTable::Normal),
            ]]
        );
    }

    #[test]
    fn a_declaration_in_two_tables_is_two_pieces_of_evidence_on_one_violation() {
        let model = three_crates(
            vec![],
            vec![
                on_crate("low", "top", DependencyTable::Normal),
                on_crate("low", "top", DependencyTable::Build),
            ],
        );
        let evidence: Vec<_> = run(&model, &crate_layers(""))
            .violations
            .into_iter()
            .map(|v| v.evidence)
            .collect();
        assert_eq!(
            evidence,
            [vec![
                manifest("top-pkg", DependencyTable::Normal),
                manifest("top-pkg", DependencyTable::Build),
            ]]
        );
    }

    #[test]
    fn a_declaration_on_another_crate_pair_is_not_evidence_for_a_relation() {
        let model = three_crates(
            vec![calls("low.m", "top.m")],
            vec![on_crate("base", "top", DependencyTable::Normal)],
        );
        let pairs: BTreeSet<_> = run(&model, &crate_layers(""))
            .violations
            .into_iter()
            .map(|v| (v.from, v.to, v.evidence.len()))
            .collect();
        assert_eq!(
            pairs,
            BTreeSet::from([(id("base"), id("top"), 1), (id("low.m"), id("top.m"), 1)])
        );
    }

    #[test]
    fn an_exception_for_the_relation_also_covers_its_crates_declaration() {
        let model = three_crates(
            vec![calls("low.m", "top.m")],
            vec![on_crate("low", "top", DependencyTable::Normal)],
        );
        let mut config = crate_layers("");
        config.allow = self::config(
            "[[conform.allow]]\narchitecture = \"crates\"\nfrom = \"low.m\"\nto = \"top\"\nreason = \"r\"\n",
        )
        .allow;
        assert!(run(&model, &config).conforms());
    }

    #[test]
    fn a_relation_does_not_back_a_build_dependency() {
        // The survey reads no build script, so no relation needs a
        // `[build-dependencies]` entry, and an exception for one must not
        // excuse it.
        let model = three_crates(
            vec![calls("low.m", "top.m")],
            vec![
                on_crate("low", "top", DependencyTable::Normal),
                on_crate("low", "top", DependencyTable::Build),
            ],
        );
        let mut config = crate_layers("");
        config.allow = self::config(
            "[[conform.allow]]\narchitecture = \"crates\"\nfrom = \"low.m\"\nto = \"top\"\nreason = \"r\"\n",
        )
        .allow;
        let found: Vec<_> = run(&model, &config)
            .violations
            .into_iter()
            .map(|v| (v.from, v.evidence))
            .collect();
        assert_eq!(
            found,
            [(id("low"), vec![manifest("top-pkg", DependencyTable::Build)])]
        );
    }

    #[test]
    fn a_declaration_from_an_exempt_crate_is_not_checked() {
        let model = three_crates(
            vec![],
            vec![on_crate("base", "top", DependencyTable::Normal)],
        );
        let config = config(
            r#"
[[conform.architecture]]
name = "crates"
layers = ["top", "low"]
groups = { top = ["top"], low = ["low"] }
exempt = ["base"]
"#,
        );
        assert!(run(&model, &config).conforms());
    }

    #[test]
    fn an_external_package_on_the_groups_list_conforms() {
        let model = three_crates(
            vec![],
            vec![on_external("base", "thiserror", DependencyTable::Normal)],
        );
        assert!(
            run(
                &model,
                &crate_layers(r#"externals = { base = ["thiserror"] }"#)
            )
            .conforms()
        );
    }

    #[test]
    fn a_listed_package_matches_a_declaration_spelled_with_the_other_separator() {
        let model = three_crates(
            vec![],
            vec![on_external(
                "base",
                "pulldown-cmark",
                DependencyTable::Normal,
            )],
        );
        let report = run(
            &model,
            &crate_layers(r#"externals = { base = ["pulldown_cmark"] }"#),
        );
        assert_eq!((report.externals, report.mapping), (vec![], vec![]));
    }

    #[test]
    fn an_external_package_off_the_groups_list_is_a_violation_naming_it() {
        let model = three_crates(
            vec![],
            vec![on_external("base", "tokio", DependencyTable::Normal)],
        );
        assert_eq!(
            run(
                &model,
                &crate_layers(r#"externals = { base = ["thiserror"] }"#)
            )
            .externals,
            vec![ExternalViolation {
                from: id("base"),
                group: "base".into(),
                package: "tokio".into(),
                evidence: vec![manifest("tokio", DependencyTable::Normal)],
            }]
        );
    }

    #[test]
    fn an_empty_list_allows_no_external_package() {
        let model = three_crates(
            vec![],
            vec![on_external("base", "thiserror", DependencyTable::Build)],
        );
        let packages: Vec<_> = run(&model, &crate_layers("externals = { base = [] }"))
            .externals
            .into_iter()
            .map(|v| v.package)
            .collect();
        assert_eq!(packages, ["thiserror"]);
    }

    #[test]
    fn a_group_with_no_list_is_not_checked_for_external_packages() {
        let model = three_crates(
            vec![],
            vec![on_external("top", "tokio", DependencyTable::Normal)],
        );
        assert!(run(&model, &crate_layers("externals = { base = [] }")).conforms());
    }

    #[test]
    fn a_surveyed_crate_is_not_an_external_package() {
        let model = three_crates(
            vec![],
            vec![on_crate("top", "base", DependencyTable::Normal)],
        );
        assert!(run(&model, &crate_layers("externals = { top = [] }")).conforms());
    }

    #[test]
    fn an_external_package_in_two_tables_is_one_violation() {
        let model = three_crates(
            vec![],
            vec![
                on_external("base", "tokio", DependencyTable::Normal),
                on_external("base", "tokio", DependencyTable::Build),
            ],
        );
        let evidence: Vec<_> = run(&model, &crate_layers("externals = { base = [] }"))
            .externals
            .into_iter()
            .map(|v| v.evidence.len())
            .collect();
        assert_eq!(evidence, [2]);
    }

    #[test]
    fn a_listed_package_no_member_declares_is_a_mapping_problem() {
        let model = three_crates(vec![], vec![]);
        assert_eq!(
            run(
                &model,
                &crate_layers(r#"externals = { base = ["thiserror"] }"#)
            )
            .mapping,
            vec![MappingProblem::UnusedExternal {
                group: "base".into(),
                package: "thiserror".into(),
            }]
        );
    }

    #[test]
    fn a_listed_package_another_group_declares_is_still_unused() {
        let model = three_crates(
            vec![],
            vec![on_external("top", "thiserror", DependencyTable::Normal)],
        );
        let report = run(
            &model,
            &crate_layers(r#"externals = { base = ["thiserror"], top = ["thiserror"] }"#),
        );
        assert_eq!(
            report.mapping,
            vec![MappingProblem::UnusedExternal {
                group: "base".into(),
                package: "thiserror".into(),
            }]
        );
    }

    #[test]
    fn a_package_listed_twice_and_unused_is_reported_once() {
        let model = three_crates(vec![], vec![]);
        let report = run(
            &model,
            &crate_layers(r#"externals = { base = ["serde", "serde"] }"#),
        );
        assert_eq!(report.mapping.len(), 1, "{report:?}");
    }

    #[test]
    fn a_report_with_only_an_external_violation_does_not_conform() {
        let model = three_crates(
            vec![],
            vec![on_external("base", "tokio", DependencyTable::Normal)],
        );
        assert!(!run(&model, &crate_layers("externals = { base = [] }")).conforms());
    }

    #[test]
    fn an_externals_list_under_within_is_a_config_error() {
        let model = crate_with(&["top", "mid", "low"], vec![]);
        let config = config(
            r#"
[[conform.architecture]]
name = "app"
within = "app"
layers = ["top", "mid", "low"]
groups = { top = ["app.top"], mid = ["app.mid"], low = ["app.low"] }
externals = { low = [] }
"#,
        );
        assert!(matches!(
            error(&model, &config),
            Error::ExternalsWithin { architecture, within }
                if (architecture.as_str(), within.as_str()) == ("app", "app")
        ));
    }

    #[test]
    fn an_externals_list_for_an_undeclared_group_is_a_config_error() {
        let model = Model {
            elements: vec![element("a", ElementKind::Container)],
            ..Default::default()
        };
        let config = config(
            r#"
[[conform.architecture]]
name = "crates"
layers = ["a"]
groups = { a = ["a"] }
externals = { b = [] }
"#,
        );
        assert!(matches!(
            error(&model, &config),
            Error::ExternalsUnknownGroup { architecture, group }
                if (architecture.as_str(), group.as_str()) == ("crates", "b")
        ));
    }

    const ALLOW_LOW_TO_MID: &str = r#"
[[conform.allow]]
architecture = "app"
from = "app.low"
to = "app.mid"
reason = "the v1 path"
"#;

    fn with_allow(allow: &str) -> ConformConfig {
        let mut config = layered("");
        config.allow = self::config(&format!("[conform]\n{allow}")).allow;
        config
    }

    #[test]
    fn an_exception_suppresses_the_violation_it_matches() {
        let model = crate_with(&["top", "mid", "low"], vec![calls("app.low", "app.mid")]);
        assert_eq!(
            run(&model, &with_allow(ALLOW_LOW_TO_MID)).violations,
            vec![]
        );
    }

    #[test]
    fn an_exception_lists_the_edges_it_excused() {
        let model = crate_with(&["top", "mid", "low"], vec![calls("app.low", "app.mid")]);
        let excused: Vec<_> = run(&model, &with_allow(ALLOW_LOW_TO_MID)).exceptions[0]
            .excused
            .iter()
            .map(|v| (v.from.clone(), v.to.clone()))
            .collect();
        assert_eq!(excused, [(id("app.low"), id("app.mid"))]);
    }

    #[test]
    fn an_exception_excuses_only_edges_matching_both_its_ends() {
        let model = crate_with(
            &["top", "mid", "low"],
            vec![calls("app.low", "app.mid"), calls("app.low", "app.top")],
        );
        let left: Vec<_> = run(&model, &with_allow(ALLOW_LOW_TO_MID))
            .violations
            .iter()
            .map(|v| (v.from.clone(), v.to.clone()))
            .collect();
        assert_eq!(left, [(id("app.low"), id("app.top"))]);
    }

    #[test]
    fn an_exception_matches_by_prefix() {
        let model = crate_with(
            &["top", "mid", "mid.inner", "low", "low.deep"],
            vec![calls("app.low.deep", "app.mid.inner")],
        );
        assert!(run(&model, &with_allow(ALLOW_LOW_TO_MID)).conforms());
    }

    #[test]
    fn an_exception_that_excuses_nothing_is_stale_and_fails_the_run() {
        let model = crate_with(&["top", "mid", "low"], vec![]);
        let report = run(&model, &with_allow(ALLOW_LOW_TO_MID));
        assert_eq!(
            (report.exceptions[0].is_stale(), report.conforms()),
            (true, false)
        );
    }

    #[test]
    fn an_exception_with_an_empty_reason_is_a_config_error() {
        let model = crate_with(&["top", "mid", "low"], vec![]);
        let config = with_allow(&ALLOW_LOW_TO_MID.replace("the v1 path", " "));
        assert!(matches!(
            error(&model, &config),
            Error::AllowWithoutReason { from, to, .. } if (from.as_str(), to.as_str()) == ("app.low", "app.mid")
        ));
    }

    #[test]
    fn an_exception_naming_an_undeclared_architecture_is_a_config_error() {
        let model = crate_with(&["top", "mid", "low"], vec![]);
        let config = with_allow(&ALLOW_LOW_TO_MID.replace("\"app\"", "\"service\""));
        assert!(matches!(
            error(&model, &config),
            Error::AllowUnknownArchitecture { architecture, from, to, have }
                if (architecture.as_str(), from.as_str(), to.as_str(), have.as_str())
                    == ("service", "app.low", "app.mid", "app")
        ));
    }

    #[test]
    fn an_exception_excuses_only_its_own_architectures_violations() {
        let model = crate_with(&["top", "mid", "low"], vec![calls("app.low", "app.mid")]);
        let mut config = with_allow(ALLOW_LOW_TO_MID);
        let mut second = config.architecture[0].clone();
        second.name = "again".into();
        config.architecture.push(second);
        let report = conform(&model, &config).unwrap();
        let counts: Vec<_> = report
            .architectures
            .iter()
            .map(|a| (a.name.as_str(), a.violations.len()))
            .collect();
        assert_eq!(counts, [("app", 0), ("again", 1)]);
    }

    #[test]
    fn a_report_with_only_a_mapping_problem_does_not_conform() {
        let model = crate_with(&["top", "mid", "low", "new"], vec![]);
        let report = conform(&model, &layered("")).unwrap();
        assert!(!report.conforms(), "{report:?}");
    }

    #[test]
    fn a_report_with_nothing_wrong_conforms() {
        let model = crate_with(&["top", "mid", "low"], vec![calls("app.top", "app.mid")]);
        let report = conform(&model, &layered("")).unwrap();
        assert!(report.conforms(), "{report:?}");
    }

    fn layers_error(layers: &str) -> String {
        format!("[[conform.architecture]]\nname = \"a\"\nlayers = {layers}\ngroups = {{}}\n")
            .parse::<Config>()
            .map(|config| panic!("expected a parse error, got {config:?}"))
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn a_layer_that_is_neither_a_name_nor_a_list_of_them_does_not_parse() {
        let err = layers_error("[1]");
        assert!(err.contains("an integer"), "{err}");
    }

    #[test]
    fn a_shared_layer_with_a_name_that_is_not_a_string_does_not_parse() {
        let err = layers_error(r#"[["a", 1]]"#);
        assert!(err.contains("an integer"), "{err}");
    }

    #[test]
    fn an_empty_shared_layer_does_not_parse() {
        let err = layers_error("[[]]");
        assert!(err.contains("at least one group"), "{err}");
    }

    #[test]
    fn each_layer_problem_has_its_own_message() {
        let messages: BTreeSet<String> = [
            LayerProblem::Undeclared,
            LayerProblem::Unlayered,
            LayerProblem::Repeated,
        ]
        .iter()
        .map(|problem| problem.to_string())
        .filter(|message| !message.is_empty())
        .collect();
        assert_eq!(messages.len(), 3, "{messages:?}");
    }

    fn related(kind: RelationKind, source: &str, target: &str) -> Relation {
        Relation {
            kind,
            ..calls(source, target)
        }
    }

    /// The cycle report of `model` under `text`, a `[conform]` table.
    fn cycle_run(model: &Model, text: &str) -> Option<CycleReport> {
        conform(model, &config(&format!("[conform]\n{text}")))
            .unwrap()
            .cycles
    }

    fn cycle_members(model: &Model) -> Vec<Vec<Id>> {
        cycle_run(model, "")
            .unwrap()
            .found
            .into_iter()
            .map(|c| c.members)
            .collect()
    }

    /// `app.a` and `app.b`, which call each other.
    fn a_and_b_in_a_cycle() -> Model {
        crate_with(
            &["a", "b"],
            vec![calls("app.a", "app.b"), calls("app.b", "app.a")],
        )
    }

    /// A `[[conform.cycle_allow]]` entry naming `members`, with `reason`.
    fn cycle_allow(members: &[&str], reason: &str) -> String {
        let members: Vec<String> = members.iter().map(|m| format!("\"{m}\"")).collect();
        format!(
            "[[conform.cycle_allow]]\nmembers = [{}]\nreason = \"{reason}\"\n",
            members.join(", ")
        )
    }

    #[test]
    fn two_modules_that_call_each_other_are_a_cycle() {
        let model = a_and_b_in_a_cycle();
        assert_eq!(cycle_members(&model), [vec![id("app.a"), id("app.b")]]);
    }

    #[test]
    fn three_modules_that_reach_one_another_are_one_cycle() {
        let model = crate_with(
            &["a", "b", "c", "d"],
            vec![
                calls("app.a", "app.b"),
                calls("app.b", "app.c"),
                calls("app.c", "app.a"),
                calls("app.c", "app.d"),
            ],
        );
        assert_eq!(
            cycle_members(&model),
            [vec![id("app.a"), id("app.b"), id("app.c")]]
        );
    }

    #[test]
    fn two_separate_cycles_are_two_findings_in_member_order() {
        let model = crate_with(
            &["a", "b", "c", "d"],
            vec![
                calls("app.d", "app.c"),
                calls("app.c", "app.d"),
                calls("app.a", "app.b"),
                calls("app.b", "app.a"),
            ],
        );
        assert_eq!(
            cycle_members(&model),
            [
                vec![id("app.a"), id("app.b")],
                vec![id("app.c"), id("app.d")]
            ]
        );
    }

    #[test]
    fn a_relation_between_nested_modules_counts_for_their_sibling_ancestors() {
        let model = crate_with(
            &["a", "a.inner", "b"],
            vec![calls("app.a.inner", "app.b"), calls("app.b", "app.a.inner")],
        );
        assert_eq!(cycle_members(&model), [vec![id("app.a"), id("app.b")]]);
    }

    #[test]
    fn a_cycle_lists_every_relation_between_its_members() {
        let model = crate_with(
            &["a", "a.inner", "b"],
            vec![
                calls("app.b", "app.a"),
                calls("app.a.inner", "app.b"),
                calls("app.a", "app.b"),
            ],
        );
        let ends: Vec<_> = cycle_run(&model, "").unwrap().found[0]
            .relations
            .iter()
            .map(|r| (r.source.join("."), r.target.join(".")))
            .collect();
        assert_eq!(
            ends,
            [
                ("app.a".to_string(), "app.b".to_string()),
                ("app.a.inner".to_string(), "app.b".to_string()),
                ("app.b".to_string(), "app.a".to_string())
            ]
        );
    }

    #[test]
    fn a_relation_to_a_module_outside_the_cycle_is_not_listed() {
        let model = crate_with(
            &["a", "b", "c"],
            vec![
                calls("app.a", "app.b"),
                calls("app.b", "app.a"),
                calls("app.a", "app.c"),
            ],
        );
        assert_eq!(cycle_run(&model, "").unwrap().found[0].relations.len(), 2);
    }

    #[test]
    fn implements_and_constructs_close_a_cycle() {
        let model = crate_with(
            &["a", "b"],
            vec![
                related(RelationKind::Implements, "app.a", "app.b"),
                related(RelationKind::Constructs, "app.b", "app.a"),
            ],
        );
        assert_eq!(cycle_members(&model), [vec![id("app.a"), id("app.b")]]);
    }

    #[test]
    fn names_and_uses_relations_do_not_close_a_cycle() {
        let model = crate_with(
            &["a", "b"],
            vec![
                related(RelationKind::NamesType, "app.a", "app.b"),
                related(RelationKind::Uses, "app.b", "app.a"),
            ],
        );
        assert_eq!(cycle_members(&model), Vec::<Vec<Id>>::new());
    }

    #[test]
    fn modules_that_call_one_way_are_no_cycle() {
        let model = crate_with(
            &["a", "b", "c"],
            vec![calls("app.a", "app.b"), calls("app.b", "app.c")],
        );
        assert_eq!(cycle_members(&model), Vec::<Vec<Id>>::new());
    }

    #[test]
    fn a_module_and_its_parent_are_not_siblings() {
        let model = crate_with(
            &["a", "a.inner"],
            vec![calls("app.a", "app.a.inner"), calls("app.a.inner", "app.a")],
        );
        assert_eq!(cycle_members(&model), Vec::<Vec<Id>>::new());
    }

    #[test]
    fn crates_that_reach_each_other_are_not_checked() {
        let mut model = three_crates(
            vec![calls("top.m", "low.m"), calls("low.m", "top.m")],
            vec![],
        );
        model.relations.push(calls("top", "low"));
        assert_eq!(cycle_members(&model), Vec::<Vec<Id>>::new());
    }

    #[test]
    fn a_tests_element_is_never_a_member_of_a_cycle() {
        let mut model = crate_with(
            &["a"],
            vec![calls("app.a", "app.tests"), calls("app.tests", "app.a")],
        );
        model
            .elements
            .push(element("app.tests", ElementKind::Tests));
        assert_eq!(cycle_members(&model), Vec::<Vec<Id>>::new());
    }

    #[test]
    fn modules_under_a_tests_element_are_never_members_of_a_cycle() {
        let mut model = crate_with(
            &[],
            vec![
                calls("app.tests.x", "app.tests.y"),
                calls("app.tests.y", "app.tests.x"),
            ],
        );
        model
            .elements
            .push(element("app.tests", ElementKind::Tests));
        model
            .elements
            .push(element("app.tests.x", ElementKind::Component));
        model
            .elements
            .push(element("app.tests.y", ElementKind::Component));
        assert_eq!(cycle_members(&model), Vec::<Vec<Id>>::new());
    }

    #[test]
    fn a_warned_cycle_does_not_fail_the_run() {
        let model = a_and_b_in_a_cycle();
        assert!(
            conform(&model, &ConformConfig::default())
                .unwrap()
                .conforms()
        );
    }

    #[test]
    fn under_cycles_error_a_cycle_fails_the_run() {
        let model = a_and_b_in_a_cycle();
        assert!(
            !conform(&model, &config("[conform]\ncycles = \"error\"\n"))
                .unwrap()
                .conforms()
        );
    }

    #[test]
    fn under_cycles_off_there_is_no_cycle_report() {
        let model = a_and_b_in_a_cycle();
        assert_eq!(cycle_run(&model, "cycles = \"off\"\n"), None);
    }

    #[test]
    fn a_cycle_allow_naming_the_members_excuses_the_cycle() {
        let model = a_and_b_in_a_cycle();
        let report = cycle_run(
            &model,
            &format!(
                "cycles = \"error\"\n{}",
                cycle_allow(&["app.b", "app.a"], "r")
            ),
        )
        .unwrap();
        assert_eq!(
            (report.found, report.exceptions[0].is_stale()),
            (vec![], false)
        );
    }

    #[test]
    fn a_cycle_allow_keeps_the_cycle_it_excused() {
        let model = a_and_b_in_a_cycle();
        let report = cycle_run(&model, &cycle_allow(&["app.a", "app.b"], "r")).unwrap();
        let ends: Vec<_> = report.exceptions[0]
            .excused
            .iter()
            .flat_map(|cycle| &cycle.relations)
            .map(|r| (r.source.join("."), r.target.join(".")))
            .collect();
        assert_eq!(
            ends,
            [
                ("app.a".to_string(), "app.b".to_string()),
                ("app.b".to_string(), "app.a".to_string())
            ]
        );
    }

    #[test]
    fn a_cycle_allow_names_members_in_either_spelling() {
        let mut model = crate_with(&["a"], vec![]);
        model
            .elements
            .push(element("app.my-mod", ElementKind::Component));
        model.relations = vec![calls("app.a", "app.my-mod"), calls("app.my-mod", "app.a")];
        let report = cycle_run(&model, &cycle_allow(&["app.a", "app.my_mod"], "r")).unwrap();
        assert!(!report.exceptions[0].is_stale(), "{report:?}");
    }

    #[test]
    fn a_cycle_allow_naming_part_of_a_cycle_excuses_nothing() {
        let model = crate_with(
            &["a", "b", "c"],
            vec![
                calls("app.a", "app.b"),
                calls("app.b", "app.c"),
                calls("app.c", "app.a"),
            ],
        );
        let report = cycle_run(&model, &cycle_allow(&["app.a", "app.b"], "r")).unwrap();
        assert_eq!(
            (report.found.len(), report.exceptions[0].is_stale()),
            (1, true)
        );
    }

    #[test]
    fn a_stale_cycle_allow_fails_the_run_even_under_warn() {
        let model = crate_with(&["a", "b"], vec![]);
        let config = config(&cycle_allow(&["app.a", "app.b"], "r"));
        assert!(!conform(&model, &config).unwrap().conforms());
    }

    #[test]
    fn a_cycle_allow_of_fewer_than_two_distinct_members_is_a_config_error() {
        let model = crate_with(&["a"], vec![]);
        let config = config(&cycle_allow(&["app.a", "app.a"], "r"));
        assert!(matches!(
            error(&model, &config),
            Error::CycleAllowTooFew { members } if members == ["app.a", "app.a"]
        ));
    }

    #[test]
    fn a_cycle_allow_without_a_reason_is_a_config_error_naming_its_members() {
        let model = crate_with(&["a", "b"], vec![]);
        let config = config(&cycle_allow(&["app.a", "app.b"], " "));
        assert!(matches!(
            error(&model, &config),
            Error::CycleAllowWithoutReason { members } if members == "app.a, app.b"
        ));
    }

    #[test]
    fn siblings_under_a_module_form_their_own_cycle() {
        let model = crate_with(
            &["a", "a.x", "a.y"],
            vec![calls("app.a.x", "app.a.y"), calls("app.a.y", "app.a.x")],
        );
        assert_eq!(cycle_members(&model), [vec![id("app.a.x"), id("app.a.y")]]);
    }

    #[test]
    fn a_cycle_allow_naming_more_than_the_cycle_excuses_nothing() {
        let model = crate_with(
            &["a", "b", "c"],
            vec![calls("app.a", "app.b"), calls("app.b", "app.a")],
        );
        let report = cycle_run(&model, &cycle_allow(&["app.a", "app.b", "app.c"], "r")).unwrap();
        assert_eq!(
            (report.found.len(), report.exceptions[0].is_stale()),
            (1, true)
        );
    }

    #[test]
    fn a_repeated_cycle_allow_is_stale_the_second_time() {
        let model = a_and_b_in_a_cycle();
        let entry = &cycle_allow(&["app.a", "app.b"], "r");
        let stale: Vec<bool> = cycle_run(&model, &format!("{entry}{entry}"))
            .unwrap()
            .exceptions
            .iter()
            .map(CycleException::is_stale)
            .collect();
        assert_eq!(stale, [false, true]);
    }

    #[test]
    fn under_cycles_off_a_cycle_allow_that_matches_nothing_does_not_fail_the_run() {
        let model = crate_with(&["a", "b"], vec![]);
        let config = config(&format!(
            "[conform]\ncycles = \"off\"\n{}",
            cycle_allow(&["app.a", "app.b"], "r")
        ));
        assert!(conform(&model, &config).unwrap().conforms());
    }

    #[test]
    fn under_cycles_off_a_cycle_allow_without_a_reason_is_still_a_config_error() {
        let model = crate_with(&["a", "b"], vec![]);
        let config = config(&format!(
            "[conform]\ncycles = \"off\"\n{}",
            cycle_allow(&["app.a", "app.b"], "")
        ));
        assert!(matches!(
            error(&model, &config),
            Error::CycleAllowWithoutReason { members } if members == "app.a, app.b"
        ));
    }

    #[test]
    fn one_member_in_two_spellings_counts_once_toward_a_cycle_allows_two() {
        let model = crate_with(&["a"], vec![]);
        let config = config(&cycle_allow(&["app.my-mod", "app.my_mod"], "r"));
        assert!(matches!(
            error(&model, &config),
            Error::CycleAllowTooFew { members } if members == ["app.my-mod", "app.my_mod"]
        ));
    }
}
