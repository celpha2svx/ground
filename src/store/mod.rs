use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

pub struct ContentStore {
    root: PathBuf,
    objects: PathBuf,
    database: Connection,
}

#[derive(Debug, Default)]
pub struct StoreAudit {
    pub indexed_packages: usize,
    pub verified_objects: usize,
    pub missing_objects: Vec<String>,
    pub corrupted_objects: Vec<String>,
    pub unindexed_objects: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("could not access `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not use package index `{path}`: {source}")]
    Database {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },
    #[error("no home directory is available for the global Ground store")]
    HomeDirectoryUnavailable,
    #[error("invalid SHA-256 digest `{0}`")]
    InvalidHash(String),
    #[error(
        "package `{package}@{version}` is already mapped to {existing_hash}, not {requested_hash}"
    )]
    PackageConflict {
        package: String,
        version: String,
        existing_hash: String,
        requested_hash: String,
    },
    #[error("content object `{hash}` does not exist in the store")]
    MissingObject { hash: String },
}

impl ContentStore {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, StoreError> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(&root).map_err(|source| StoreError::Io {
            path: root.clone(),
            source,
        })?;

        let objects = root.join("objects");
        fs::create_dir_all(&objects).map_err(|source| StoreError::Io {
            path: objects.clone(),
            source,
        })?;

