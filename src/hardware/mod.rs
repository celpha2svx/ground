use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use sysinfo::{DiskKind, Disks, Networks, System};

const BYTES_PER_GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Deserialize, Serialize)]
pub struct HardwareManifest {
    pub identity: Identity,
    pub os: OperatingSystem,
    pub compute: Compute,
    pub memory: Memory,
    pub storage: Storage,
    pub network: Network,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Identity {
    pub machine_id: String,
    pub generated_at: String,
    pub ground_version: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct OperatingSystem {
    pub family: String,
    pub distribution: Option<String>,
    pub version: Option<String>,
    pub kernel: Option<String>,
    pub libc: Option<String>,
    pub shell: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Compute {
    pub arch: String,
    pub cores: usize,
    pub threads: usize,
    pub instruction_sets: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Memory {
    pub total_gb: u64,
    pub swap_enabled: bool,
    pub swap_gb: u64,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Storage {
    pub root_fs_type: Option<String>,
    pub io_speed_class: Option<String>,
    pub available_space_gb: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Network {
    pub dns_resolvers: Vec<String>,
    pub proxy_config: Option<String>,
    pub max_concurrent_connections: u32,
    pub interfaces: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum HardwareError {
    #[error(
        "hardware manifest `{path}` already exists; choose another path to avoid overwriting it"
    )]
    AlreadyExists { path: PathBuf },
    #[error("could not serialize hardware manifest: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("could not create hardware manifest `{path}`: {source}")]
    Create {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not write hardware manifest `{path}`: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub fn scan() -> HardwareManifest {
    let mut system = System::new_all();
    system.refresh_all();

    let threads = system.cpus().len();
    let cores = system.physical_core_count().unwrap_or(threads).max(1);
    let total_memory = system.total_memory();
    let total_swap = system.total_swap();
    let disks = Disks::new_with_refreshed_list();
    let root_disk = disks
        .list()
        .iter()
        .find(|disk| disk.mount_point() == Path::new("/"))
        .or_else(|| disks.list().first());
    let networks = Networks::new_with_refreshed_list();
    let mut interfaces: Vec<String> = networks.iter().map(|(name, _)| name.clone()).collect();
    interfaces.sort();

    HardwareManifest {
        identity: Identity {
            machine_id: machine_id(),
            generated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
            ground_version: env!("CARGO_PKG_VERSION").to_owned(),
        },
        os: OperatingSystem {
            family: env::consts::OS.to_owned(),
            distribution: os_release_value("ID"),
            version: os_release_value("VERSION_ID").or_else(System::os_version),
            kernel: System::kernel_version(),
            libc: libc_version(),
            shell: env::var("SHELL").ok(),
        },
        compute: Compute {
            arch: env::consts::ARCH.to_owned(),
            cores,
            threads,
            instruction_sets: instruction_sets(),
        },
        memory: Memory {
            total_gb: total_memory / BYTES_PER_GIB,
            swap_enabled: total_swap > 0,
            swap_gb: total_swap / BYTES_PER_GIB,
        },
        storage: Storage {
            root_fs_type: root_disk.map(|disk| disk.file_system().to_string_lossy().into_owned()),
            io_speed_class: root_disk.map(|disk| match disk.kind() {
                DiskKind::SSD => "ssd".to_owned(),
                DiskKind::HDD => "hdd".to_owned(),
                DiskKind::Unknown(_) => "unknown".to_owned(),
            }),
            available_space_gb: root_disk.map(|disk| disk.available_space() / BYTES_PER_GIB),
        },
        network: Network {
            dns_resolvers: dns_resolvers(),
            proxy_config: proxy_source(),
            max_concurrent_connections: env::var("GROUND_MAX_CONCURRENT_CONNECTIONS")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(50),
            interfaces,
        },
    }
}

pub fn legacy_from_snapshot(snapshot: &HardwareSnapshot) -> HardwareManifest {
    HardwareManifest {
        identity: Identity {
            machine_id: snapshot.manifest_id.clone(),
            generated_at: snapshot
                .manifest_id
                .split('_')
                .next()
                .unwrap_or(&snapshot.manifest_id)
                .replace('-', ":"),
            ground_version: snapshot.version.clone(),
        },
        os: OperatingSystem {
            family: snapshot.os.family.clone(),
            distribution: snapshot.os.distro.clone(),
            version: None,
            kernel: snapshot.os.kernel.clone(),
            libc: snapshot.os.libc.clone(),
            shell: env::var("SHELL").ok(),
        },
        compute: Compute {
            arch: snapshot.compute.arch.clone(),
            cores: snapshot.compute.cores,
            threads: snapshot.compute.threads,
            instruction_sets: snapshot.compute.simd.clone(),
        },
        memory: Memory {
            total_gb: snapshot.memory.total_bytes / BYTES_PER_GIB,
            swap_enabled: snapshot.memory.swap_bytes > 0,
            swap_gb: snapshot.memory.swap_bytes / BYTES_PER_GIB,
        },
        storage: Storage {
            root_fs_type: snapshot.storage.filesystem.clone(),
            io_speed_class: None,
            available_space_gb: snapshot
                .storage
                .available_bytes
                .map(|value| value / BYTES_PER_GIB),
        },
        network: Network {
            dns_resolvers: snapshot.network.primary_dns.iter().cloned().collect(),
            proxy_config: snapshot.network.has_proxy.then(|| "configured".to_owned()),
            max_concurrent_connections: 50,
            interfaces: Vec::new(),
        },
    }
}

pub fn write_manifest(path: impl AsRef<Path>) -> Result<HardwareManifest, HardwareError> {
    let path = path.as_ref();
    let manifest = scan();
    let contents = serde_json::to_vec_pretty(&manifest)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|source| {
            if source.kind() == std::io::ErrorKind::AlreadyExists {
                HardwareError::AlreadyExists {
                    path: path.to_path_buf(),
                }
            } else {
                HardwareError::Create {
                    path: path.to_path_buf(),
                    source,
                }
            }
        })?;

    let mut writer = BufWriter::new(file);
    writer
        .write_all(&contents)
        .map_err(|source| HardwareError::Write {
            path: path.to_path_buf(),
            source,
        })?;
    writer.flush().map_err(|source| HardwareError::Write {
        path: path.to_path_buf(),
        source,
    })?;

    Ok(manifest)
}

fn machine_id() -> String {
    let raw_id = fs::read_to_string("/etc/machine-id")
        .or_else(|_| fs::read_to_string("/var/lib/dbus/machine-id"))
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(System::host_name)
        .unwrap_or_else(|| "unavailable".to_owned());
    let digest = Sha256::digest(raw_id.as_bytes());
    format!("{:x}", digest)
}

fn os_release_value(key: &str) -> Option<String> {
    let contents = fs::read_to_string("/etc/os-release").ok()?;
    contents.lines().find_map(|line| {
        let (entry_key, value) = line.split_once('=')?;
        (entry_key == key).then(|| value.trim_matches('"').to_owned())
    })
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn libc_version() -> Option<String> {
    let version = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) };
    Some(format!("glibc-{}", version.to_string_lossy()))
}

#[cfg(all(target_os = "linux", target_env = "musl"))]
fn libc_version() -> Option<String> {
    Some("musl".to_owned())
}

#[cfg(not(all(target_os = "linux", any(target_env = "gnu", target_env = "musl"))))]
fn libc_version() -> Option<String> {
    None
}

fn instruction_sets() -> Vec<String> {
    #[cfg(target_arch = "x86_64")]
    {
        let mut sets = Vec::new();
        if std::is_x86_feature_detected!("avx2") {
            sets.push("avx2".to_owned());
        }
        if std::is_x86_feature_detected!("sse4.2") {
            sets.push("sse4.2".to_owned());
        }
        return sets;
    }

    #[cfg(target_arch = "x86")]
    {
        let mut sets = Vec::new();
        if std::is_x86_feature_detected!("avx2") {
            sets.push("avx2".to_owned());
        }
        if std::is_x86_feature_detected!("sse4.2") {
            sets.push("sse4.2".to_owned());
        }
        return sets;
    }

    #[cfg(target_arch = "aarch64")]
    {
        return vec!["neon".to_owned()];
    }

    #[allow(unreachable_code)]
    Vec::new()
}

fn linux_root_rotational() -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        for entry in fs::read_dir("/sys/class/block").ok()?.flatten() {
            let rotational = entry.path().join("queue/rotational");
            if let Ok(value) = fs::read_to_string(rotational) {
                let value = value.trim();
                if value == "0" {
                    return Some(false);
                }
                if value == "1" {
                    return Some(true);
                }
            }
        }
    }
    None
}

fn measured_dns_latency(primary_dns: Option<&String>) -> Option<u64> {
    let address = format!("{}:53", primary_dns?);
    let address = address.parse::<std::net::SocketAddr>().ok()?;
    let start = Instant::now();
    TcpStream::connect_timeout(&address, Duration::from_millis(500)).ok()?;
    Some(start.elapsed().as_millis().min(u64::MAX as u128) as u64)
}

fn dns_resolvers() -> Vec<String> {
    let Ok(contents) = fs::read_to_string("/etc/resolv.conf") else {
        return Vec::new();
    };

    contents
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next() == Some("nameserver"))
                .then(|| fields.next().map(str::to_owned))
                .flatten()
        })
        .collect()
}

