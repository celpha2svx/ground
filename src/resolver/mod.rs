use crate::config::{ConfigError, Dependency, GroundConfig};
use crate::hardware::HardwareManifest;
use crate::store::{ContentStore, StoreError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize, Serialize)]
pub struct Lockfile {
    pub lockfile_version: u32,
    pub manifest_id: String,
    pub project: LockedProject,
    pub host_arch: String,
    pub runtimes: Vec<LockedRuntime>,
    pub dependencies: Vec<LockedDependency>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct LockedProject {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct LockedRuntime {
    pub name: String,
    pub version: String,
    pub target: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct LockedDependency {
    pub package: String,
    pub language: String,
    pub version: String,
    pub sha256: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("could not resolve Ground Home: {0}")]
    GroundHome(#[from] crate::paths::GroundHomeError),
    #[error("could not read hardware manifest `{path}`: {source}")]
    ReadManifest {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("invalid hardware manifest `{path}`: {source}")]
    ParseManifest {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("runtime `{name}` is declared more than once")]
    DuplicateRuntime { name: String },
    #[error("runtime `{name}` has conflicting versions `{first}` and `{second}`")]
    RuntimeVersionConflict {
        name: String,
        first: String,
        second: String,
    },
    #[error(
        "runtime `{runtime}` targets `{target_arch}`, but this machine architecture is `{host_arch}`"
    )]
    RuntimeTargetMismatch {
        runtime: String,
        target_arch: String,
        host_arch: String,
    },
    #[error("dependency `{language}:{package}` has conflicting versions `{first}` and `{second}`")]
    DependencyVersionConflict {
        package: String,
        language: String,
        first: String,
        second: String,
    },
    #[error("dependency `{package}@{version}` is not present in the local Ground store")]
    MissingArtifact { package: String, version: String },
    #[error("{0}")]
    UnsupportedLanguage(String),
    #[error("object {sha256} for `{package}@{version}` is missing from the content store")]
    MissingObject {
        package: String,
        version: String,
        sha256: String,
    },
    #[error("could not serialize ground.lock: {0}")]
    SerializeLock(#[from] serde_yaml::Error),
    #[error("could not write lockfile `{path}`: {source}")]
    WriteLock {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

pub fn resolve(
    config: &GroundConfig,
    hardware: &HardwareManifest,
    store: &ContentStore,
) -> Result<Lockfile, ResolveError> {
    validate_runtimes(config, hardware)?;
    let dependencies = unique_dependencies(config)?;

    let mut locked_dependencies = Vec::with_capacity(dependencies.len());
    for dependency in dependencies.values() {
        let language = crate::registry::normalize_language(&dependency.language)
            .map_err(|error| ResolveError::UnsupportedLanguage(error.to_string()))?;
        let sha256 = store
            .package_hash_for(language, &dependency.package, &dependency.version)?
            .ok_or_else(|| ResolveError::MissingArtifact {
                package: dependency.package.clone(),
                version: dependency.version.clone(),
            })?;
        let object_path = store.object_path(&sha256)?;
        if !object_path.is_file() {
            return Err(ResolveError::MissingObject {
                package: dependency.package.clone(),
                version: dependency.version.clone(),
                sha256,
            });
        }

        locked_dependencies.push(LockedDependency {
            package: dependency.package.clone(),
            language: dependency.language.clone(),
            version: dependency.version.clone(),
            sha256,
        });
    }

    let mut runtimes: Vec<LockedRuntime> = config
        .runtimes
        .iter()
        .map(|runtime| LockedRuntime {
            name: runtime.name.clone(),
            version: runtime.version.clone(),
            target: runtime.target.clone(),
        })
        .collect();
    runtimes.sort_by(|left, right| left.name.cmp(&right.name));

    Ok(Lockfile {
        lockfile_version: 1,
        manifest_id: String::new(),
        project: LockedProject {
            name: config.project.name.clone(),
            version: config.project.version.clone(),
        },
        host_arch: hardware.compute.arch.clone(),
        runtimes,
        dependencies: locked_dependencies,
    })
}

pub fn sync_from_files(
    config_path: impl AsRef<Path>,
    hardware_path: impl AsRef<Path>,
    lockfile_path: impl AsRef<Path>,
    store: &ContentStore,
) -> Result<Lockfile, ResolveError> {
    let config = GroundConfig::load(config_path)?;
    let hardware_path = hardware_path.as_ref();
    let hardware_bytes = fs::read(hardware_path).map_err(|source| ResolveError::ReadManifest {
        path: hardware_path.to_path_buf(),
        source,
    })?;
    let hardware: HardwareManifest =
        serde_json::from_slice(&hardware_bytes).map_err(|source| ResolveError::ParseManifest {
            path: hardware_path.to_path_buf(),
            source,
        })?;
    let mut lockfile = resolve(&config, &hardware, store)?;
    let home = crate::paths::GroundHome::resolve()?;
    let snapshot = latest_or_create_snapshot(&home)?;
    lockfile.manifest_id = snapshot.manifest_id;

    write_lockfile(lockfile_path, &lockfile)?;
    Ok(lockfile)
}

pub fn sync_from_snapshot(
    config_path: impl AsRef<Path>,
    snapshot_path: impl AsRef<Path>,
    lockfile_path: impl AsRef<Path>,
    store: &ContentStore,
) -> Result<Lockfile, ResolveError> {
    let config = GroundConfig::load(config_path)?;
    let snapshot_path = snapshot_path.as_ref();
    let snapshot_contents =
        fs::read(snapshot_path).map_err(|source| ResolveError::ReadManifest {
            path: snapshot_path.to_path_buf(),
            source,
        })?;
    let snapshot: crate::hardware::HardwareSnapshot = serde_json::from_slice(&snapshot_contents)
        .map_err(|source| ResolveError::ParseManifest {
            path: snapshot_path.to_path_buf(),
            source,
        })?;
    let hardware = crate::hardware::legacy_from_snapshot(&snapshot);
    let mut lockfile = resolve(&config, &hardware, store)?;
    lockfile.manifest_id = snapshot.manifest_id;

    write_lockfile(lockfile_path, &lockfile)?;
    Ok(lockfile)
}

pub fn write_lockfile(path: impl AsRef<Path>, lockfile: &Lockfile) -> Result<(), ResolveError> {
    let path = path.as_ref();
    let contents = serde_yaml::to_string(lockfile)?;
    fs::write(path, contents).map_err(|source| ResolveError::WriteLock {
        path: path.to_path_buf(),
        source,
    })
}

fn validate_runtimes(
    config: &GroundConfig,
    hardware: &HardwareManifest,
) -> Result<(), ResolveError> {
    let mut seen = BTreeMap::<&str, &str>::new();
    for runtime in &config.runtimes {
        if let Some(first_version) = seen.get(runtime.name.as_str()) {
            if *first_version == runtime.version {
                return Err(ResolveError::DuplicateRuntime {
                    name: runtime.name.clone(),
                });
            }
            return Err(ResolveError::RuntimeVersionConflict {
                name: runtime.name.clone(),
                first: (*first_version).to_owned(),
                second: runtime.version.clone(),
            });
        }
        seen.insert(&runtime.name, &runtime.version);

        if let Some(target) = &runtime.target {
            let target_arch = target.split('-').next().unwrap_or(target);
            if normalize_arch(target_arch) != normalize_arch(&hardware.compute.arch) {
                return Err(ResolveError::RuntimeTargetMismatch {
                    runtime: runtime.name.clone(),
                    target_arch: target_arch.to_owned(),
                    host_arch: hardware.compute.arch.clone(),
                });
            }
        }
    }
    Ok(())
}

fn unique_dependencies<'a>(
    config: &'a GroundConfig,
) -> Result<BTreeMap<(String, String), &'a Dependency>, ResolveError> {
    let mut dependencies: BTreeMap<(String, String), &'a Dependency> = BTreeMap::new();
    for dependency in &config.dependencies {
        let key = (
            dependency.language.to_ascii_lowercase(),
            dependency.package.to_ascii_lowercase(),
        );
        if let Some(existing) = dependencies.get(&key) {
            if existing.version != dependency.version {
                return Err(ResolveError::DependencyVersionConflict {
                    package: dependency.package.clone(),
                    language: dependency.language.clone(),
                    first: existing.version.clone(),
                    second: dependency.version.clone(),
                });
            }
            continue;
        }
        dependencies.insert(key, dependency);
    }
    Ok(dependencies)
}

fn normalize_arch(arch: &str) -> &str {
    match arch {
        "amd64" => "x86_64",
        "arm64" => "aarch64",
        other => other,
    }
}

fn latest_or_create_snapshot(
    home: &crate::paths::GroundHome,
) -> Result<crate::hardware::HardwareSnapshot, ResolveError> {
    let manifest_dir = home.manifests();
    let mut paths = fs::read_dir(&manifest_dir)
        .map_err(|source| ResolveError::ReadManifest {
            path: manifest_dir.clone(),
            source,
        })?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|extension| extension.to_str()) == Some("json"))
        .collect::<Vec<_>>();
    paths.sort();

