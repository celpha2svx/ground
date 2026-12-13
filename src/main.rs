use clap::{Parser, Subcommand};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "ground",
    version,
    about = "Unified environment and dependency manager"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Initialize a Ground project in the current directory.
    Init {
        #[arg(long, default_value = "ground.yaml")]
        config: PathBuf,
    },
    /// Add a dependency to ground.yaml.
    Add {
        package: String,
        #[arg(short, long)]
        version: Option<String>,
        #[arg(short, long)]
        language: Option<String>,
        #[arg(long, default_value = "ground.yaml")]
        config: PathBuf,
    },
    /// Run a project file.
    Run {
        file: PathBuf,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Start project infrastructure and runtimes.
    Up,
    /// Stop configured project infrastructure.
    Down,
    /// Inspect the local machine and Ground store.
    Doctor {
        #[arg(short, long, default_value = "hardware_manifest.json")]
        output: PathBuf,
        #[arg(long, default_value = "ground.lock")]
        lockfile: PathBuf,
        #[arg(long)]
        refresh: bool,
    },
    /// Resolve declared dependencies and write ground.lock.
    Sync {
        #[arg(long, default_value = "ground.yaml")]
        config: PathBuf,
        #[arg(long, default_value = "hardware_manifest.json")]
        hardware: PathBuf,
        #[arg(long, default_value = "ground.lock")]
        lockfile: PathBuf,
        #[arg(long)]
        refresh_manifest: bool,
    },
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("ground: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    match cli.command {
        Command::Doctor {
            output: _,
            lockfile,
            refresh,
        } => {
            let home = ground::paths::GroundHome::resolve()?;
            let manifest = if refresh {
                let (snapshot, path) = ground::hardware::create_snapshot(&home)?;
                println!("New immutable hardware snapshot: {}", path.display());
                snapshot
            } else {
                let manifests = home.manifests();
                let mut latest = std::fs::read_dir(&manifests)?
                    .filter_map(|entry| entry.ok())
                    .filter(|entry| {
                        entry
                            .path()
                            .extension()
                            .and_then(|extension| extension.to_str())
                            == Some("json")
                    })
                    .map(|entry| entry.path())
                    .collect::<Vec<_>>();
                latest.sort();
                match latest.pop() {
                    Some(path) => {
                        let contents = std::fs::read_to_string(&path)?;
                        let snapshot = serde_json::from_str(&contents)?;
                        println!("Using hardware snapshot: {}", path.display());
                        snapshot
                    }
                    None => {
                        let (snapshot, path) = ground::hardware::create_snapshot(&home)?;
                        println!("New immutable hardware snapshot: {}", path.display());
                        snapshot
                    }
                }
            };

            println!(
                "Host: {} {} ({} cores, {} GiB RAM)",
                manifest.os.family,
                manifest.compute.arch,
                manifest.compute.cores,
                manifest.memory.total_bytes / 1024 / 1024 / 1024
            );

            let store = ground::store::ContentStore::open_global()?;
            let audit = store.audit()?;
            println!(
                "GCAS: {} indexed packages, {} verified objects, {} missing, {} corrupt, {} unindexed",
                audit.indexed_packages,
                audit.verified_objects,
                audit.missing_objects.len(),
                audit.corrupted_objects.len(),
                audit.unindexed_objects.len()
            );
            for issue in audit
                .missing_objects
                .iter()
                .chain(&audit.corrupted_objects)
                .chain(&audit.unindexed_objects)
            {
                eprintln!("GCAS issue: {issue}");
            }

            let mut vulnerabilities = Vec::new();
            if lockfile.is_file() {
                vulnerabilities = ground::doctor::scan_lockfile(&lockfile)?;
                if vulnerabilities.is_empty() {
                    println!("Vulnerability scan: no known advisories for locked dependencies");
                } else {
                    for vulnerability in &vulnerabilities {
                        eprintln!(
                            "Vulnerability {}: {}:{}@{}{}",
                            vulnerability.id,
                            vulnerability.language,
                            vulnerability.package,
                            vulnerability.version,
                            vulnerability
                                .summary
                                .as_deref()
                                .map(|summary| format!(" ({summary})"))
                                .unwrap_or_default()
                        );
                    }
                }
            } else {
                println!(
                    "Vulnerability scan skipped: no lockfile at {}",
                    lockfile.display()
                );
            }

            if refresh {
                if lockfile.is_file() {
                    ground::doctor::refresh_lockfile(&lockfile, &manifest.manifest_id)?;
                    println!("Refreshed lockfile at {}", lockfile.display());
                } else {
                    println!(
                        "No lockfile at {}; hardware snapshot was created without changing project state",
                        lockfile.display()
                    );
                }
            }

            if !audit.missing_objects.is_empty()
                || !audit.corrupted_objects.is_empty()
                || !vulnerabilities.is_empty()
            {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Sync {
            config,
            hardware,
            lockfile,
            refresh_manifest,
        } => {
            let store = ground::store::ContentStore::open_global()?;
            let lock = if refresh_manifest {
                let home = ground::paths::GroundHome::resolve()?;
                let (snapshot, snapshot_path) = ground::hardware::create_snapshot(&home)?;
                println!(
                    "Resolved against hardware snapshot {}",
                    snapshot.manifest_id
                );
                ground::resolver::sync_from_snapshot(&config, snapshot_path, &lockfile, &store)?
            } else {
                ground::resolver::sync_from_files(&config, &hardware, &lockfile, &store)?
            };
            println!(
                "Locked {} dependencies for {} in {}",
                lock.dependencies.len(),
                lock.project.name,
                lockfile.display()
            );
        }
        Command::Init { config } => {
            let project_name = std::env::current_dir()?
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let created = ground::config::GroundConfig::initialize(&config, project_name)?;
            println!(
                "Initialized {} in {}",
                created.project.name,
                config.display()
            );
        }
        Command::Add {
            package,
            version,
            language,
            config,
        } => {
            let mut project = ground::config::GroundConfig::load(&config)?;
            let language = language
                .or_else(|| project.infer_language(std::env::current_dir().ok()?))
                .ok_or_else(|| {
                    std::io::Error::other(
                        "could not infer package language; provide --language (python, javascript, or rust)",
                    )
                })?;
            let store = ground::store::ContentStore::open_global()?;
            let acquired =
                ground::registry::acquire(&store, &language, &package, version.as_deref())?;
            project.add_dependency(
                ground::config::Dependency {
                    package: acquired.package.clone(),
                    language: acquired.language.clone(),
                    version: acquired.version.clone(),
                },
                &config,
            )?;
            println!(
                "Added {} dependency {}@{} ({})",
                acquired.language, acquired.package, acquired.version, acquired.sha256
            );
        }
        Command::Run { file, args } => {
            let config = ground::config::GroundConfig::load("ground.yaml")?;
            let status = ground::runner::run_file(&config, &file, &args)?;
            return Ok(ExitCode::from(status.clamp(0, 255) as u8));
        }
        Command::Up => {
            let config = ground::config::GroundConfig::load("ground.yaml")?;
            let services = ground::services::start(&config, std::env::current_dir()?)?;
            if services.is_empty() {
                println!("No infrastructure services are configured");
            } else {
                for service in services {
                    println!("Started {} at {}", service.name, service.endpoint);
                }
            }
        }
        Command::Down => {
            let config = ground::config::GroundConfig::load("ground.yaml")?;
            let stopped = ground::services::stop(&config, std::env::current_dir()?)?;
            if stopped.is_empty() {
                println!("No configured services were running");
            } else {
                for service in stopped {
                    println!("Stopped {service}");
                }
            }
        }
    }

    Ok(ExitCode::SUCCESS)
}