fn proxy_source() -> Option<String> {
    [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ]
    .into_iter()
    .find(|name| env::var_os(name).is_some())
    .map(|name| format!("configured via {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_snapshot_is_immutable_and_has_ground_manifest_id() {
        let root =
            std::env::temp_dir().join(format!("ground-snapshot-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let home = crate::paths::GroundHome::from_path(&root).expect("create Ground Home");

        let (first, first_path) = create_snapshot(&home).expect("create first snapshot");
        let first_contents = fs::read_to_string(&first_path).expect("read first snapshot");
        let (second, second_path) = create_snapshot(&home).expect("create second snapshot");

        assert_eq!(first.version, "1.0");
        assert!(!first.manifest_id.is_empty());
        assert_eq!(fs::read_to_string(&first_path).unwrap(), first_contents);
        assert_ne!(first.manifest_id, second.manifest_id);
        assert!(first_path.is_file());
        assert!(second_path.is_file());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scan_populates_required_manifest_sections() {
        let manifest = scan();

        assert!(!manifest.identity.machine_id.is_empty());
        assert!(!manifest.identity.generated_at.is_empty());
        assert!(!manifest.os.family.is_empty());
        assert!(!manifest.compute.arch.is_empty());
        assert!(manifest.compute.threads > 0);
        assert!(manifest.memory.total_gb > 0);
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HardwareSnapshot {
    pub version: String,
    pub manifest_id: String,
    pub os: SnapshotOs,
    pub compute: SnapshotCompute,
    pub memory: SnapshotMemory,
    pub storage: SnapshotStorage,
    pub network: SnapshotNetwork,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SnapshotOs {
    pub family: String,
    pub distro: Option<String>,
    pub kernel: Option<String>,
    pub libc: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SnapshotCompute {
    pub arch: String,
    pub cores: usize,
    pub threads: usize,
    pub simd: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SnapshotMemory {
    pub total_bytes: u64,
    pub swap_bytes: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SnapshotStorage {
    pub filesystem: Option<String>,
    pub available_bytes: Option<u64>,
    pub block_rotational: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SnapshotNetwork {
    pub has_proxy: bool,
    pub primary_dns: Option<String>,
    pub dns_latency_ms: Option<u64>,
}

pub fn create_snapshot(
    home: &crate::paths::GroundHome,
) -> Result<(HardwareSnapshot, PathBuf), HardwareError> {
    let manifest_dir = home.manifests();
    fs::create_dir_all(&manifest_dir).map_err(|source| HardwareError::Create {
        path: manifest_dir.clone(),
        source,
    })?;

    let legacy = scan();
    let timestamp = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let machine_uuid = legacy.identity.machine_id.clone();
    let timestamp_file = timestamp.replace([':', '.'], "-");

    for attempt in 0_u32..1000 {
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!("-{}", attempt)
        };
        let manifest_id = format!("{}_{}{}", timestamp_file, machine_uuid, suffix);
        let path = manifest_dir.join(format!("{}.json", manifest_id));
        let snapshot = HardwareSnapshot {
            version: "1.0".to_owned(),
            manifest_id: manifest_id.clone(),
            os: SnapshotOs {
                family: legacy.os.family.clone(),
                distro: legacy.os.distribution.clone(),
                kernel: legacy.os.kernel.clone(),
                libc: legacy.os.libc.clone(),
            },
            compute: SnapshotCompute {
                arch: legacy.compute.arch.clone(),
                cores: legacy.compute.cores,
                threads: legacy.compute.threads,
                simd: legacy.compute.instruction_sets.clone(),
            },
            memory: SnapshotMemory {
                total_bytes: legacy.memory.total_gb * BYTES_PER_GIB,
                swap_bytes: legacy.memory.swap_gb * BYTES_PER_GIB,
            },
            storage: SnapshotStorage {
                filesystem: legacy.storage.root_fs_type.clone(),
                available_bytes: legacy
                    .storage
                    .available_space_gb
                    .map(|value| value * BYTES_PER_GIB),
                block_rotational: linux_root_rotational(),
            },
            network: SnapshotNetwork {
                has_proxy: legacy.network.proxy_config.is_some(),
                primary_dns: legacy.network.dns_resolvers.first().cloned(),
                dns_latency_ms: measured_dns_latency(legacy.network.dns_resolvers.first()),
            },
        };

        match serde_json::to_vec_pretty(&snapshot) {
            Ok(contents) => match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    let mut writer = BufWriter::new(file);
                    writer
                        .write_all(&contents)
                        .map_err(|source| HardwareError::Write {
                            path: path.clone(),
                            source,
                        })?;
                    writer.flush().map_err(|source| HardwareError::Write {
                        path: path.clone(),
                        source,
                    })?;
                    return Ok((snapshot, path));
                }
                Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(source) => {
                    return Err(HardwareError::Create { path, source });
                }
            },
            Err(source) => return Err(HardwareError::Serialize(source)),
        }
    }

    Err(HardwareError::Create {
        path: manifest_dir,
        source: std::io::Error::other("could not allocate a unique hardware snapshot name"),
    })
}
