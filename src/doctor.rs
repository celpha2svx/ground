use crate::resolver::Lockfile;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const OSV_QUERY_BATCH_URL: &str = "https://api.osv.dev/v1/querybatch";
const QUERY_BATCH_SIZE: usize = 100;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Vulnerability {
    pub package: String,
    pub language: String,
    pub version: String,
    pub id: String,
    pub summary: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum DoctorError {
    #[error("could not read lockfile `{path}`: {source}")]
    ReadLockfile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid lockfile `{path}`: {source}")]
    ParseLockfile {
        path: PathBuf,
        #[source]
        source: serde_yaml::Error,
    },
    #[error("OSV does not support package language `{0}`")]
    UnsupportedLanguage(String),
    #[error("could not query OSV: {0}")]
    Request(#[from] reqwest::Error),
    #[error("OSV returned HTTP {0}")]
    HttpStatus(u16),
    #[error("OSV response was invalid: {0}")]
    ParseResponse(#[from] serde_json::Error),
    #[error("lockfile `{path}` must contain a YAML mapping")]
    InvalidLockMapping { path: PathBuf },
}

#[derive(Serialize)]
struct QueryBatch {
    queries: Vec<OsvQuery>,
}

#[derive(Serialize)]
struct OsvQuery {
    package: OsvPackage,
    version: String,
}

#[derive(Serialize)]
struct OsvPackage {
    name: String,
    ecosystem: &'static str,
}

#[derive(Deserialize)]
struct BatchResponse {
    #[serde(default)]
    results: Vec<BatchResult>,
}

#[derive(Deserialize)]
struct BatchResult {
    #[serde(default)]
    vulns: Vec<OsvVulnerability>,
}

#[derive(Deserialize)]
struct OsvVulnerability {
    id: String,
    summary: Option<String>,
}

pub fn refresh_lockfile(path: impl AsRef<Path>, manifest_id: &str) -> Result<(), DoctorError> {
    let path = path.as_ref();
    if manifest_id.trim().is_empty() {
        return Err(DoctorError::ReadLockfile {
            path: path.to_path_buf(),
            source: std::io::Error::other("hardware snapshot manifest_id is empty"),
        });
    }

    let lock_contents =
        std::fs::read_to_string(path).map_err(|source| DoctorError::ReadLockfile {
            path: path.to_path_buf(),
            source,
        })?;
    let mut lock: serde_yaml::Value =
        serde_yaml::from_str(&lock_contents).map_err(|source| DoctorError::ParseLockfile {
            path: path.to_path_buf(),
            source,
        })?;
    let mapping = lock
        .as_mapping_mut()
        .ok_or_else(|| DoctorError::InvalidLockMapping {
            path: path.to_path_buf(),
        })?;
    mapping.insert(
        serde_yaml::Value::String("manifest_id".to_owned()),
        serde_yaml::Value::String(manifest_id.to_owned()),
    );
    let rewritten = serde_yaml::to_string(&lock).map_err(|source| DoctorError::ParseLockfile {
        path: path.to_path_buf(),
        source,
    })?;
    std::fs::write(path, rewritten).map_err(|source| DoctorError::ReadLockfile {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

pub fn scan_lockfile(path: impl AsRef<Path>) -> Result<Vec<Vulnerability>, DoctorError> {
    let path = path.as_ref();
    let contents = fs::read_to_string(path).map_err(|source| DoctorError::ReadLockfile {
        path: path.to_path_buf(),
        source,
    })?;
    let lockfile: Lockfile =
        serde_yaml::from_str(&contents).map_err(|source| DoctorError::ParseLockfile {
            path: path.to_path_buf(),
            source,
        })?;
    scan_lock(&lockfile)
}

pub fn scan_lock(lockfile: &Lockfile) -> Result<Vec<Vulnerability>, DoctorError> {
    scan_lock_at(lockfile, OSV_QUERY_BATCH_URL)
}

fn scan_lock_at(lockfile: &Lockfile, endpoint: &str) -> Result<Vec<Vulnerability>, DoctorError> {
    let client = Client::builder()
        .user_agent(concat!("ground/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()?;
    let mut findings = Vec::new();

    for dependencies in lockfile.dependencies.chunks(QUERY_BATCH_SIZE) {
        let queries = dependencies
            .iter()
            .map(|dependency| {
                Ok(OsvQuery {
                    package: OsvPackage {
                        name: dependency.package.clone(),
                        ecosystem: osv_ecosystem(&dependency.language)?,
                    },
                    version: dependency.version.clone(),
                })
            })
            .collect::<Result<Vec<_>, DoctorError>>()?;
        let response = client.post(endpoint).json(&QueryBatch { queries }).send()?;
        if !response.status().is_success() {
            return Err(DoctorError::HttpStatus(response.status().as_u16()));
        }
        let results: BatchResponse = response.json()?;
        if results.results.len() != dependencies.len() {
            return Err(DoctorError::ParseResponse(serde_json::Error::io(
                std::io::Error::other("OSV batch result count did not match query count"),
            )));
        }
        for (dependency, result) in dependencies.iter().zip(results.results) {
            findings.extend(result.vulns.into_iter().map(|vulnerability| Vulnerability {
                package: dependency.package.clone(),
                language: dependency.language.clone(),
                version: dependency.version.clone(),
                id: vulnerability.id,
                summary: vulnerability.summary,
            }));
        }
    }
    Ok(findings)
}

fn osv_ecosystem(language: &str) -> Result<&'static str, DoctorError> {
    match language.to_ascii_lowercase().as_str() {
        "python" | "py" => Ok("PyPI"),
        "javascript" | "js" | "node" => Ok("npm"),
        "rust" | "cargo" => Ok("crates.io"),
        _ => Err(DoctorError::UnsupportedLanguage(language.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::{DoctorError, osv_ecosystem, refresh_lockfile, scan_lock_at};
    use crate::resolver::{LockedDependency, LockedProject, Lockfile};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn maps_supported_languages_to_osv_ecosystems() {
        assert_eq!(osv_ecosystem("python").unwrap(), "PyPI");
        assert_eq!(osv_ecosystem("javascript").unwrap(), "npm");
        assert_eq!(osv_ecosystem("rust").unwrap(), "crates.io");
    }

    #[test]
    fn rejects_unknown_ecosystem_instead_of_skipping_it() {
        assert!(matches!(
            osv_ecosystem("unknown"),
            Err(DoctorError::UnsupportedLanguage(language)) if language == "unknown"
        ));
    }

    #[test]
    fn scans_locked_package_with_osv_batch_protocol() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind OSV fixture");
        let endpoint = format!("http://{}/v1/querybatch", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept OSV request");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            let expected_len = loop {
                let count = stream.read(&mut buffer).expect("read request");
                assert_ne!(count, 0, "client closed before sending request");
                request.extend_from_slice(&buffer[..count]);
                if let Some(header_end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n")
                {
                    let headers = String::from_utf8_lossy(&request[..header_end]);
                    let content_length = headers
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .expect("content length");
                    if request.len() >= header_end + 4 + content_length {
                        break content_length;
                    }
                }
            };
            let response =
                r#"{"results":[{"vulns":[{"id":"GHSA-test","summary":"fixture advisory"}]}]}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            )
            .unwrap();
            expected_len
        });
        let lockfile = Lockfile {
            lockfile_version: 1,
            manifest_id: String::new(),
            project: LockedProject {
                name: "sample".to_owned(),
                version: "1.0.0".to_owned(),
            },
            host_arch: "x86_64".to_owned(),
            runtimes: Vec::new(),
            dependencies: vec![LockedDependency {
                package: "lodash".to_owned(),
                language: "javascript".to_owned(),
                version: "4.17.21".to_owned(),
                sha256: "a".repeat(64),
            }],
        };

        let findings = scan_lock_at(&lockfile, &endpoint).expect("scan OSV fixture");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].id, "GHSA-test");
        assert_eq!(findings[0].package, "lodash");
        assert!(server.join().unwrap() > 0);
    }

    #[test]
    fn refreshes_exact_manifest_id_without_rewriting_packages() {
        let root =
            std::env::temp_dir().join(format!("ground-doctor-refresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create test directory");
        let lock_path = root.join("ground.lock");
        std::fs::write(
            &lock_path,
            "lockfile_version: 1\nmanifest_id: old\nproject:\n  name: sample\n  version: 1.0.0\nhost_arch: x86_64\nruntimes: []\ndependencies:\n- package: lodash\n  language: javascript\n  version: 4.17.21\n  sha256: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
        )
        .expect("write lock fixture");

        refresh_lockfile(&lock_path, "2026-12-10T10:00:00Z_machine-001")
            .expect("refresh exact manifest ID");
        let lock: serde_yaml::Value = serde_yaml::from_str(
            &std::fs::read_to_string(&lock_path).expect("read refreshed lock"),
        )
        .expect("parse refreshed lock");
        assert_eq!(
            lock.get("manifest_id").and_then(|value| value.as_str()),
            Some("2026-12-10T10:00:00Z_machine-001")
        );
        assert_eq!(
            lock.get("dependencies")
                .and_then(|value| value.as_sequence())
                .map(Vec::len),
            Some(1)
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
