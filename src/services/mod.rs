use crate::config::{GroundConfig, ManagedService};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub struct ServiceStatus {
    pub name: String,
    pub endpoint: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("unsupported {kind} engine `{engine}`; supported engines are PostgreSQL and Redis")]
    UnsupportedEngine { kind: &'static str, engine: String },
    #[error("required executable `{0}` was not found on PATH")]
    MissingExecutable(String),
    #[error("installed {service} version {actual} does not match configured version {required}")]
    VersionMismatch {
        service: String,
        required: String,
        actual: String,
    },
    #[error("could not run `{command}`: {message}")]
    Command { command: String, message: String },
    #[error("port {port} is already in use on localhost")]
    PortInUse { port: u16 },
    #[error("configured PostgreSQL data directory `{path}` is not an initialized cluster")]
    InvalidPostgresData { path: PathBuf },
    #[error("Ground-managed PostgreSQL credentials are missing at `{path}`")]
    MissingPostgresCredentials { path: PathBuf },
    #[error("service `{name}` did not become ready at {endpoint} within {timeout}s")]
    ReadinessTimeout {
        name: String,
        endpoint: String,
        timeout: u64,
    },
    #[error("could not access `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not generate a secure PostgreSQL password: {0}")]
    Random(String),
}

pub fn start(
    config: &GroundConfig,
    project_dir: impl AsRef<Path>,
) -> Result<Vec<ServiceStatus>, ServiceError> {
    let project_dir = project_dir.as_ref();
    let mut started = Vec::new();

    if let Some(database) = &config.infrastructure.database {
        match database.engine.to_ascii_lowercase().as_str() {
            "postgres" | "postgresql" => started.push(start_postgres(database, project_dir)?),
            engine => {
                return Err(ServiceError::UnsupportedEngine {
                    kind: "database",
                    engine: engine.to_owned(),
                });
            }
        }
    }

    if let Some(cache) = &config.infrastructure.cache {
        match cache.engine.to_ascii_lowercase().as_str() {
            "redis" => started.push(start_redis(cache, project_dir)?),
            engine => {
                return Err(ServiceError::UnsupportedEngine {
                    kind: "cache",
                    engine: engine.to_owned(),
                });
            }
        }
    }
    Ok(started)
}

pub fn stop(
    config: &GroundConfig,
    project_dir: impl AsRef<Path>,
) -> Result<Vec<String>, ServiceError> {
    let project_dir = project_dir.as_ref();
    let mut stopped = Vec::new();

    if let Some(database) = &config.infrastructure.database {
        match database.engine.to_ascii_lowercase().as_str() {
            "postgres" | "postgresql" => {
                let data_dir = service_data_dir(database, project_dir, "postgres");
                if data_dir.join("PG_VERSION").is_file()
                    && command_succeeds(
                        "pg_ctl",
                        [
                            "status".into(),
                            "-D".into(),
                            data_dir.as_os_str().to_owned(),
                        ],
                    )?
                {
                    run_checked(
                        "pg_ctl",
                        [
                            "stop".into(),
                            "-D".into(),
                            data_dir.as_os_str().to_owned(),
                            "-m".into(),
                            "fast".into(),
                            "-w".into(),
                        ],
                    )?;
                    stopped.push("PostgreSQL".to_owned());
                }
            }
            engine => {
                return Err(ServiceError::UnsupportedEngine {
                    kind: "database",
                    engine: engine.to_owned(),
                });
            }
        }
    }

    if let Some(cache) = &config.infrastructure.cache {
        match cache.engine.to_ascii_lowercase().as_str() {
            "redis" => {
                let pid_path = project_dir.join(".ground/services/redis.pid");
                if redis_process_is_managed(&pid_path, cache.port) {
                    run_checked(
                        "redis-cli",
                        [
                            "-h".into(),
                            "127.0.0.1".into(),
                            "-p".into(),
                            cache.port.to_string().into(),
                            "shutdown".into(),
                        ],
                    )?;
                    stopped.push("Redis".to_owned());
                }
            }
            engine => {
                return Err(ServiceError::UnsupportedEngine {
                    kind: "cache",
                    engine: engine.to_owned(),
                });
            }
        }
    }
    Ok(stopped)
}

