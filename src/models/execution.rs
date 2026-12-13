use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExecutionModel {
    Compiled,
    Interpreted,
    Hybrid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeSpec {
    pub name: String,
    pub version: String,
    pub model: ExecutionModel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_triple: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependency {
    pub ecosystem: String,
    pub name: String,
    pub version_req: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectIntent {
    pub name: String,
    #[serde(default)]
    pub runtimes: Vec<RuntimeSpec>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformTarget {
    pub os: String,
    pub arch: String,
    pub libc: Option<String>,
    pub target_triple: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactProvenance {
    pub source_url: String,
    pub registry_checksum: String,
    pub ground_sha256: String,
}

pub type DependencyEdge = (String, String);

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DependencyGraph {
    pub nodes: Vec<Dependency>,
    pub edges: Vec<DependencyEdge>,
}

impl DependencyGraph {
    pub fn validate(&self) -> Result<(), GraphError> {
        for (parent, child) in &self.edges {
            if !self.nodes.iter().any(|node| graph_node_id(node) == *parent)
                || !self.nodes.iter().any(|node| graph_node_id(node) == *child)
            {
                return Err(GraphError::DanglingEdge {
                    parent: parent.clone(),
                    child: child.clone(),
                });
            }
        }

        for node in &self.nodes {
            let id = graph_node_id(node);
            let mut visiting = Vec::new();
            let mut visited = Vec::new();
            if graph_has_cycle(&id, &self.edges, &mut visiting, &mut visited) {
                return Err(GraphError::Cycle { node: id });
            }
        }
        Ok(())
    }
}

fn graph_node_id(dependency: &Dependency) -> String {
    format!(
        "{}:{}@{}",
        dependency.ecosystem,
        dependency.name,
        dependency
            .resolved_version
            .as_deref()
            .unwrap_or(&dependency.version_req)
    )
}

fn graph_has_cycle(
    node: &str,
    edges: &[(String, String)],
    visiting: &mut Vec<String>,
    visited: &mut Vec<String>,
) -> bool {
    if visiting.iter().any(|item| item == node) {
        return true;
    }
    if visited.iter().any(|item| item == node) {
        return false;
    }
    visiting.push(node.to_owned());
    for (parent, child) in edges {
        if parent == node && graph_has_cycle(child, edges, visiting, visited) {
            return true;
        }
    }
    visiting.retain(|item| item != node);
    visited.push(node.to_owned());
    false
}

#[derive(Debug, thiserror::Error)]
pub enum GraphError {
    #[error("dependency graph edge references unknown package `{parent}` -> `{child}`")]
    DanglingEdge { parent: String, child: String },
    #[error("dependency graph contains a cycle at `{node}`")]
    Cycle { node: String },
}

#[cfg(test)]
mod tests {
    use super::{Dependency, DependencyGraph};

    fn dependency(ecosystem: &str, name: &str) -> Dependency {
        Dependency {
            ecosystem: ecosystem.to_owned(),
            name: name.to_owned(),
            version_req: "*".to_owned(),
            resolved_version: Some("1.0.0".to_owned()),
            resolved_hash: None,
            source_url: None,
        }
    }

    #[test]
    fn graph_rejects_dangling_edges() {
        let graph = DependencyGraph {
            nodes: vec![dependency("npm", "express")],
            edges: vec![(
                "npm:express@1.0.0".to_owned(),
                "npm:missing@1.0.0".to_owned(),
            )],
        };
        assert!(graph.validate().is_err());
    }

    #[test]
    fn graph_rejects_cycles() {
        let graph = DependencyGraph {
            nodes: vec![dependency("npm", "a"), dependency("npm", "b")],
            edges: vec![
                ("npm:a@1.0.0".to_owned(), "npm:b@1.0.0".to_owned()),
                ("npm:b@1.0.0".to_owned(), "npm:a@1.0.0".to_owned()),
            ],
        };
        assert!(graph.validate().is_err());
    }
}
