use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockV1 {
    pub lockfile_version: String,
    pub manifest_id: String,
    pub packages: Vec<LockedPackageV1>,
    pub adapter_metadata: AdapterMetadata,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedPackageV1 {
    pub name: String,
    pub version: String,
    pub ecosystem: String,
    pub source_url: String,
    pub registry_checksum: String,
    pub ground_sha256: String,
    pub target_platform: String,
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterMetadata {
    pub adapter: String,
    pub version: String,
}

impl LockV1 {
    pub fn validate(&self) -> Result<(), LockContractError> {
        if self.lockfile_version != "1.0" {
            return Err(LockContractError::UnsupportedVersion(
                self.lockfile_version.clone(),
            ));
        }
        if self.manifest_id.trim().is_empty() {
            return Err(LockContractError::MissingManifest);
        }
        for package in &self.packages {
            let valid_sha = package.ground_sha256.len() == 64
                && package
                    .ground_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit());
            if package.name.trim().is_empty()
                || package.version.trim().is_empty()
                || package.ecosystem.trim().is_empty()
                || package.source_url.trim().is_empty()
                || package.registry_checksum.trim().is_empty()
                || package.target_platform.trim().is_empty()
                || !valid_sha
            {
                return Err(LockContractError::InvalidPackage(package.name.clone()));
            }
            for dependency_hash in &package.dependencies {
                if dependency_hash.len() != 64
                    || !dependency_hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(LockContractError::InvalidPackage(package.name.clone()));
                }
            }
        }
        let package_hashes: std::collections::HashSet<&str> = self
            .packages
            .iter()
            .map(|package| package.ground_sha256.as_str())
            .collect();
        for package in &self.packages {
            for dependency_hash in &package.dependencies {
                if !package_hashes.contains(dependency_hash.as_str()) {
                    return Err(LockContractError::InvalidPackage(package.name.clone()));
                }
            }
        }
        if self.adapter_metadata.adapter.trim().is_empty()
            || self.adapter_metadata.version.trim().is_empty()
        {
            return Err(LockContractError::MissingAdapterMetadata);
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LockContractError {
    #[error("unsupported lockfile_version `{0}`; expected `1.0`")]
    UnsupportedVersion(String),
    #[error("lockfile has no manifest_id")]
    MissingManifest,
    #[error(
        "lockfile package `{0}` is missing required identity, version, ecosystem, or a 64-character Ground SHA-256"
    )]
    InvalidPackage(String),
    #[error("lockfile adapter_metadata is incomplete")]
    MissingAdapterMetadata,
    #[error("could not parse lockfile: {0}")]
    Parse(#[from] serde_yaml::Error),
}

pub fn parse_lock_v1(contents: &str) -> Result<LockV1, LockContractError> {
    let lock: LockV1 = serde_yaml::from_str(contents)?;
    lock.validate()?;
    Ok(lock)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyLockPackage {
    pub name: String,
    pub version: String,
    pub ecosystem: String,
    pub ground_sha256: String,
    pub target_platform: String,
    pub source_url: Option<String>,
    pub registry_checksum: Option<String>,
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyLock {
    pub lockfile_version: u32,
    pub packages: Vec<LegacyLockPackage>,
}

#[derive(Debug, thiserror::Error)]
pub enum LockMigrationError {
    #[error("legacy lockfile version `{0}` is not a supported migration source")]
    UnsupportedLegacyVersion(u32),
    #[error(
        "legacy package `{0}` lacks `source_url`; migration was refused instead of fabricating provenance"
    )]
    MissingSourceUrl(String),
    #[error(
        "legacy package `{0}` lacks `registry_checksum`; migration was refused instead of fabricating provenance"
    )]
    MissingRegistryChecksum(String),
    #[error(transparent)]
    Contract(#[from] LockContractError),
}

pub fn migrate_legacy_lock(
    legacy: &LegacyLock,
    manifest_id: &str,
    adapter_metadata: AdapterMetadata,
) -> Result<LockV1, LockMigrationError> {
    if legacy.lockfile_version != 0 && legacy.lockfile_version != 1 {
        return Err(LockMigrationError::UnsupportedLegacyVersion(
            legacy.lockfile_version,
        ));
    }

    let mut packages = Vec::with_capacity(legacy.packages.len());
    for package in &legacy.packages {
        let source_url = package
            .source_url
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| LockMigrationError::MissingSourceUrl(package.name.clone()))?;
        let registry_checksum = package
            .registry_checksum
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| LockMigrationError::MissingRegistryChecksum(package.name.clone()))?;
        packages.push(LockedPackageV1 {
            name: package.name.clone(),
            version: package.version.clone(),
            ecosystem: package.ecosystem.clone(),
            source_url: source_url.to_owned(),
            registry_checksum: registry_checksum.to_owned(),
            ground_sha256: package.ground_sha256.clone(),
            target_platform: package.target_platform.clone(),
            dependencies: package.dependencies.clone(),
        });
    }

    let lock = LockV1 {
        lockfile_version: "1.0".to_owned(),
        manifest_id: manifest_id.to_owned(),
        packages,
        adapter_metadata,
    };
    lock.validate()?;
    Ok(lock)
}

