use crate::models::{
    AdoptionMode, Dependency as IntentDependency, ExecutionModel, IsolationLevel, ProjectIntent,
    RuntimeSpec,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_CONFIG_TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Deserialize, Serialize)]
pub struct GroundConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: String,
    #[serde(default)]
    pub mode: AdoptionMode,
    #[serde(default)]
    pub isolation: IsolationLevel,
    pub project: Project,
    #[serde(default)]
    pub runtimes: Vec<Runtime>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    #[serde(default)]
    pub infrastructure: Infrastructure,
    #[serde(default)]
    pub scripts: BTreeMap<String, String>,
}

fn default_schema_version() -> String {
    "1.0".to_owned()
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Project {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Runtime {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub variant: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Dependency {
    pub package: String,
    pub language: String,
    pub version: String,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct Infrastructure {
    #[serde(default)]
    pub database: Option<ManagedService>,
    #[serde(default)]
    pub cache: Option<ManagedService>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ManagedService {
    pub engine: String,
    pub version: String,
    pub port: u16,
    #[serde(default)]
    pub storage_path: Option<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not read `{path}`: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("invalid Ground configuration in `{path}`: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_yaml::Error,
    },
    #[error("Ground configuration `{path}` already exists")]
    AlreadyExists { path: PathBuf },
    #[error("could not serialize Ground configuration: {0}")]
    Serialize(#[from] serde_yaml::Error),
    #[error("unsupported ground.yaml schema_version `{0}`; this build supports `1.0`")]
    UnsupportedSchema(String),
    #[error("dependency `{language}:{package}` is already declared at version {existing}")]
    DependencyConflict {
        package: String,
        language: String,
        existing: String,
    },
    #[error("could not write Ground configuration `{path}`: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn execution_model_for_runtime(name: &str) -> ExecutionModel {
    match name.to_ascii_lowercase().as_str() {
        "rust" | "go" | "swift" | "zig" | "c" | "cpp" | "c++" => ExecutionModel::Compiled,
        "java" | "kotlin" | "csharp" | "c#" | "dotnet" => ExecutionModel::Hybrid,
        _ => ExecutionModel::Interpreted,
    }
}

fn ecosystem_for_language(language: &str) -> &'static str {
    match language.to_ascii_lowercase().as_str() {
        "python" | "py" => "pypi",
        "javascript" | "js" | "node" => "npm",
        "rust" | "cargo" => "crates",
        "java" | "kotlin" => "maven",
        "csharp" | "c#" | "dotnet" => "nuget",
        "ruby" => "rubygems",
        "php" => "packagist",
        "go" => "go",
        "swift" => "swift-package-manager",
        _ => "unknown",
    }
}

impl GroundConfig {
    pub fn initialize(path: impl AsRef<Path>, project_name: String) -> Result<Self, ConfigError> {
        let path = path.as_ref();
        let config = Self {
            schema_version: "1.0".to_owned(),
            mode: AdoptionMode::Bridge,
            isolation: IsolationLevel::Environment,
            project: Project {
                name: project_name,
                version: "0.1.0".to_owned(),
                description: None,
            },
            runtimes: Vec::new(),
            dependencies: Vec::new(),
            infrastructure: Infrastructure::default(),
            scripts: BTreeMap::new(),
        };
        let contents = serde_yaml::to_string(&config)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|source| {
                if source.kind() == io::ErrorKind::AlreadyExists {
                    ConfigError::AlreadyExists {
                        path: path.to_path_buf(),
                    }
                } else {
                    ConfigError::Write {
                        path: path.to_path_buf(),
                        source,
                    }
                }
            })?;
        file.write_all(contents.as_bytes())
            .map_err(|source| ConfigError::Write {
                path: path.to_path_buf(),
                source,
            })?;
        file.sync_all().map_err(|source| ConfigError::Write {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(config)
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref();
        let contents = fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let config: GroundConfig =
            serde_yaml::from_str(&contents).map_err(|source| ConfigError::Parse {
                path: path.to_path_buf(),
                source,
            })?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.schema_version != "1.0" {
            return Err(ConfigError::UnsupportedSchema(self.schema_version.clone()));
        }
        Ok(())
    }

    pub fn to_project_intent(&self) -> ProjectIntent {
        ProjectIntent {
            name: self.project.name.clone(),
            runtimes: self
                .runtimes
                .iter()
                .map(|runtime| RuntimeSpec {
                    name: runtime.name.clone(),
                    version: runtime.version.clone(),
                    model: execution_model_for_runtime(&runtime.name),
                    target_triple: runtime.target.clone(),
                })
                .collect(),
            dependencies: self
                .dependencies
                .iter()
                .map(|dependency| IntentDependency {
                    ecosystem: ecosystem_for_language(&dependency.language).to_owned(),
                    name: dependency.package.clone(),
                    version_req: dependency.version.clone(),
                    resolved_version: Some(dependency.version.clone()),
                    resolved_hash: None,
                    source_url: None,
                })
                .collect(),
        }
    }

    pub fn infer_language(&self, project_dir: impl AsRef<Path>) -> Option<String> {
        let mut languages: Vec<String> = self
            .runtimes
            .iter()
            .filter_map(|runtime| match runtime.name.to_ascii_lowercase().as_str() {
                "python" => Some("python".to_owned()),
                "node" | "javascript" | "js" => Some("javascript".to_owned()),
                "rust" => Some("rust".to_owned()),
                _ => None,
            })
            .collect();

        if languages.is_empty() {
            let project_dir = project_dir.as_ref();
            if project_dir.join("Cargo.toml").is_file() {
                languages.push("rust".to_owned());
            }
            if project_dir.join("pyproject.toml").is_file()
                || project_dir.join("requirements.txt").is_file()
            {
                languages.push("python".to_owned());
            }
            if project_dir.join("package.json").is_file() {
                languages.push("javascript".to_owned());
            }
        }

        languages.sort();
        languages.dedup();
        (languages.len() == 1).then(|| languages.remove(0))
    }

    pub fn add_dependency(
        &mut self,
        dependency: Dependency,
        path: impl AsRef<Path>,
    ) -> Result<(), ConfigError> {
        if let Some(existing) = self.dependencies.iter().find(|existing| {
            existing.package.eq_ignore_ascii_case(&dependency.package)
                && existing.language.eq_ignore_ascii_case(&dependency.language)
        }) {
            if existing.version == dependency.version {
                return Ok(());
            }
            return Err(ConfigError::DependencyConflict {
                package: dependency.package,
                language: dependency.language,
                existing: existing.version.clone(),
            });
        }

        self.dependencies.push(dependency);
        let path = path.as_ref();
        let contents = serde_yaml::to_string(self)?;
        write_config_atomically(path, contents.as_bytes())?;
        Ok(())
    }
}

fn write_config_atomically(path: &Path, contents: &[u8]) -> Result<(), ConfigError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let file_name = path.file_name().unwrap_or_default().to_string_lossy();

    loop {
        let id = NEXT_CONFIG_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let temporary_path = parent.join(format!(".{file_name}.tmp-{}-{id}", std::process::id()));
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
        {
            Ok(file) => file,
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(ConfigError::Write {
                    path: path.to_path_buf(),
                    source,
                });
            }
        };

        let write_result = file.write_all(contents).and_then(|()| file.sync_all());
        drop(file);
        if let Err(source) = write_result {
            let _ = fs::remove_file(&temporary_path);
            return Err(ConfigError::Write {
                path: path.to_path_buf(),
                source,
            });
        }

        if let Err(source) = fs::rename(&temporary_path, path) {
            let _ = fs::remove_file(&temporary_path);
            return Err(ConfigError::Write {
                path: path.to_path_buf(),
                source,
            });
        }
        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfigError, Dependency, GroundConfig};
    use crate::models::ExecutionModel;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("ground-config-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).expect("create test directory");
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn init_creates_config_and_refuses_to_overwrite() {
        let temp = TestDirectory::new();
        let path = temp.0.join("ground.yaml");
        GroundConfig::initialize(&path, "sample".to_owned()).expect("initialize config");
        let original = fs::read_to_string(&path).expect("read initialized config");
        let error = GroundConfig::initialize(&path, "replacement".to_owned())
            .expect_err("refuse existing config");
        assert!(matches!(error, ConfigError::AlreadyExists { .. }));
        assert_eq!(fs::read_to_string(path).unwrap(), original);
    }

    #[test]
    fn project_intent_separates_language_ecosystem_and_execution_model() {
        let temp = TestDirectory::new();
        let path = temp.0.join("ground.yaml");
        let mut config = GroundConfig::initialize(&path, "sample".to_owned()).unwrap();
        config.runtimes.push(super::Runtime {
            name: "java".to_owned(),
            version: "21".to_owned(),
            variant: None,
            target: None,
        });
        config.dependencies.push(Dependency {
            package: "express".to_owned(),
            language: "javascript".to_owned(),
            version: "4.21.0".to_owned(),
        });
        let intent = config.to_project_intent();
        assert_eq!(intent.runtimes[0].model, ExecutionModel::Hybrid);
        assert_eq!(intent.dependencies[0].ecosystem, "npm");
    }

    #[test]
    fn rejects_unsupported_config_schema() {
        let temp = TestDirectory::new();
        let path = temp.0.join("ground.yaml");
        fs::write(
            &path,
            "schema_version: \"2.0\"\nproject:\n  name: sample\n  version: 1.0.0\n",
        )
        .expect("write incompatible config");
        let error = GroundConfig::load(&path).expect_err("reject incompatible schema");
        assert!(matches!(error, ConfigError::UnsupportedSchema(version) if version == "2.0"));

        fs::write(&path, "project:\n  name: sample\n  version: 1.0.0\n")
            .expect("write legacy config");
        let config = GroundConfig::load(&path).expect("load legacy config");
        assert_eq!(config.schema_version, "1.0");
    }
}