fn start_postgres(
    service: &ManagedService,
    project_dir: &Path,
) -> Result<ServiceStatus, ServiceError> {
    verify_service_version("pg_ctl", "PostgreSQL", &service.version)?;
    let data_dir = service_data_dir(service, project_dir, "postgres");
    if data_dir.join("PG_VERSION").is_file()
        && command_succeeds(
            "pg_ctl",
            [
                "status".into(),
                "-D".into(),
                data_dir.as_os_str().to_owned(),
            ],
        )?
    {
        wait_for_service("PostgreSQL", service.port)?;
        return Ok(ServiceStatus {
            name: "PostgreSQL".to_owned(),
            endpoint: format!("127.0.0.1:{}", service.port),
        });
    }
    ensure_port_free(service.port)?;
    let ground_dir = project_dir.join(".ground/services");
    fs::create_dir_all(&ground_dir).map_err(|source| io_error(&ground_dir, source))?;
    let credentials_path = ground_dir.join("postgres.env");
    let log_path = ground_dir.join("postgres.log");

    if !data_dir.join("PG_VERSION").is_file() {
        if data_dir.exists()
            && fs::read_dir(&data_dir)
                .map_err(|source| io_error(&data_dir, source))?
                .next()
                .is_some()
        {
            return Err(ServiceError::InvalidPostgresData { path: data_dir });
        }
        fs::create_dir_all(&data_dir).map_err(|source| io_error(&data_dir, source))?;
        let password = generate_password()?;
        let password_file = ground_dir.join(format!("postgres-pass-{}.tmp", std::process::id()));
        write_secret_file(&password_file, password.as_bytes())?;
        let init_result = run_checked(
            "initdb",
            [
                "-D".into(),
                data_dir.as_os_str().to_owned(),
                "-U".into(),
                "ground".into(),
                "--auth-local=trust".into(),
                "--auth-host=scram-sha-256".into(),
                "--pwfile".into(),
                password_file.as_os_str().to_owned(),
            ],
        );
        let _ = fs::remove_file(&password_file);
        init_result?;
        let url = format!(
            "GROUND_DATABASE_URL=postgresql://ground:{password}@127.0.0.1:{}/ground\n",
            service.port
        );
        write_secret_file(&credentials_path, url.as_bytes())?;
    } else if !credentials_path.is_file() {
        return Err(ServiceError::MissingPostgresCredentials {
            path: credentials_path,
        });
    }

    run_checked(
        "pg_ctl",
        [
            "start".into(),
            "-D".into(),
            data_dir.as_os_str().to_owned(),
            "-o".into(),
            format!("-h 127.0.0.1 -p {}", service.port).into(),
            "-l".into(),
            log_path.as_os_str().to_owned(),
            "-w".into(),
            "-t".into(),
            "30".into(),
        ],
    )?;
    wait_for_service("PostgreSQL", service.port)?;
    Ok(ServiceStatus {
        name: "PostgreSQL".to_owned(),
        endpoint: format!("127.0.0.1:{}", service.port),
    })
}

