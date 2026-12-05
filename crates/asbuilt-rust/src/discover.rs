//! Crates, their targets, and the dependencies they declare, from
//! `cargo metadata --no-deps --offline` on the root manifest and on each
//! `[rust] extra_manifests` entry. `--no-deps` reads manifests only: no
//! resolution, no network, no lockfile written.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use cargo_metadata::{
    DependencyKind, MetadataCommand, Package, Source, TargetKind as CargoTargetKind,
};

use crate::config::RustConfig;
use crate::error::RustFrontendError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateSpec {
    /// The package name as cargo spells it (`playwright-rs`).
    pub package: String,
    /// The name a `use` path starts with: the lib target's name when
    /// there is one (`playwright_rs`), else the package name with `-`
    /// as `_`.
    pub crate_name: String,
    /// The lib target's kind (`Lib` or `ProcMacro`) when there is one.
    pub lib: Option<TargetKind>,
    pub technology: &'static str,
    pub manifest_path: PathBuf,
    pub manifest_dir: PathBuf,
    /// Sorted by kind then name.
    pub targets: Vec<TargetSpec>,
    /// Its `[dependencies]`, `[build-dependencies]`, and
    /// `[dev-dependencies]`, on every platform.
    pub dependencies: Vec<DeclaredDependency>,
}

/// The table of a manifest a dependency is declared in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    Normal,
    Build,
    Dev,
}

/// One entry of a manifest's dependency tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredDependency {
    /// The package's own name, not the name a `rename` gives it.
    pub package: String,
    /// The name the code uses for it, when the manifest's key renames
    /// the package (`foo = { package = "core-lib", ... }`).
    pub rename: Option<String>,
    /// The directory of a `path` dependency (given directly, or through
    /// `workspace = true`), as cargo reports it, or of the `path` entry
    /// the workspace root's `[patch]` gives a registry or git dependency.
    pub path: Option<PathBuf>,
    pub table: Table,
    /// `cfg(windows)` or a target triple, for a `[target.'...']` table.
    pub platform: Option<String>,
}

impl DeclaredDependency {
    /// `None` for a table cargo does not name.
    fn from_cargo(dependency: &cargo_metadata::Dependency, patches: &[PathPatch]) -> Option<Self> {
        let table = match dependency.kind {
            DependencyKind::Normal => Table::Normal,
            DependencyKind::Build => Table::Build,
            DependencyKind::Development => Table::Dev,
            _ => return None,
        };
        Some(Self {
            package: dependency.name.clone(),
            rename: dependency.rename.clone(),
            path: dependency.path.clone().map(PathBuf::from).or_else(|| {
                patches
                    .iter()
                    .find(|patch| {
                        patch.replaces(
                            &dependency.name,
                            dependency.path.is_some(),
                            dependency.source.as_ref(),
                        )
                    })
                    .map(|patch| patch.dir.clone())
            }),
            table,
            platform: dependency.target.as_ref().map(ToString::to_string),
        })
    }
}

/// A `path` entry of a workspace root's `[patch.<registry>]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPatch {
    /// The table's key: `crates-io`, or a registry or git URL.
    pub registry: String,
    pub package: String,
    pub dir: PathBuf,
}

impl PathPatch {
    /// Whether it replaces a dependency on `package` from `source` with no
    /// path of its own: the same package, from the registry or repository
    /// it patches.
    fn replaces(&self, package: &str, has_path: bool, source: Option<&Source>) -> bool {
        !has_path
            && package == self.package
            && source.is_some_and(|source| {
                if self.registry == "crates-io" {
                    source.is_crates_io()
                } else {
                    source.repr.contains(&self.registry)
                }
            })
    }
}

