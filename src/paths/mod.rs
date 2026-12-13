use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroundHome {
    root: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum GroundHomeError {
    #[error("no home directory is available and GROUND_HOME is not set")]
    HomeUnavailable,
    #[error("could not create Ground Home `{path}`: {source}")]
    Create {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl GroundHome {
    fn ensure_layout(&self) -> Result<(), GroundHomeError> {
        for directory in [
            self.store(),
            self.manifests(),
            self.runtimes(),
            self.services(),
            self.cache(),
            self.tmp(),
            self.logs(),
        ] {
            fs::create_dir_all(directory).map_err(|source| GroundHomeError::Create {
                path: self.root.clone(),
                source,
            })?;
        }
        Ok(())
    }

    pub fn resolve() -> Result<Self, GroundHomeError> {
        let root = if let Some(override_path) = env::var_os("GROUND_HOME") {
            PathBuf::from(override_path)
        } else {
            platform_home()?
        };
        fs::create_dir_all(&root).map_err(|source| GroundHomeError::Create {
            path: root.clone(),
            source,
        })?;
        let home = Self { root };
        home.ensure_layout()?;
        Ok(home)
    }

    pub fn from_path(root: impl AsRef<Path>) -> Result<Self, GroundHomeError> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(&root).map_err(|source| GroundHomeError::Create {
            path: root.clone(),
            source,
        })?;
        let home = Self { root };
        home.ensure_layout()?;
        Ok(home)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn store(&self) -> PathBuf {
        self.root.join("store")
    }

    pub fn manifests(&self) -> PathBuf {
        self.root.join("manifests")
    }

    pub fn runtimes(&self) -> PathBuf {
        self.root.join("runtimes")
    }

    pub fn services(&self) -> PathBuf {
        self.root.join("services")
    }

    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }

    pub fn tmp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("ground.toml")
    }
}

#[cfg(target_os = "windows")]
fn platform_home() -> Result<PathBuf, GroundHomeError> {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|path| path.join("ground"))
        .ok_or(GroundHomeError::HomeUnavailable)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_home() -> Result<PathBuf, GroundHomeError> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .map(|path| path.join(".ground"))
        .ok_or(GroundHomeError::HomeUnavailable)
}

#[cfg(target_os = "macos")]
fn platform_home() -> Result<PathBuf, GroundHomeError> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .map(|path| path.join(".ground"))
        .ok_or(GroundHomeError::HomeUnavailable)
}

#[cfg(not(any(unix, target_os = "windows")))]
fn platform_home() -> Result<PathBuf, GroundHomeError> {
    Err(GroundHomeError::HomeUnavailable)
}

#[cfg(test)]
mod tests {
    use super::GroundHome;

    #[test]
    fn explicit_ground_home_preserves_override() {
        let temp = std::env::temp_dir().join(format!("ground-home-test-{}", std::process::id()));
        let home = GroundHome::from_path(&temp).expect("create Ground Home");
        assert_eq!(home.root(), temp);
        assert_eq!(home.store(), temp.join("store"));
        assert_eq!(home.manifests(), temp.join("manifests"));
        let _ = std::fs::remove_dir_all(temp);
    }
}