fn start_redis(
    service: &ManagedService,
    project_dir: &Path,
) -> Result<ServiceStatus, ServiceError> {
    verify_service_version("redis-server", "Redis", &service.version)?;
    let data_dir = service_data_dir(service, project_dir, "redis");
    let ground_dir = project_dir.join(".ground/services");
    fs::create_dir_all(&ground_dir).map_err(|source| io_error(&ground_dir, source))?;
    fs::create_dir_all(&data_dir).map_err(|source| io_error(&data_dir, source))?;
    let pid_path = ground_dir.join("redis.pid");
    let log_path = ground_dir.join("redis.log");
    if redis_process_is_managed(&pid_path, service.port) {
        wait_for_service("Redis", service.port)?;
        return Ok(ServiceStatus {
            name: "Redis".to_owned(),
            endpoint: format!("127.0.0.1:{}", service.port),
        });
    }
    ensure_port_free(service.port)?;

    run_checked(
        "redis-server",
        [
            "--bind".into(),
            "127.0.0.1".into(),
            "--protected-mode".into(),
            "yes".into(),
            "--port".into(),
            service.port.to_string().into(),
            "--dir".into(),
            data_dir.as_os_str().to_owned(),
            "--daemonize".into(),
            "yes".into(),
            "--pidfile".into(),
            pid_path.as_os_str().to_owned(),
            "--logfile".into(),
            log_path.as_os_str().to_owned(),
        ],
    )?;
    wait_for_service("Redis", service.port)?;
    Ok(ServiceStatus {
        name: "Redis".to_owned(),
        endpoint: format!("127.0.0.1:{}", service.port),
    })
}

fn service_data_dir(service: &ManagedService, project_dir: &Path, name: &str) -> PathBuf {
    service
        .storage_path
        .as_ref()
        .map(|path| {
            if path.is_absolute() {
                path.clone()
            } else {
                project_dir.join(path)
            }
        })
        .unwrap_or_else(|| project_dir.join(format!(".ground/services/{name}-data")))
}

fn ensure_port_free(port: u16) -> Result<(), ServiceError> {
    TcpListener::bind(("127.0.0.1", port))
        .map(|_| ())
        .map_err(|_| ServiceError::PortInUse { port })
}