#[cfg(test)]
mod tests {
    use super::{
        AdapterMetadata, LegacyLock, LegacyLockPackage, LockMigrationError, LockV1,
        LockedPackageV1, migrate_legacy_lock, parse_lock_v1,
    };

    fn valid_lock() -> LockV1 {
        LockV1 {
            lockfile_version: "1.0".to_owned(),
            manifest_id: "2026-12-09T12:00:00Z_machine-001".to_owned(),
            packages: vec![LockedPackageV1 {
                name: "lodash".to_owned(),
                version: "4.17.21".to_owned(),
                ecosystem: "npm".to_owned(),
                source_url: "https://registry.npmjs.org/lodash/-/lodash-4.17.21.tgz".to_owned(),
                registry_checksum: "sha512-current".to_owned(),
                ground_sha256: "a".repeat(64),
                target_platform: "linux-x86_64".to_owned(),
                dependencies: Vec::new(),
            }],
            adapter_metadata: AdapterMetadata {
                adapter: "npm".to_owned(),
                version: "1.0".to_owned(),
            },
        }
    }

    #[test]
    fn parses_and_validates_v1_lock() {
        let lock = valid_lock();
        let yaml = serde_yaml::to_string(&lock).expect("serialize lock");
        let parsed = parse_lock_v1(&yaml).expect("parse lock");
        assert_eq!(parsed, lock);
    }

    #[test]
    fn rejects_missing_manifest_and_bad_hash() {
        let mut lock = valid_lock();
        lock.manifest_id.clear();
        assert!(lock.validate().is_err());

        let mut lock = valid_lock();
        lock.packages[0].ground_sha256 = "not-a-sha".to_owned();
        assert!(lock.validate().is_err());
    }

    #[test]
    fn rejects_unsupported_lock_version() {
        let mut lock = valid_lock();
        lock.lockfile_version = "2.0".to_owned();
        assert!(lock.validate().is_err());
    }

    #[test]
    fn migrates_complete_legacy_lock_with_explicit_manifest() {
        let legacy = LegacyLock {
            lockfile_version: 0,
            packages: vec![LegacyLockPackage {
                name: "lodash".to_owned(),
                version: "4.17.21".to_owned(),
                ecosystem: "npm".to_owned(),
                ground_sha256: "a".repeat(64),
                target_platform: "linux-x86_64".to_owned(),
                source_url: Some(
                    "https://registry.npmjs.org/lodash/-/lodash-4.17.21.tgz".to_owned(),
                ),
                registry_checksum: Some("sha512-current".to_owned()),
                dependencies: Vec::new(),
            }],
        };
        let lock = migrate_legacy_lock(
            &legacy,
            "2026-12-09T12:00:00Z_machine-001",
            AdapterMetadata {
                adapter: "npm".to_owned(),
                version: "1.0".to_owned(),
            },
        )
        .expect("migrate complete legacy lock");
        assert_eq!(lock.lockfile_version, "1.0");
        assert_eq!(lock.manifest_id, "2026-12-09T12:00:00Z_machine-001");
    }

    #[test]
    fn refuses_legacy_lock_without_registry_provenance() {
        let legacy = LegacyLock {
            lockfile_version: 1,
            packages: vec![LegacyLockPackage {
                name: "lodash".to_owned(),
                version: "4.17.21".to_owned(),
                ecosystem: "npm".to_owned(),
                ground_sha256: "a".repeat(64),
                target_platform: "linux-x86_64".to_owned(),
                source_url: None,
                registry_checksum: None,
                dependencies: Vec::new(),
            }],
        };
        let error = migrate_legacy_lock(
            &legacy,
            "2026-12-09T12:00:00Z_machine-001",
            AdapterMetadata {
                adapter: "npm".to_owned(),
                version: "1.0".to_owned(),
            },
        )
        .expect_err("refuse incomplete provenance");
        assert!(matches!(error, LockMigrationError::MissingSourceUrl(_)));
    }

    #[test]
    fn rejects_unknown_v1_lock_fields() {
        let yaml = r#"
lockfile_version: "1.0"
manifest_id: "2026-12-09T12:00:00Z_machine-001"
packages: []
adapter_metadata:
  adapter: "npm"
  version: "1.0"
unexpected: true
"#;
        assert!(parse_lock_v1(yaml).is_err());
    }

    #[test]
    fn rejects_dependency_edges_that_do_not_exist_in_packages() {
        let mut lock = valid_lock();
        lock.packages[0].dependencies = vec!["b".repeat(64)];
        assert!(lock.validate().is_err());
    }
}