    if let Some(path) = paths.pop() {
        let contents = fs::read_to_string(&path).map_err(|source| ResolveError::ReadManifest {
            path: path.clone(),
            source,
        })?;
        let snapshot = serde_json::from_slice(contents.as_bytes())
            .map_err(|source| ResolveError::ParseManifest { path, source })?;
        return Ok(snapshot);
    }

    let (snapshot, _) =
        crate::hardware::create_snapshot(home).map_err(|source| ResolveError::ReadManifest {
            path: home.manifests(),
            source: std::io::Error::other(source.to_string()),
        })?;
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::{Lockfile, ResolveError, resolve, sync_from_files};
    use crate::config::{Dependency, GroundConfig, Infrastructure, Project, Runtime};
    use crate::hardware::{
        Compute, HardwareManifest, Identity, Memory, Network, OperatingSystem, Storage,
    };
    use crate::store::ContentStore;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("ground-resolver-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).expect("create test directory");
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn hardware() -> HardwareManifest {
        HardwareManifest {
            identity: Identity {
                machine_id: "test-machine".to_owned(),
                generated_at: "2026-12-08T00:00:00Z".to_owned(),
                ground_version: "0.1.0".to_owned(),
            },
            os: OperatingSystem {
                family: "linux".to_owned(),
                distribution: None,
                version: None,
                kernel: None,
                libc: None,
                shell: None,
            },
            compute: Compute {
                arch: "x86_64".to_owned(),
                cores: 4,
                threads: 8,
                instruction_sets: Vec::new(),
            },
            memory: Memory {
                total_gb: 8,
                swap_enabled: false,
                swap_gb: 0,
            },
            storage: Storage {
                root_fs_type: None,
                io_speed_class: None,
                available_space_gb: None,
            },
            network: Network {
                dns_resolvers: Vec::new(),
                proxy_config: None,
                max_concurrent_connections: 50,
                interfaces: Vec::new(),
            },
        }
    }

    fn config() -> GroundConfig {
        GroundConfig {
            schema_version: "1.0".to_owned(),
            mode: crate::models::AdoptionMode::Bridge,
            isolation: crate::models::IsolationLevel::Environment,
            project: Project {
                name: "sample-app".to_owned(),
                version: "1.0.0".to_owned(),
                description: None,
            },
            runtimes: vec![Runtime {
                name: "rust".to_owned(),
                version: "1.75".to_owned(),
                variant: None,
                target: Some("amd64-unknown-linux-gnu".to_owned()),
            }],
            dependencies: vec![Dependency {
                package: "serde".to_owned(),
                language: "rust".to_owned(),
                version: "1.0.0".to_owned(),
            }],
            infrastructure: Infrastructure::default(),
            scripts: Default::default(),
        }
    }

    #[test]
    fn creates_lockfile_with_registered_dependency_hash() {
        let temp = TestDirectory::new();
        let store = ContentStore::open(temp.0.join("store")).expect("open store");
        let artifact = temp.0.join("serde.crate");
        fs::write(&artifact, b"serde artifact").expect("write artifact");
        let hash = store.put_file(&artifact).expect("store artifact");
        store
            .register_package_for("rust", "serde", "1.0.0", &hash)
            .expect("index artifact");

        let lockfile = resolve(&config(), &hardware(), &store).expect("resolve config");
        assert_eq!(lockfile.lockfile_version, 1);
        assert_eq!(lockfile.host_arch, "x86_64");
        assert_eq!(lockfile.dependencies.len(), 1);
        assert_eq!(lockfile.dependencies[0].sha256, hash);
    }

    #[test]
    fn rejects_runtime_target_for_different_architecture() {
        let temp = TestDirectory::new();
        let store = ContentStore::open(temp.0.join("store")).expect("open store");
        let mut project = config();
        project.runtimes[0].target = Some("aarch64-unknown-linux-gnu".to_owned());

        let error = resolve(&project, &hardware(), &store).expect_err("reject target mismatch");
        assert!(matches!(error, ResolveError::RuntimeTargetMismatch { .. }));
    }

    #[test]
    fn rejects_dependency_versions_that_conflict() {
        let temp = TestDirectory::new();
        let store = ContentStore::open(temp.0.join("store")).expect("open store");
        let mut project = config();
        project.dependencies.push(Dependency {
            package: "serde".to_owned(),
            language: "rust".to_owned(),
            version: "2.0.0".to_owned(),
        });

        let error = resolve(&project, &hardware(), &store).expect_err("reject version conflict");
        assert!(matches!(
            error,
            ResolveError::DependencyVersionConflict { .. }
        ));
    }

    #[test]
    fn reports_missing_artifacts_instead_of_emitting_incomplete_lock() {
        let temp = TestDirectory::new();
        let store = ContentStore::open(temp.0.join("store")).expect("open store");

        let error = resolve(&config(), &hardware(), &store).expect_err("report missing artifact");
        assert!(matches!(error, ResolveError::MissingArtifact { .. }));
    }

    #[test]
    fn sync_reads_project_files_and_writes_ground_lock() {
        let temp = TestDirectory::new();
        let store = ContentStore::open(temp.0.join("store")).expect("open store");
        let artifact = temp.0.join("serde.crate");
        fs::write(&artifact, b"serde artifact").expect("write artifact");
        let hash = store.put_file(&artifact).expect("store artifact");
        store
            .register_package_for("rust", "serde", "1.0.0", &hash)
            .expect("index artifact");

        let config_path = temp.0.join("ground.yaml");
        let hardware_path = temp.0.join("hardware_manifest.json");
        let lockfile_path = temp.0.join("ground.lock");
        fs::write(&config_path, serde_yaml::to_string(&config()).unwrap())
            .expect("write project config");
        fs::write(&hardware_path, serde_json::to_string(&hardware()).unwrap())
            .expect("write hardware manifest");

        let lock = sync_from_files(&config_path, &hardware_path, &lockfile_path, &store)
            .expect("sync project");
        let on_disk: Lockfile =
            serde_yaml::from_str(&fs::read_to_string(lockfile_path).unwrap()).unwrap();
        assert_eq!(lock.dependencies[0].sha256, hash);
        assert_eq!(on_disk.project.name, "sample-app");
    }
}