/// The `path` entries of the `[patch]` tables in `manifest`, each
/// directory joined to `manifest`'s.
pub fn path_patches(manifest: &Path) -> Result<Vec<PathPatch>, RustFrontendError> {
    let text = fs::read_to_string(manifest).map_err(|source| RustFrontendError::Io {
        path: manifest.to_path_buf(),
        source,
    })?;
    // Cargo has read this manifest already, so it parses.
    let Ok(table) = text.parse::<toml::Table>() else {
        return Ok(Vec::new());
    };
    let base = manifest.parent().unwrap_or(Path::new(""));
    let Some(registries) = table.get("patch").and_then(toml::Value::as_table) else {
        return Ok(Vec::new());
    };
    Ok(registries
        .iter()
        .filter_map(|(registry, entries)| Some((registry, entries.as_table()?)))
        .flat_map(|(registry, entries)| {
            entries.iter().filter_map(move |(key, entry)| {
                let path = entry.get("path")?.as_str()?;
                let package = entry
                    .get("package")
                    .and_then(toml::Value::as_str)
                    .unwrap_or(key);
                Some(PathPatch {
                    registry: registry.clone(),
                    package: package.to_string(),
                    dir: base.join(path),
                })
            })
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetSpec {
    pub kind: TargetKind,
    pub name: String,
    /// The file the module tree starts from (`src/lib.rs`, `tests/x.rs`).
    pub root: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TargetKind {
    Lib,
    ProcMacro,
    Bin,
    Test,
    Bench,
    Example,
}

impl TargetKind {
    /// `None` for build scripts, which are not part of the model.
    fn from_cargo(kinds: &[CargoTargetKind]) -> Option<Self> {
        kinds.iter().find_map(|k| match k {
            CargoTargetKind::ProcMacro => Some(TargetKind::ProcMacro),
            CargoTargetKind::Lib
            | CargoTargetKind::RLib
            | CargoTargetKind::DyLib
            | CargoTargetKind::CDyLib
            | CargoTargetKind::StaticLib => Some(TargetKind::Lib),
            CargoTargetKind::Bin => Some(TargetKind::Bin),
            CargoTargetKind::Test => Some(TargetKind::Test),
            CargoTargetKind::Bench => Some(TargetKind::Bench),
            CargoTargetKind::Example => Some(TargetKind::Example),
            _ => None,
        })
    }
}

pub const TECHNOLOGY_LIBRARY: &str = "library crate";
pub const TECHNOLOGY_LIBRARY_AND_BINARY: &str = "library and binary crate";
pub const TECHNOLOGY_PROC_MACRO: &str = "proc-macro crate";
pub const TECHNOLOGY_PROC_MACRO_AND_BINARY: &str = "proc-macro and binary crate";
pub const TECHNOLOGY_BINARY: &str = "binary crate";
pub const TECHNOLOGY_TESTS: &str = "test crate";
pub const TECHNOLOGY_EXAMPLES: &str = "example crate";
/// A package none of whose targets is one the model knows.
pub const TECHNOLOGY_OTHER: &str = "crate";

/// A crate's label from its lib's kind and its other targets: what the
/// package builds, whether or not `[rust]` leaves its tests or examples
/// out of the model.
fn technology(lib: Option<TargetKind>, targets: &[TargetSpec]) -> &'static str {
    let has_bin = targets.iter().any(|t| t.kind == TargetKind::Bin);
    match (lib, has_bin) {
        (Some(TargetKind::ProcMacro), false) => TECHNOLOGY_PROC_MACRO,
        (Some(TargetKind::ProcMacro), true) => TECHNOLOGY_PROC_MACRO_AND_BINARY,
        (Some(_), false) => TECHNOLOGY_LIBRARY,
        (Some(_), true) => TECHNOLOGY_LIBRARY_AND_BINARY,
        (None, true) => TECHNOLOGY_BINARY,
        (None, false) => {
            if targets
                .iter()
                .any(|t| matches!(t.kind, TargetKind::Test | TargetKind::Bench))
            {
                TECHNOLOGY_TESTS
            } else if targets.iter().any(|t| t.kind == TargetKind::Example) {
                TECHNOLOGY_EXAMPLES
            } else {
                TECHNOLOGY_OTHER
            }
        }
    }
}

impl CrateSpec {
    fn from_package(package: &Package, patches: &[PathPatch]) -> Self {
        let mut targets: Vec<TargetSpec> = package
            .targets
            .iter()
            .filter_map(|t| {
                TargetKind::from_cargo(&t.kind).map(|kind| TargetSpec {
                    kind,
                    name: t.name.clone(),
                    root: t.src_path.clone().into_std_path_buf(),
                })
            })
            .collect();
        targets.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));

        let lib = targets
            .iter()
            .find(|t| matches!(t.kind, TargetKind::Lib | TargetKind::ProcMacro));
        let crate_name = lib
            .map(|t| t.name.clone())
            .unwrap_or_else(|| package.name.replace('-', "_"));
        let lib = lib.map(|t| t.kind);
        let technology = technology(lib, &targets);
        let manifest_path: PathBuf = package.manifest_path.clone().into_std_path_buf();
        let manifest_dir = manifest_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        Self {
            package: package.name.to_string(),
            crate_name,
            lib,
            technology,
            manifest_path,
            manifest_dir,
            targets,
            dependencies: package
                .dependencies
                .iter()
                .filter_map(|dependency| DeclaredDependency::from_cargo(dependency, patches))
                .collect(),
        }
    }
}

/// The packages `manifest`'s workspace holds, and its root's `[patch]`
/// path entries.
fn packages_of(manifest: &Path) -> Result<(Vec<Package>, Vec<PathPatch>), RustFrontendError> {
    let metadata = MetadataCommand::new()
        .manifest_path(manifest)
        .no_deps()
        .other_options(vec!["--offline".to_string()])
        .exec()
        .map_err(|source| RustFrontendError::Metadata {
            manifest: manifest.to_path_buf(),
            source,
        })?;
    let patches = path_patches(metadata.workspace_root.join("Cargo.toml").as_std_path())?;
    Ok((metadata.packages, patches))
}

/// Every crate the survey covers, sorted by crate name: the workspace at
/// `root`, then each extra manifest's packages. Only packages under the
/// root count: surveying one member of a larger workspace scopes the
/// model to that member (cargo reports every member regardless).
pub fn discover(root: &Path, config: &RustConfig) -> Result<Vec<CrateSpec>, RustFrontendError> {
    let root_canonical = root
        .canonicalize()
        .map_err(|source| RustFrontendError::Io {
            path: root.to_path_buf(),
            source,
        })?;
    let mut manifests = vec![root.join("Cargo.toml")];
    for extra in &config.extra_manifests {
        let path = root.join(extra);
        if !path.is_file() {
            return Err(RustFrontendError::ExtraManifestMissing { manifest: path });
        }
        manifests.push(path);
    }

    let mut by_name: BTreeMap<String, CrateSpec> = BTreeMap::new();
    for manifest in &manifests {
        let (packages, patches) = packages_of(manifest)?;
        for package in packages {
            let spec = CrateSpec::from_package(&package, &patches);
            let under_root = spec
                .manifest_dir
                .canonicalize()
                .is_ok_and(|dir| dir.starts_with(&root_canonical));
            if !under_root {
                continue;
            }
            if let Some(first) = by_name.get(&spec.crate_name) {
                if first.manifest_path == spec.manifest_path {
                    continue;
                }
                return Err(RustFrontendError::DuplicateCrateName {
                    crate_name: spec.crate_name,
                    manifests: [first.manifest_path.clone(), spec.manifest_path],
                });
            }
            by_name.insert(spec.crate_name.clone(), spec);
        }
    }
    Ok(by_name.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(registry: &str, package: &str) -> PathPatch {
        PathPatch {
            registry: registry.into(),
            package: package.into(),
            dir: "/w/core-lib".into(),
        }
    }

    fn source(repr: &str) -> Source {
        Source { repr: repr.into() }
    }

    const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";

    #[test]
    fn a_crates_io_patch_replaces_a_crates_io_dependency_on_its_package() {
        assert!(patch("crates-io", "core-lib").replaces(
            "core-lib",
            false,
            Some(&source(CRATES_IO))
        ));
    }

    #[test]
    fn a_patch_does_not_replace_another_package() {
        assert!(!patch("crates-io", "core-lib").replaces("gen", false, Some(&source(CRATES_IO))));
    }

    #[test]
    fn a_patch_does_not_replace_a_dependency_with_its_own_path() {
        assert!(!patch("crates-io", "core-lib").replaces(
            "core-lib",
            true,
            Some(&source(CRATES_IO))
        ));
    }

    #[test]
    fn a_crates_io_patch_does_not_replace_a_git_dependency() {
        let git = source("git+https://github.com/o/core-lib");
        assert!(!patch("crates-io", "core-lib").replaces("core-lib", false, Some(&git)));
    }

    #[test]
    fn a_patch_for_a_repository_replaces_a_dependency_from_it() {
        let git = source("git+https://github.com/o/core-lib?branch=main");
        assert!(patch("https://github.com/o/core-lib", "core-lib").replaces(
            "core-lib",
            false,
            Some(&git)
        ));
    }

    #[test]
    fn a_patch_for_a_repository_does_not_replace_a_crates_io_dependency() {
        assert!(
            !patch("https://github.com/o/core-lib", "core-lib").replaces(
                "core-lib",
                false,
                Some(&source(CRATES_IO))
            )
        );
    }

    fn patches_of(manifest: &str) -> Vec<PathPatch> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Cargo.toml");
        fs::write(&path, manifest).unwrap();
        path_patches(&path)
            .unwrap()
            .into_iter()
            .map(|p| PathPatch {
                dir: p.dir.strip_prefix(dir.path()).unwrap().to_path_buf(),
                ..p
            })
            .collect()
    }

    #[test]
    fn a_patch_entry_with_a_path_is_read_with_its_registry_and_directory() {
        assert_eq!(
            patches_of("[patch.crates-io]\ncore-lib = { path = \"core-lib\" }\n"),
            [PathPatch {
                registry: "crates-io".into(),
                package: "core-lib".into(),
                dir: "core-lib".into(),
            }]
        );
    }

    #[test]
    fn a_renamed_patch_entry_is_read_by_its_package() {
        let patches = patches_of(
            "[patch.crates-io]\nlocal = { path = \"core-lib\", package = \"core-lib\" }\n",
        );
        let packages: Vec<_> = patches.iter().map(|p| p.package.as_str()).collect();
        assert_eq!(packages, ["core-lib"]);
    }

    #[test]
    fn a_patch_entry_without_a_path_is_not_read() {
        assert_eq!(
            patches_of(
                "[patch.crates-io]\ncore-lib = { git = \"https://github.com/o/core-lib\" }\n"
            ),
            []
        );
    }

    #[test]
    fn a_build_script_is_not_a_target() {
        assert_eq!(
            TargetKind::from_cargo(&[CargoTargetKind::CustomBuild]),
            None
        );
    }

    #[test]
    fn every_library_flavor_is_lib_and_proc_macro_is_its_own_kind() {
        for k in [
            CargoTargetKind::Lib,
            CargoTargetKind::RLib,
            CargoTargetKind::DyLib,
            CargoTargetKind::CDyLib,
            CargoTargetKind::StaticLib,
        ] {
            assert_eq!(TargetKind::from_cargo(&[k]), Some(TargetKind::Lib));
        }
        assert_eq!(
            TargetKind::from_cargo(&[CargoTargetKind::ProcMacro]),
            Some(TargetKind::ProcMacro)
        );
    }

    #[test]
    fn bin_test_bench_and_example_map_to_themselves() {
        assert_eq!(
            TargetKind::from_cargo(&[CargoTargetKind::Bin]),
            Some(TargetKind::Bin)
        );
        assert_eq!(
            TargetKind::from_cargo(&[CargoTargetKind::Test]),
            Some(TargetKind::Test)
        );
        assert_eq!(
            TargetKind::from_cargo(&[CargoTargetKind::Bench]),
            Some(TargetKind::Bench)
        );
        assert_eq!(
            TargetKind::from_cargo(&[CargoTargetKind::Example]),
            Some(TargetKind::Example)
        );
    }

    #[test]
    fn a_package_with_no_target_the_model_knows_is_a_plain_crate() {
        assert_eq!(technology(None, &[]), TECHNOLOGY_OTHER);
    }

    #[test]
    fn an_extra_manifest_that_does_not_exist_is_an_error_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let config = RustConfig {
            extra_manifests: vec![PathBuf::from("nowhere/Cargo.toml")],
            ..Default::default()
        };
        match discover(dir.path(), &config) {
            Err(RustFrontendError::ExtraManifestMissing { manifest }) => {
                assert_eq!(manifest, dir.path().join("nowhere/Cargo.toml"));
            }
            other => panic!("expected ExtraManifestMissing, got {other:?}"),
        }
    }

    #[test]
    fn a_root_without_a_manifest_is_a_metadata_error_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        match discover(dir.path(), &RustConfig::default()) {
            Err(RustFrontendError::Metadata { manifest, .. }) => {
                assert_eq!(manifest, dir.path().join("Cargo.toml"));
            }
            other => panic!("expected Metadata, got {other:?}"),
        }
    }
}
