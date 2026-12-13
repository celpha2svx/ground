use crate::models::{Dependency, ExecutionModel, ProjectIntent, RuntimeSpec};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterCapabilities {
    pub id: String,
    pub version: String,
    pub execution_model: ExecutionModel,
}

#[derive(Debug, thiserror::Error)]
pub enum AdapterError {
    #[error("adapter `{adapter}` could not inspect `{path}`: {message}")]
    Inspect {
        adapter: String,
        path: std::path::PathBuf,
        message: String,
    },
    #[error("adapter `{adapter}` could not resolve project dependencies: {message}")]
    Resolve { adapter: String, message: String },
    #[error("adapter `{adapter}` could not provision runtime `{runtime}`: {message}")]
    ProvisionRuntime {
        adapter: String,
        runtime: String,
        message: String,
    },
}

pub trait EcosystemAdapter: Send + Sync {
    fn capabilities(&self) -> AdapterCapabilities;

    fn inspect(&self, project_path: &Path) -> Result<ProjectIntent, AdapterError>;

    fn resolve(&self, intent: &ProjectIntent) -> Result<Vec<Dependency>, AdapterError>;

    fn provision_runtime(&self, runtime: &RuntimeSpec) -> Result<std::path::PathBuf, AdapterError>;
}

#[derive(Default)]
pub struct AdapterRegistry {
    adapters: Vec<Box<dyn EcosystemAdapter>>,
}

impl AdapterRegistry {
    pub fn register(&mut self, adapter: Box<dyn EcosystemAdapter>) {
        self.adapters.push(adapter);
    }

    pub fn find_for_project(&self, project_path: &Path) -> Vec<&dyn EcosystemAdapter> {
        self.adapters
            .iter()
            .filter_map(|adapter| adapter.inspect(project_path).ok().map(|_| adapter.as_ref()))
            .collect()
    }

    pub fn find(&self, adapter_id: &str) -> Option<&dyn EcosystemAdapter> {
        self.adapters
            .iter()
            .find(|adapter| adapter.capabilities().id == adapter_id)
            .map(|adapter| adapter.as_ref())
    }

    pub fn len(&self) -> usize {
        self.adapters.len()
    }

    pub fn is_empty(&self) -> bool {
        self.adapters.is_empty()
    }
}