        let database_path = root.join("index.sqlite3");
        let database = Connection::open(&database_path).map_err(|source| StoreError::Database {
            path: database_path.clone(),
            source,
        })?;
        database
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS packages (
                    language TEXT NOT NULL DEFAULT '',
                    name TEXT NOT NULL,
                    version TEXT NOT NULL,
                    hash TEXT NOT NULL,
                    PRIMARY KEY (language, name, version)
                );",
            )
            .map_err(|source| StoreError::Database {
                path: database_path.clone(),
                source,
            })?;
        migrate_package_index(&database, &database_path)?;

        Ok(Self {
            root,
            objects,
            database,
        })
    }

    pub fn open_global() -> Result<Self, StoreError> {
        let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .ok_or(StoreError::HomeDirectoryUnavailable)?;
        Self::open(PathBuf::from(home).join(".ground").join("store"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn put_file(&self, source: impl AsRef<Path>) -> Result<String, StoreError> {
        let source_path = source.as_ref();
        let mut input = File::open(source_path).map_err(|source| StoreError::Io {
            path: source_path.to_path_buf(),
            source,
        })?;
        let (temporary_path, mut output) = self.create_temporary_object()?;
        let mut digest = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];

        let write_result = (|| -> io::Result<()> {
            loop {
                let read = input.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                digest.update(&buffer[..read]);
                output.write_all(&buffer[..read])?;
            }
            output.sync_all()
        })();

        if let Err(source) = write_result {
            drop(output);
            let _ = fs::remove_file(&temporary_path);
            return Err(StoreError::Io {
                path: source_path.to_path_buf(),
                source,
            });
        }
        drop(output);

        let hash = format!("{:x}", digest.finalize());
        let object_path = self.object_path(&hash)?;
        if let Err(source) = fs::rename(&temporary_path, &object_path) {
            let _ = fs::remove_file(&temporary_path);
            return Err(StoreError::Io {
                path: object_path,
                source,
            });
        }

        Ok(hash)
    }

    pub fn object_path(&self, hash: &str) -> Result<PathBuf, StoreError> {
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(StoreError::InvalidHash(hash.to_owned()));
        }
        Ok(self.objects.join(hash.to_ascii_lowercase()))
    }

    pub fn register_package(
        &self,
        package: &str,
        version: &str,
        hash: &str,
    ) -> Result<(), StoreError> {
        self.register_package_for("", package, version, hash)
    }

    pub fn register_package_for(
        &self,
        language: &str,
        package: &str,
        version: &str,
        hash: &str,
    ) -> Result<(), StoreError> {
        let object_path = self.object_path(hash)?;
        if !object_path.is_file() {
            return Err(StoreError::MissingObject {
                hash: hash.to_owned(),
            });
        }

        self.database
            .execute(
                "INSERT INTO packages (language, name, version, hash) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (language, name, version) DO NOTHING",
                params![language, package, version, hash.to_ascii_lowercase()],
            )
            .map_err(|source| self.database_error(source))?;

        let existing_hash: String = self
            .database
            .query_row(
                "SELECT hash FROM packages WHERE language = ?1 AND name = ?2 AND version = ?3",
                params![language, package, version],
                |row| row.get(0),
            )
            .map_err(|source| self.database_error(source))?;

        if existing_hash != hash.to_ascii_lowercase() {
            return Err(StoreError::PackageConflict {
                package: package.to_owned(),
                version: version.to_owned(),
                existing_hash,
                requested_hash: hash.to_ascii_lowercase(),
            });
        }

        Ok(())
    }

    pub fn package_hash(&self, package: &str, version: &str) -> Result<Option<String>, StoreError> {
        self.package_hash_for("", package, version)
    }

    pub fn package_hash_for(
        &self,
        language: &str,
        package: &str,
        version: &str,
    ) -> Result<Option<String>, StoreError> {
        self.database
            .query_row(
                "SELECT hash FROM packages WHERE language = ?1 AND name = ?2 AND version = ?3",
                params![language, package, version],
                |row| row.get(0),
            )
            .map(Some)
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                source => Err(self.database_error(source)),
            })
    }

    pub fn audit(&self) -> Result<StoreAudit, StoreError> {
        let mut statement = self
            .database
            .prepare("SELECT language, name, version, hash FROM packages")
            .map_err(|source| self.database_error(source))?;
        let packages = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|source| self.database_error(source))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|source| self.database_error(source))?;

        let mut audit = StoreAudit {
            indexed_packages: packages.len(),
            ..StoreAudit::default()
        };
        let mut indexed_hashes = std::collections::HashSet::new();
        let mut verified_hashes = std::collections::HashSet::new();
        for (language, package, version, hash) in packages {
            indexed_hashes.insert(hash.clone());
            let label = format!("{language}:{package}@{version}");
            let object_path = match self.object_path(&hash) {
                Ok(path) => path,
                Err(_) => {
                    audit.corrupted_objects.push(format!("{label} ({hash})"));
                    continue;
                }
            };
            if !object_path.is_file() {
                audit.missing_objects.push(format!("{label} ({hash})"));
                continue;
            }
            if verified_hashes.insert(hash.clone()) {
                let actual_hash = hash_file(&object_path).map_err(|source| StoreError::Io {
                    path: object_path.clone(),
                    source,
                })?;
                if actual_hash != hash.to_ascii_lowercase() {
                    audit.corrupted_objects.push(format!("{label} ({hash})"));
                    continue;
                }
                audit.verified_objects += 1;
            }
        }

        for entry in fs::read_dir(&self.objects).map_err(|source| StoreError::Io {
            path: self.objects.clone(),
            source,
        })? {
            let entry = entry.map_err(|source| StoreError::Io {
                path: self.objects.clone(),
                source,
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(".tmp-") || indexed_hashes.contains(&name) {
                continue;
            }
            if entry
                .file_type()
                .map_err(|source| StoreError::Io {
                    path: entry.path(),
                    source,
                })?
                .is_file()
            {
                audit.unindexed_objects.push(name);
            }
        }

        audit.missing_objects.sort();
        audit.corrupted_objects.sort();
        audit.unindexed_objects.sort();
        Ok(audit)
    }

    fn create_temporary_object(&self) -> Result<(PathBuf, File), StoreError> {
        loop {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = self
                .objects
                .join(format!(".tmp-{}-{id}", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((path, file)),
                Err(source) if source.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(source) => return Err(StoreError::Io { path, source }),
            }
        }
    }

    fn database_error(&self, source: rusqlite::Error) -> StoreError {
        StoreError::Database {
            path: self.root.join("index.sqlite3"),
            source,
        }
    }
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn migrate_package_index(database: &Connection, path: &Path) -> Result<(), StoreError> {
    let has_language_column = {
        let mut statement = database
            .prepare("PRAGMA table_info(packages)")
            .map_err(|source| StoreError::Database {
                path: path.to_path_buf(),
                source,
            })?;
        let columns = statement
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|source| StoreError::Database {
                path: path.to_path_buf(),
                source,
            })?;
        columns
            .collect::<Result<Vec<_>, _>>()
            .map_err(|source| StoreError::Database {
                path: path.to_path_buf(),
                source,
            })?
            .iter()
            .any(|column| column == "language")
    };

    if !has_language_column {
        database
            .execute_batch(
                "BEGIN IMMEDIATE;
                 ALTER TABLE packages RENAME TO packages_legacy;
                 CREATE TABLE packages (
                    language TEXT NOT NULL DEFAULT '',
                    name TEXT NOT NULL,
                    version TEXT NOT NULL,
                    hash TEXT NOT NULL,
                    PRIMARY KEY (language, name, version)
                 );
                 INSERT INTO packages (language, name, version, hash)
                    SELECT '', name, version, hash FROM packages_legacy;
                 DROP TABLE packages_legacy;
                 COMMIT;",
            )
            .map_err(|source| StoreError::Database {
                path: path.to_path_buf(),
                source,
            })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ContentStore, StoreError};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("ground-store-test-{}-{id}", std::process::id()));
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
    fn stores_identical_files_once_and_indexes_package() {
        let temp = TestDirectory::new();
        let store = ContentStore::open(temp.0.join("store")).expect("open store");
        let first = temp.0.join("first.bin");
        let second = temp.0.join("second.bin");
        fs::write(&first, b"same package bytes").expect("write first source");
        fs::write(&second, b"same package bytes").expect("write second source");

        let first_hash = store.put_file(&first).expect("store first file");
        let second_hash = store.put_file(&second).expect("store second file");
        assert_eq!(first_hash, second_hash);
        assert_eq!(
            fs::read(store.object_path(&first_hash).unwrap()).unwrap(),
            b"same package bytes"
        );

        store
            .register_package("sample", "1.0.0", &first_hash)
            .expect("register package");
        assert_eq!(
            store.package_hash("sample", "1.0.0").unwrap(),
            Some(first_hash)
        );
        assert_eq!(store.package_hash("missing", "1").unwrap(), None);
    }

    #[test]
    fn package_version_cannot_be_remapped_to_different_content() {
        let temp = TestDirectory::new();
        let store = ContentStore::open(temp.0.join("store")).expect("open store");
        let first = temp.0.join("first.bin");
        let second = temp.0.join("second.bin");
        fs::write(&first, b"first").expect("write first source");
        fs::write(&second, b"second").expect("write second source");
        let first_hash = store.put_file(&first).expect("store first file");
        let second_hash = store.put_file(&second).expect("store second file");

        store
            .register_package("sample", "1.0.0", &first_hash)
            .expect("register package");
        let error = store
            .register_package("sample", "1.0.0", &second_hash)
            .expect_err("reject remapping immutable package version");
        assert!(matches!(error, StoreError::PackageConflict { .. }));
    }

    #[test]
    fn package_identity_is_scoped_to_language() {
        let temp = TestDirectory::new();
        let store = ContentStore::open(temp.0.join("store")).expect("open store");
        let python_artifact = temp.0.join("python.whl");
        let rust_artifact = temp.0.join("rust.crate");
        fs::write(&python_artifact, b"python artifact").expect("write Python artifact");
        fs::write(&rust_artifact, b"Rust artifact").expect("write Rust artifact");
        let python_hash = store
            .put_file(&python_artifact)
            .expect("store Python artifact");
        let rust_hash = store.put_file(&rust_artifact).expect("store Rust artifact");

        store
            .register_package_for("python", "shared", "1.0.0", &python_hash)
            .expect("register Python package");
        store
            .register_package_for("rust", "shared", "1.0.0", &rust_hash)
            .expect("register Rust package");
        assert_eq!(
            store.package_hash_for("python", "shared", "1.0.0").unwrap(),
            Some(python_hash)
        );
        assert_eq!(
            store.package_hash_for("rust", "shared", "1.0.0").unwrap(),
            Some(rust_hash)
        );
    }

    #[test]
    fn migrates_existing_unscoped_package_index() {
        let temp = TestDirectory::new();
        let root = temp.0.join("store");
        fs::create_dir_all(&root).expect("create store root");
        let database_path = root.join("index.sqlite3");
        let database = rusqlite::Connection::open(&database_path).expect("open legacy index");
        database
            .execute_batch(
                "CREATE TABLE packages (
                    name TEXT NOT NULL,
                    version TEXT NOT NULL,
                    hash TEXT NOT NULL,
                    PRIMARY KEY (name, version)
                );
                 INSERT INTO packages VALUES ('legacy', '1.0.0', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa');",
            )
            .expect("create legacy index");
        drop(database);

        let store = ContentStore::open(&root).expect("open and migrate index");
        assert_eq!(
            store.package_hash("legacy", "1.0.0").unwrap(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned())
        );
    }

    #[test]
    fn audit_reports_tampered_indexed_content() {
        let temp = TestDirectory::new();
        let store = ContentStore::open(temp.0.join("store")).expect("open store");
        let source = temp.0.join("artifact.bin");
        fs::write(&source, b"original bytes").expect("write source");
        let hash = store.put_file(&source).expect("store artifact");
        store
            .register_package("sample", "1.0.0", &hash)
            .expect("index artifact");
        fs::write(store.object_path(&hash).unwrap(), b"changed bytes").expect("tamper object");

        let audit = store.audit().expect("audit store");
        assert_eq!(audit.corrupted_objects.len(), 1);
        assert!(audit.corrupted_objects[0].contains("sample@1.0.0"));
    }
}