fn verify_service_version(
    executable: &str,
    service_name: &str,
    required: &str,
) -> Result<(), ServiceError> {
    let output = Command::new(executable)
        .arg("--version")
        .output()
        .map_err(|source| {
            if source.kind() == io::ErrorKind::NotFound {
                ServiceError::MissingExecutable(executable.to_owned())
            } else {
                ServiceError::Command {
                    command: executable.to_owned(),
                    message: source.to_string(),
                }
            }
        })?;
    if !output.status.success() {
        return Err(ServiceError::Command {
            command: executable.to_owned(),
            message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let version = extract_version(&stdout);
    if !version_matches(required, &version) {
        return Err(ServiceError::VersionMismatch {
            service: service_name.to_owned(),
            required: required.to_owned(),
            actual: version,
        });
    }
    Ok(())
}

fn extract_version(output: &str) -> String {
    output
        .split_whitespace()
        .map(|part| part.trim_start_matches("v="))
        .find(|part| {
            part.chars()
                .next()
                .is_some_and(|character| character.is_ascii_digit())
        })
        .unwrap_or_default()
        .to_owned()
}

fn version_matches(required: &str, actual: &str) -> bool {
    actual == required
        || actual
            .strip_prefix(required)
            .is_some_and(|suffix| suffix.starts_with('.') || suffix.starts_with('-'))
}

fn wait_for_service(name: &str, port: u16) -> Result<(), ServiceError> {
    let endpoint = format!("127.0.0.1:{port}");
    let address = resolve_address(&endpoint)?;
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    while Instant::now() < deadline {
        if TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(200));
    }
    Err(ServiceError::ReadinessTimeout {
        name: name.to_owned(),
        endpoint,
        timeout: STARTUP_TIMEOUT.as_secs(),
    })
}

fn resolve_address(address: &str) -> Result<std::net::SocketAddr, ServiceError> {
    address
        .to_socket_addrs()
        .map_err(|source| io_error(address, source))?
        .next()
        .ok_or_else(|| ServiceError::Command {
            command: address.to_owned(),
            message: "could not resolve localhost address".to_owned(),
        })
}

fn run_checked<const N: usize>(
    executable: &str,
    args: [std::ffi::OsString; N],
) -> Result<(), ServiceError> {
    let output = Command::new(executable)
        .args(args)
        .output()
        .map_err(|source| {
            if source.kind() == io::ErrorKind::NotFound {
                ServiceError::MissingExecutable(executable.to_owned())
            } else {
                ServiceError::Command {
                    command: executable.to_owned(),
                    message: source.to_string(),
                }
            }
        })?;
    if !output.status.success() {
        return Err(ServiceError::Command {
            command: executable.to_owned(),
            message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(())
}

fn command_succeeds<const N: usize>(
    executable: &str,
    args: [std::ffi::OsString; N],
) -> Result<bool, ServiceError> {
    let output = Command::new(executable)
        .args(args)
        .output()
        .map_err(|source| {
            if source.kind() == io::ErrorKind::NotFound {
                ServiceError::MissingExecutable(executable.to_owned())
            } else {
                ServiceError::Command {
                    command: executable.to_owned(),
                    message: source.to_string(),
                }
            }
        })?;
    Ok(output.status.success())
}

fn redis_process_is_managed(pid_path: &Path, port: u16) -> bool {
    let Ok(pid) = fs::read_to_string(pid_path) else {
        return false;
    };
    let Ok(pid) = pid.trim().parse::<u32>() else {
        return false;
    };
    #[cfg(target_os = "linux")]
    {
        let command_path = PathBuf::from(format!("/proc/{pid}/cmdline"));
        let Ok(command_line) = fs::read(command_path) else {
            return false;
        };
        let arguments: Vec<String> = command_line
            .split(|byte| *byte == 0)
            .filter(|argument| !argument.is_empty())
            .map(|argument| String::from_utf8_lossy(argument).into_owned())
            .collect();
        is_redis_command(&arguments, port)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (pid, port);
        false
    }
}

fn is_redis_command(arguments: &[String], port: u16) -> bool {
    arguments
        .iter()
        .any(|argument| argument == "redis-server" || argument.ends_with("/redis-server"))
        && arguments
            .windows(2)
            .any(|pair| pair[0] == "--port" && pair[1] == port.to_string())
}

fn generate_password() -> Result<String, ServiceError> {
    let mut random = [0_u8; 32];
    getrandom::getrandom(&mut random).map_err(|error| ServiceError::Random(error.to_string()))?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn write_secret_file(path: &Path, contents: &[u8]) -> Result<(), ServiceError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|source| io_error(path, source))?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .map_err(|source| io_error(path, source))
}

fn io_error(path: impl AsRef<Path>, source: io::Error) -> ServiceError {
    ServiceError::Io {
        path: path.as_ref().to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::{ServiceError, is_redis_command, service_data_dir, version_matches};
    use crate::config::ManagedService;
    use std::path::Path;

    #[test]
    fn resolves_relative_service_storage_under_project() {
        let service = ManagedService {
            engine: "redis".to_owned(),
            version: "7.2".to_owned(),
            port: 6379,
            storage_path: Some("data/cache".into()),
        };
        assert_eq!(
            service_data_dir(&service, Path::new("/tmp/app"), "redis"),
            Path::new("/tmp/app/data/cache")
        );
    }

    #[test]
    fn unsupported_service_engine_has_specific_error() {
        let error = ServiceError::UnsupportedEngine {
            kind: "database",
            engine: "mysql".to_owned(),
        };
        assert!(error.to_string().contains("PostgreSQL and Redis"));
    }

    #[test]
    fn service_version_match_respects_component_boundaries() {
        assert!(version_matches("16", "16.3"));
        assert!(version_matches("7.2", "7.2.1"));
        assert!(!version_matches("7.2", "7.20.1"));
    }

    #[test]
    fn redis_ownership_requires_executable_and_configured_port() {
        assert!(is_redis_command(
            &[
                "/usr/bin/redis-server".to_owned(),
                "--port".to_owned(),
                "6379".to_owned()
            ],
            6379
        ));
        assert!(!is_redis_command(
            &[
                "redis-cli".to_owned(),
                "--port".to_owned(),
                "6379".to_owned()
            ],
            6379
        ));
        assert!(!is_redis_command(
            &[
                "redis-server".to_owned(),
                "--port".to_owned(),
                "6380".to_owned()
            ],
            6379
        ));
    }
}
