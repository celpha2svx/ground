use crate::store::{ContentStore, StoreError};
use base64::Engine;
use reqwest::blocking::{Client, Response};
use serde::Deserialize;
use sha2::{Digest, Sha256, Sha512};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const MAX_ARTIFACT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const BUFFER_SIZE: usize = 64 * 1024;
static NEXT_DOWNLOAD_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub struct AcquiredPackage {
    pub package: String,
    pub language: String,
    pub version: String,
    pub sha256: String,
}

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error(
        "unsupported package language `{0}`; supported languages are python, javascript, and rust"
    )]
    UnsupportedLanguage(String),
    #[error("package name cannot be empty")]
    EmptyPackageName,
    #[error("package `{package}` or version `{version}` was not found in {registry}")]
    NotFound {
        registry: &'static str,
        package: String,
        version: String,
    },
    #[error("registry request to `{url}` failed: {source}")]
    Request {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("registry `{url}` returned HTTP {status}")]
    Http { url: String, status: u16 },
    #[error("registry metadata from `{url}` was invalid: {source}")]
    Metadata {
        url: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("registry metadata for `{package}` has no supported downloadable artifact")]
    NoArtifact { package: String },
    #[error("registry provided no supported integrity checksum for `{package}`")]
    NoChecksum { package: String },
    #[error("downloaded artifact for `{package}@{version}` failed registry checksum verification")]
    IntegrityMismatch { package: String, version: String },
    #[error("artifact for `{package}@{version}` exceeds the 2 GiB download limit")]
    ArtifactTooLarge { package: String, version: String },
    #[error("could not create temporary download `{path}`: {source}")]
    CreateDownload {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not write temporary download `{path}`: {source}")]
    WriteDownload {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[derive(Debug)]
struct Artifact {
    version: String,
    url: String,
    checksum: Checksum,
}

#[derive(Debug)]
enum Checksum {
    Sha256(String),
    Sha512(String),
}

struct TempDownload(PathBuf);

impl TempDownload {
    fn create() -> Result<Self, RegistryError> {
        loop {
            let id = NEXT_DOWNLOAD_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("ground-download-{}-{id}.tmp", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Self(path)),
                Err(source) if source.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(source) => return Err(RegistryError::CreateDownload { path, source }),
            }
        }
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDownload {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn acquire(
    store: &ContentStore,
    language: &str,
    package: &str,
    requested_version: Option<&str>,
) -> Result<AcquiredPackage, RegistryError> {
    if package.trim().is_empty() {
        return Err(RegistryError::EmptyPackageName);
    }

    let language = normalize_language(language)?;
    let client = Client::builder()
        .user_agent(concat!("ground/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|source| RegistryError::Request {
            url: "HTTP client".to_owned(),
            source,
        })?;
    let artifact = match language {
        "python" => resolve_pypi(&client, package, requested_version)?,
        "javascript" => resolve_npm(&client, package, requested_version)?,
        "rust" => resolve_crates_io(&client, package, requested_version)?,
        _ => unreachable!("language is normalized above"),
    };

    let temporary = TempDownload::create()?;
    let registry_sha256 = download_and_verify(&client, &artifact, package, temporary.path())?;
    let sha256 = store.put_file(temporary.path())?;
    if sha256 != registry_sha256 {
        return Err(RegistryError::IntegrityMismatch {
            package: package.to_owned(),
            version: artifact.version,
        });
    }
    store.register_package_for(language, package, &artifact.version, &sha256)?;

    Ok(AcquiredPackage {
        package: package.to_owned(),
        language: language.to_owned(),
        version: artifact.version,
        sha256,
    })
}

pub fn normalize_language(language: &str) -> Result<&'static str, RegistryError> {
    match language.to_ascii_lowercase().as_str() {
        "python" | "py" => Ok("python"),
        "javascript" | "js" | "node" => Ok("javascript"),
        "rust" | "cargo" => Ok("rust"),
        _ => Err(RegistryError::UnsupportedLanguage(language.to_owned())),
    }
}

fn resolve_pypi(
    client: &Client,
    package: &str,
    requested_version: Option<&str>,
) -> Result<Artifact, RegistryError> {
    let encoded_package = urlencoding::encode(package);
    let url = match requested_version {
        Some(version) => format!("https://pypi.org/pypi/{encoded_package}/{version}/json"),
        None => format!("https://pypi.org/pypi/{encoded_package}/json"),
    };
    let metadata: PyPiMetadata = fetch_json(client, &url, "PyPI", package, requested_version)?;
    pypi_artifact_from_metadata(metadata, package, requested_version)
}

fn pypi_artifact_from_metadata(
    metadata: PyPiMetadata,
    package: &str,
    requested_version: Option<&str>,
) -> Result<Artifact, RegistryError> {
    let version = metadata.info.version;
    if let Some(requested) = requested_version
        && requested != version
    {
        return Err(RegistryError::NotFound {
            registry: "PyPI",
            package: package.to_owned(),
            version: requested.to_owned(),
        });
    }

    let selected = metadata
        .urls
        .iter()
        .find(|file| file.packagetype == "sdist")
        .or_else(|| {
            metadata
                .urls
                .iter()
                .find(|file| file.filename.ends_with("none-any.whl"))
        })
        .ok_or_else(|| RegistryError::NoArtifact {
            package: package.to_owned(),
        })?;
    Ok(Artifact {
        version,
        url: selected.url.clone(),
        checksum: Checksum::Sha256(selected.digests.sha256.clone()),
    })
}

fn resolve_npm(
    client: &Client,
    package: &str,
    requested_version: Option<&str>,
) -> Result<Artifact, RegistryError> {
    let encoded_package = urlencoding::encode(package);
    let version_path = requested_version.unwrap_or("latest");
    let url = format!("https://registry.npmjs.org/{encoded_package}/{version_path}");
    let metadata: NpmMetadata = fetch_json(client, &url, "npm", package, requested_version)?;
    let checksum = metadata
        .dist
        .integrity
        .as_deref()
        .and_then(parse_npm_integrity)
        .ok_or_else(|| RegistryError::NoChecksum {
            package: package.to_owned(),
        })?;
    Ok(Artifact {
        version: metadata.version,
        url: metadata.dist.tarball,
        checksum,
    })
}

fn resolve_crates_io(
    client: &Client,
    package: &str,
    requested_version: Option<&str>,
) -> Result<Artifact, RegistryError> {
    let encoded_package = urlencoding::encode(package);
    let version = match requested_version {
        Some(version) => version.to_owned(),
        None => {
            let url = format!("https://crates.io/api/v1/crates/{encoded_package}");
            let metadata: CrateSummary = fetch_json(client, &url, "crates.io", package, None)?;
            metadata
                .krate
                .max_stable_version
                .or(metadata.krate.max_version)
                .ok_or_else(|| RegistryError::NotFound {
                    registry: "crates.io",
                    package: package.to_owned(),
                    version: "latest".to_owned(),
                })?
        }
    };

    let url = format!("https://crates.io/api/v1/crates/{encoded_package}/{version}");
    let metadata: CrateVersion = fetch_json(client, &url, "crates.io", package, Some(&version))?;
    let version = metadata.version.num;
    Ok(Artifact {
        url: format!("https://static.crates.io/crates/{encoded_package}/{package}-{version}.crate"),
        version,
        checksum: Checksum::Sha256(metadata.version.checksum),
    })
}

fn fetch_json<T: for<'de> Deserialize<'de>>(
    client: &Client,
    url: &str,
    registry: &'static str,
    package: &str,
    version: Option<&str>,
) -> Result<T, RegistryError> {
    let response = client
        .get(url)
        .send()
        .map_err(|source| RegistryError::Request {
            url: url.to_owned(),
            source,
        })?;
    let response = ensure_success(response, url, registry, package, version)?;
    response.json().map_err(|source| RegistryError::Request {
        url: url.to_owned(),
        source,
    })
}

fn ensure_success(
    response: Response,
    url: &str,
    registry: &'static str,
    package: &str,
    version: Option<&str>,
) -> Result<Response, RegistryError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(RegistryError::NotFound {
            registry,
            package: package.to_owned(),
            version: version.unwrap_or("latest").to_owned(),
        });
    }
    Err(RegistryError::Http {
        url: url.to_owned(),
        status: status.as_u16(),
    })
}

fn parse_npm_integrity(integrity: &str) -> Option<Checksum> {
    integrity
        .split_whitespace()
        .find_map(|value| value.strip_prefix("sha512-"))
        .map(|value| Checksum::Sha512(value.to_owned()))
}

fn download_and_verify(
    client: &Client,
    artifact: &Artifact,
    package: &str,
    temporary_path: &Path,
) -> Result<String, RegistryError> {
    let response = client
        .get(&artifact.url)
        .send()
        .map_err(|source| RegistryError::Request {
            url: artifact.url.clone(),
            source,
        })?;
    let response = ensure_success(
        response,
        &artifact.url,
        "package registry",
        package,
        Some(&artifact.version),
    )?;
    if response
        .content_length()
        .is_some_and(|length| length > MAX_ARTIFACT_BYTES)
    {
        return Err(RegistryError::ArtifactTooLarge {
            package: package.to_owned(),
            version: artifact.version.clone(),
        });
    }

    let mut response = response;
    let mut output =
        File::create(temporary_path).map_err(|source| RegistryError::CreateDownload {
            path: temporary_path.to_path_buf(),
            source,
        })?;
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    let mut total_bytes = 0_u64;
    let mut buffer = [0_u8; BUFFER_SIZE];
    loop {
        let count = response
            .read(&mut buffer)
            .map_err(|source| RegistryError::WriteDownload {
                path: temporary_path.to_path_buf(),
                source,
            })?;
        if count == 0 {
            break;
        }
        total_bytes += count as u64;
        if total_bytes > MAX_ARTIFACT_BYTES {
            return Err(RegistryError::ArtifactTooLarge {
                package: package.to_owned(),
                version: artifact.version.clone(),
            });
        }
        sha256.update(&buffer[..count]);
        sha512.update(&buffer[..count]);
        output
            .write_all(&buffer[..count])
            .map_err(|source| RegistryError::WriteDownload {
                path: temporary_path.to_path_buf(),
                source,
            })?;
    }
    output
        .sync_all()
        .map_err(|source| RegistryError::WriteDownload {
            path: temporary_path.to_path_buf(),
            source,
        })?;

    let sha256 = format!("{:x}", sha256.finalize());
    let sha512 = base64::engine::general_purpose::STANDARD.encode(sha512.finalize());
    let valid = match &artifact.checksum {
        Checksum::Sha256(expected) => sha256.eq_ignore_ascii_case(expected),
        Checksum::Sha512(expected) => sha512 == *expected,
    };
    if !valid {
        return Err(RegistryError::IntegrityMismatch {
            package: package.to_owned(),
            version: artifact.version.clone(),
        });
    }
    Ok(sha256)
}

#[derive(Deserialize)]
struct PyPiMetadata {
    info: PyPiInfo,
    urls: Vec<PyPiFile>,
}

#[derive(Deserialize)]
struct PyPiInfo {
    version: String,
}

#[derive(Deserialize)]
struct PyPiFile {
    filename: String,
    url: String,
    packagetype: String,
    digests: PyPiDigests,
}

#[derive(Deserialize)]
struct PyPiDigests {
    sha256: String,
}

#[derive(Deserialize)]
struct NpmMetadata {
    version: String,
    dist: NpmDist,
}

#[derive(Deserialize)]
struct NpmDist {
    tarball: String,
    integrity: Option<String>,
}

#[derive(Deserialize)]
struct CrateSummary {
    #[serde(rename = "crate")]
    krate: CrateVersions,
}

#[derive(Deserialize)]
struct CrateVersions {
    max_stable_version: Option<String>,
    max_version: Option<String>,
}

#[derive(Deserialize)]
struct CrateVersion {
    version: CrateVersionInfo,
}

#[derive(Deserialize)]
struct CrateVersionInfo {
    num: String,
    checksum: String,
}

#[cfg(test)]
mod tests {
    use super::{Artifact, Checksum, download_and_verify, parse_npm_integrity};
    use reqwest::blocking::Client;
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn npm_integrity_prefers_sha512_from_sri_list() {
        assert!(matches!(
            parse_npm_integrity("sha1-old sha512-current"),
            Some(Checksum::Sha512(value)) if value == "current"
        ));
        assert!(parse_npm_integrity("sha1-only").is_none());
    }

    #[test]
    fn pypi_artifact_selection_prefers_source_distribution() {
        let metadata = r#"{
            "info": {"version": "1.2.3"},
            "urls": [
                {"filename":"pkg-1.2.3-py3-none-any.whl","url":"https://files.test/wheel","packagetype":"bdist_wheel","digests":{"sha256":"wheel"}},
                {"filename":"pkg-1.2.3.tar.gz","url":"https://files.test/source","packagetype":"sdist","digests":{"sha256":"source"}}
            ]
        }"#;
        let parsed: super::PyPiMetadata = serde_json::from_str(metadata).unwrap();
        let artifact = super::pypi_artifact_from_metadata(parsed, "pkg", None).unwrap();
        assert_eq!(artifact.url, "https://files.test/source");
        assert!(matches!(artifact.checksum, Checksum::Sha256(value) if value == "source"));
    }

    #[test]
    fn downloaded_bytes_must_match_registry_checksum() {
        let body = b"verified package archive";
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local registry fixture");
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept download request");
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        });

        let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
        let path: PathBuf = std::env::temp_dir().join(format!(
            "ground-registry-test-{}-{id}.tmp",
            std::process::id()
        ));
        let artifact = Artifact {
            version: "1.0.0".to_owned(),
            url: format!("http://{address}/package.tar.gz"),
            checksum: Checksum::Sha256(format!("{:x}", Sha256::digest(body))),
        };

        let checksum = download_and_verify(&Client::new(), &artifact, "sample", &path)
            .expect("verify local archive");
        server.join().unwrap();
        assert_eq!(checksum, format!("{:x}", Sha256::digest(body)));
        assert_eq!(fs::read(&path).unwrap(), body);
        fs::remove_file(path).unwrap();
    }
}
