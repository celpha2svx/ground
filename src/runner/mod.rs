use crate::config::GroundConfig;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeKind {
    Python,
    JavaScript,
    Rust,
}

impl RuntimeKind {
    fn label(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::JavaScript => "javascript",
            Self::Rust => "rust",
        }
    }

    fn executable(self) -> &'static str {
        match self {
            Self::Python => "python3",
            Self::JavaScript => "node",
            Self::Rust => "rustc",
        }
    }

    fn version_args(self) -> &'static [&'static str] {
        match self {
            Self::Python | Self::JavaScript => &["--version"],
            Self::Rust => &["--version"],
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RunnerError {
    #[error("could not read Ground configuration: {0}")]
    Config(#[from] crate::config::ConfigError),
    #[error("run target `{0}` does not exist or is not a file")]
    MissingFile(PathBuf),
    #[error("unsupported run target `{0}`; supported extensions are .py, .js/.mjs/.cjs, and .rs")]
    UnsupportedFile(PathBuf),
    #[error("multiple {runtime} runtimes are declared; keep one version in ground.yaml")]
    DuplicateRuntime { runtime: String },
    #[error("required {runtime} runtime {required} is unavailable; found {actual}")]
    RuntimeVersionMismatch {
        runtime: String,
        required: String,
        actual: String,
    },
    #[error("could not inspect installed runtime `{executable}`: {source}")]
    InspectRuntime {
        executable: String,
        #[source]
        source: std::io::Error,
    },
    #[error("could not run installed runtime `{executable}`: {source}")]
    Spawn {
        executable: String,
        #[source]
        source: std::io::Error,
    },
    #[error("runtime `{executable}` returned an error while checking its version")]
    VersionCommandFailed { executable: String },
    #[error("Rust compilation of `{path}` failed with exit code {status}")]
    CompileFailed { path: PathBuf, status: i32 },
    #[error("program `{path}` exited with status {status}")]
    ProgramFailed { path: PathBuf, status: i32 },
    #[error("could not create Rust build directory `{path}`: {source}")]
    BuildDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not read service credentials `{path}`: {source}")]
    ServiceEnvironment {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not determine the project directory: {0}")]
    CurrentDirectory(#[source] std::io::Error),
    #[error("run target `{0}` is outside the project directory")]
    OutsideProject(PathBuf),
    #[error("required executable `{0}` was not found on PATH")]
    RuntimeNotFound(String),
    #[error("isolated execution requires bubblewrap (`bwrap`): {0}")]
    SandboxUnavailable(String),
}

pub fn run_file(
    config: &GroundConfig,
    file: impl AsRef<Path>,
    args: &[OsString],
) -> Result<i32, RunnerError> {
    let project_dir = std::env::current_dir().map_err(RunnerError::CurrentDirectory)?;
    run_file_in(config, file, args, &project_dir)
}

fn run_file_in(
    config: &GroundConfig,
    file: impl AsRef<Path>,
    args: &[OsString],
    project_dir: &Path,
) -> Result<i32, RunnerError> {
    let file = file.as_ref();
    if !file.is_file() {
        return Err(RunnerError::MissingFile(file.to_path_buf()));
    }
    let project_dir = project_dir
        .canonicalize()
        .map_err(RunnerError::CurrentDirectory)?;
    let file = file
        .canonicalize()
        .map_err(|_| RunnerError::MissingFile(file.to_path_buf()))?;
    let relative_file = file
        .strip_prefix(&project_dir)
        .map_err(|_| RunnerError::OutsideProject(file.clone()))?;
    let kind = runtime_for_file(&file)?;
    let executable = kind.executable();
    check_runtime_version(config, kind)?;

    if kind == RuntimeKind::Rust {
        let build_dir = project_dir.join(".ground/run");
        fs::create_dir_all(&build_dir).map_err(|source| RunnerError::BuildDirectory {
            path: build_dir.clone(),
            source,
        })?;
        let output = build_dir.join(file.file_stem().unwrap_or_default());
        let status = Command::new(executable)
            .arg(&file)
            .arg("-o")
            .arg(&output)
            .status()
            .map_err(|source| RunnerError::Spawn {
                executable: executable.to_owned(),
                source,
            })?;
        if !status.success() {
            return Err(RunnerError::CompileFailed {
                path: file.to_path_buf(),
                status: status_code(status),
            });
        }
        return run_program(config, &output, args, &project_dir);
    }

    let (sandbox_executable, runtime_root) = sandbox_runtime(executable)?;
    let sandbox_file = Path::new("/workspace").join(relative_file);
    let mut sandbox_args = vec![sandbox_file.into_os_string()];
    sandbox_args.extend_from_slice(args);
    run_sandboxed(
        &project_dir,
        &sandbox_executable,
        runtime_root.as_deref(),
        &sandbox_args,
        &service_environment(config, &project_dir)?,
    )
}

fn runtime_for_file(file: &Path) -> Result<RuntimeKind, RunnerError> {
    match file.extension().and_then(|extension| extension.to_str()) {
        Some("py") => Ok(RuntimeKind::Python),
        Some("js" | "mjs" | "cjs") => Ok(RuntimeKind::JavaScript),
        Some("rs") => Ok(RuntimeKind::Rust),
        _ => Err(RunnerError::UnsupportedFile(file.to_path_buf())),
    }
}

fn check_runtime_version(config: &GroundConfig, kind: RuntimeKind) -> Result<(), RunnerError> {
    let mut declared = config.runtimes.iter().filter(|runtime| {
        let name = runtime.name.to_ascii_lowercase();
        match kind {
            RuntimeKind::Python => name == "python",
            RuntimeKind::JavaScript => matches!(name.as_str(), "node" | "javascript" | "js"),
            RuntimeKind::Rust => name == "rust",
        }
    });
    let Some(required) = declared.next() else {
        return Ok(());
    };
    if declared.next().is_some() {
        return Err(RunnerError::DuplicateRuntime {
            runtime: kind.label().to_owned(),
        });
    }

    let executable = kind.executable();
    let output = Command::new(executable)
        .args(kind.version_args())
        .output()
        .map_err(|source| RunnerError::InspectRuntime {
            executable: executable.to_owned(),
            source,
        })?;
    if !output.status.success() {
        return Err(RunnerError::VersionCommandFailed {
            executable: executable.to_owned(),
        });
    }
    let version_output = String::from_utf8_lossy(&output.stdout);
    let version_output = if version_output.trim().is_empty() {
        String::from_utf8_lossy(&output.stderr)
    } else {
        version_output
    };
    let actual = extract_version(&version_output);
    if !version_matches(&required.version, &actual) {
        return Err(RunnerError::RuntimeVersionMismatch {
            runtime: kind.label().to_owned(),
            required: required.version.clone(),
            actual,
        });
    }
    Ok(())
}

fn extract_version(output: &str) -> String {
    output
        .split_whitespace()
        .find(|token| token.chars().any(|character| character.is_ascii_digit()))
        .unwrap_or_default()
        .trim_start_matches('v')
        .to_owned()
}

fn version_matches(required: &str, actual: &str) -> bool {
    actual == required
        || actual
            .strip_prefix(required)
            .is_some_and(|suffix| suffix.starts_with('.') || suffix.starts_with('-'))
}

fn run_program(
    config: &GroundConfig,
    program: &Path,
    args: &[OsString],
    project_dir: &Path,
) -> Result<i32, RunnerError> {
    let relative_program = program
        .strip_prefix(project_dir)
        .map_err(|_| RunnerError::OutsideProject(program.to_path_buf()))?;
    run_sandboxed(
        project_dir,
        &Path::new("/workspace").join(relative_program),
        None,
        args,
        &service_environment(config, project_dir)?,
    )
}

fn service_environment(
    config: &GroundConfig,
    project_dir: &Path,
) -> Result<Vec<(OsString, OsString)>, RunnerError> {
    let mut environment = Vec::new();
    if let Some(database) = &config.infrastructure.database
        && matches!(
            database.engine.to_ascii_lowercase().as_str(),
            "postgres" | "postgresql"
        )
    {
        let path = project_dir.join(".ground/services/postgres.env");
        if path.is_file() {
            let contents =
                fs::read_to_string(&path).map_err(|source| RunnerError::ServiceEnvironment {
                    path: path.clone(),
                    source,
                })?;
            if let Some(url) = contents
                .lines()
                .find_map(|line| line.strip_prefix("GROUND_DATABASE_URL=").map(str::to_owned))
            {
                environment.push(("GROUND_DATABASE_URL".into(), url.clone().into()));
                environment.push(("DATABASE_URL".into(), url.into()));
            }
        }
    }
    if let Some(cache) = &config.infrastructure.cache
        && cache.engine.eq_ignore_ascii_case("redis")
    {
        let url = format!("redis://127.0.0.1:{}/", cache.port);
        environment.push(("GROUND_REDIS_URL".into(), url.clone().into()));
        environment.push(("REDIS_URL".into(), url.into()));
    }
    Ok(environment)
}

#[cfg(target_os = "linux")]
fn sandbox_runtime(executable: &str) -> Result<(PathBuf, Option<PathBuf>), RunnerError> {
    let path = resolve_executable(executable)?;
    if path.starts_with("/usr") || path.starts_with("/bin") {
        return Ok((path, None));
    }

    let binary_directory = path
        .parent()
        .ok_or_else(|| RunnerError::RuntimeNotFound(executable.to_owned()))?;
    let (runtime_root, relative_executable) = if binary_directory
        .file_name()
        .is_some_and(|name| name == "bin")
    {
        (
            binary_directory
                .parent()
                .ok_or_else(|| RunnerError::RuntimeNotFound(executable.to_owned()))?,
            path.strip_prefix(binary_directory.parent().unwrap())
                .expect("runtime executable is within its root"),
        )
    } else {
        (
            binary_directory,
            path.strip_prefix(binary_directory)
                .expect("runtime executable is in its parent"),
        )
    };
    Ok((
        Path::new("/ground-runtime").join(relative_executable),
        Some(runtime_root.to_path_buf()),
    ))
}

#[cfg(target_os = "linux")]
fn resolve_executable(executable: &str) -> Result<PathBuf, RunnerError> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|directory| directory.join(executable))
        .find(|candidate| candidate.is_file())
        .and_then(|path| path.canonicalize().ok())
        .ok_or_else(|| RunnerError::RuntimeNotFound(executable.to_owned()))
}

#[cfg(target_os = "linux")]
fn run_sandboxed(
    project_dir: &Path,
    executable: &Path,
    runtime_root: Option<&Path>,
    args: &[OsString],
    environment: &[(OsString, OsString)],
) -> Result<i32, RunnerError> {
    let bwrap = resolve_executable("bwrap")
        .map_err(|error| RunnerError::SandboxUnavailable(error.to_string()))?;
    let mut command = Command::new(&bwrap);
    command.args([
        "--unshare-user",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--die-with-parent",
        "--new-session",
        "--ro-bind",
        "/usr",
        "/usr",
        "--symlink",
        "usr/bin",
        "/bin",
        "--symlink",
        "usr/lib",
        "/lib",
        "--symlink",
        "usr/lib64",
        "/lib64",
        "--dir",
        "/etc",
    ]);
    if Path::new("/etc/ld.so.cache").is_file() {
        command.args(["--ro-bind", "/etc/ld.so.cache", "/etc/ld.so.cache"]);
    }
    if Path::new("/etc/ssl/certs").is_dir() {
        command.args([
            "--dir",
            "/etc/ssl",
            "--ro-bind",
            "/etc/ssl/certs",
            "/etc/ssl/certs",
        ]);
    }
    for file in ["/etc/hosts", "/etc/resolv.conf"] {
        if Path::new(file).exists() {
            command.args(["--ro-bind", file, file]);
        }
    }
    command.args([
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--dir",
        "/workspace",
        "--bind",
    ]);
    command.arg(project_dir).arg("/workspace");
    if let Some(runtime_root) = runtime_root {
        command
            .args(["--ro-bind"])
            .arg(runtime_root)
            .arg("/ground-runtime");
    }
    let service_secrets = project_dir.join(".ground/services");
    if service_secrets.is_dir() {
        command.args(["--tmpfs", "/workspace/.ground/services"]);
    }
    command
        .args([
            "--chdir",
            "/workspace",
            "--clearenv",
            "--setenv",
            "HOME",
            "/tmp",
        ])
        .args(["--setenv", "TMPDIR", "/tmp"])
        .args(["--setenv", "PATH", "/usr/local/bin:/usr/bin:/bin"]);
    for (key, value) in environment {
        command.arg("--setenv").arg(key).arg(value);
    }
    let status = command
        .arg("--")
        .arg(executable)
        .args(args)
        .status()
        .map_err(|source| RunnerError::Spawn {
            executable: bwrap.display().to_string(),
            source,
        })?;
    Ok(status_code(status))
}

#[cfg(not(target_os = "linux"))]
fn sandbox_runtime(executable: &str) -> Result<(PathBuf, Option<PathBuf>), RunnerError> {
    Err(RunnerError::SandboxUnavailable(format!(
        "isolated execution is not implemented for this platform (runtime: {executable})"
    )))
}

#[cfg(not(target_os = "linux"))]
fn run_sandboxed(
    _project_dir: &Path,
    _executable: &Path,
    _runtime_root: Option<&Path>,
    _args: &[OsString],
    _environment: &[(OsString, OsString)],
) -> Result<i32, RunnerError> {
    Err(RunnerError::SandboxUnavailable(
        "isolated execution is not implemented for this platform".to_owned(),
    ))
}

fn status_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::{RuntimeKind, extract_version, run_file_in, runtime_for_file, version_matches};
    use crate::config::{GroundConfig, Infrastructure, Project};
    use std::fs;
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("ground-runner-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).expect("create test directory");
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn config(infrastructure: Infrastructure) -> GroundConfig {
        GroundConfig {
            schema_version: "1.0".to_owned(),
            mode: crate::models::AdoptionMode::Bridge,
            isolation: crate::models::IsolationLevel::Environment,
            project: Project {
                name: "runner-test".to_owned(),
                version: "0.1.0".to_owned(),
                description: None,
            },
            runtimes: Vec::new(),
            dependencies: Vec::new(),
            infrastructure,
            scripts: Default::default(),
        }
    }

    #[test]
    fn selects_runtime_by_source_extension() {
        assert_eq!(
            runtime_for_file(Path::new("src/main.py")).unwrap(),
            RuntimeKind::Python
        );
        assert_eq!(
            runtime_for_file(Path::new("src/app.mjs")).unwrap(),
            RuntimeKind::JavaScript
        );
        assert_eq!(
            runtime_for_file(Path::new("src/main.rs")).unwrap(),
            RuntimeKind::Rust
        );
    }

    #[test]
    fn compares_runtime_versions_by_requested_prefix_component() {
        assert_eq!(extract_version("Python 3.12.4"), "3.12.4");
        assert_eq!(extract_version("v20.10.0"), "20.10.0");
        assert!(version_matches("3.12", "3.12.4"));
        assert!(!version_matches("3.1", "3.12.4"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn compiles_and_runs_rust_file_with_service_environment() {
        let temp = TestDirectory::new();
        let source = temp.0.join("main.rs");
        fs::write(
            &source,
            "fn main() { if std::env::var(\"REDIS_URL\").as_deref() == Ok(\"redis://127.0.0.1:6379/\") { std::process::exit(7); } }",
        )
        .expect("write Rust source");
        let config = config(Infrastructure {
            database: None,
            cache: Some(crate::config::ManagedService {
                engine: "redis".to_owned(),
                version: "7.2".to_owned(),
                port: 6379,
                storage_path: None,
            }),
        });

        let status = run_file_in(&config, &source, &[], &temp.0).expect("run Rust file");
        assert_eq!(status, 7);
        assert!(temp.0.join(".ground/run/main").is_file());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn runs_python_file_inside_sandbox_with_restricted_home() {
        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_err()
            || std::process::Command::new("bwrap")
                .arg("--version")
                .output()
                .is_err()
        {
            return;
        }
        let temp = TestDirectory::new();
        let source = temp.0.join("main.py");
        fs::write(
            &source,
            "import os\nraise SystemExit(0 if os.environ.get('HOME') == '/tmp' else 9)\n",
        )
        .expect("write Python source");
        let status = run_file_in(&config(Infrastructure::default()), &source, &[], &temp.0)
            .expect("run Python in sandbox");
        assert_eq!(status, 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn runs_node_file_with_runtime_from_user_home_mounted_only() {
        if std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_err()
            || std::process::Command::new("bwrap")
                .arg("--version")
                .output()
                .is_err()
        {
            return;
        }
        let temp = TestDirectory::new();
        let source = temp.0.join("main.js");
        fs::write(
            &source,
            "process.exit(process.env.HOME === '/tmp' ? 0 : 9);\n",
        )
        .expect("write Node source");
        let status = run_file_in(&config(Infrastructure::default()), &source, &[], &temp.0)
            .expect("run Node in sandbox");
        assert_eq!(status, 0);
    }

    #[test]
    fn refuses_run_target_outside_project_root() {
        let temp = TestDirectory::new();
        let outside = temp.0.join("outside.py");
        let project_dir = temp.0.join("project");
        fs::create_dir(&project_dir).expect("create project directory");
        fs::write(&outside, "pass\n").expect("write external source");

        let error = run_file_in(
            &config(Infrastructure::default()),
            &outside,
            &[],
            &project_dir,
        )
        .expect_err("reject external target");
        assert!(matches!(error, super::RunnerError::OutsideProject(_)));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn unsupported_platform_fails_closed_for_isolated_execution() {
        let error = super::run_sandboxed(Path::new("."), Path::new("program"), None, &[], &[])
            .expect_err("refuse unsupported platform isolation");
        assert!(matches!(error, super::RunnerError::SandboxUnavailable(_)));
    }
}
