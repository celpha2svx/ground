🛩️ Ground Manager: Unified Master Engineering Blueprint (v3.0)

Document Classification: Core Architecture & Implementation Specification
Target System: Unified Environment & Dependency Manager (Rust)
Design Philosophy: Physicalization-First, Zero-Clash, Content-Addressable, Execution-Model Aware.

---

Table of Contents

1. Filesystem Topography
2. The Hardware Manifest (Physicalization Engine)
3. Core Data Models (The DNA)
4. The Global Content-Addressable Store (GCAS)
5. Network Acquisition & Security
6. The Adapter Matrix (Execution Models)
7. Resolution & The Unified Graph
8. Operational Workflows (The Flight Manual)
9. Execution & Isolation (The Runtime)
10. Managed Services (Infrastructure)
11. The Adapter Pattern (Adoption)
12. Implementation Sequence
13. Rules of Engagement for Copilot

---

1. Filesystem Topography (Where Things Live)

Before writing code, we must define the exact physical layout of Ground on the host machine. This is non-negotiable for cross-platform consistency.

1.1 The Ground Home Directory ($GROUND_HOME)

Platform Path
Linux/macOS ~/.ground/
Windows %LOCALAPPDATA%\ground\ (e.g., C:\Users\<User>\AppData\Local\ground\)

1.2 Internal Directory Structure

```text
$GROUND_HOME/
├── ground.toml              # Global user config (mirrors, proxy, telemetry, timeouts)
├── hardware_manifest.json   # The physical ceiling of the host machine (immutable scan result)
├── store/                   # The Global Content-Addressable Store (GCAS)
│   ├── index.sqlite         # DB: Maps (ecosystem, name, version, platform) -> SHA256
│   └── objects/             # Raw artifact storage (named by full hash)
│       ├── ab/              # First 2 chars of SHA256 (filesystem efficiency)
│       │   └── cdef1234...5678
│       └── cd/
├── runtimes/                # Symlinks/Shims to active toolchains in the store
│   ├── python/3.12.1/       # Extracted standalone Python build
│   ├── node/20.10.0/        # Extracted Node.js binary
│   └── rust/1.75.0/         # Rustup toolchain proxy
├── cache/                   # Transient network cache (cleared on `ground clean`)
├── tmp/                     # Staging area for downloads and extractions
└── logs/                    # Execution and diagnostic logs
```

Note on GCAS layout: Heavy artifacts (runtimes, packages) live in store/objects/<prefix>/<full_hash> for content addressing. Human-readable trees (runtimes/python/3.12.1/) are symlinks/pointer manifests that reference the underlying GCAS object. This gives us deduplication and IDE-friendly paths.

1.3 Project Local Directory (.ground/)

```text
my-project/
├── ground.yaml              # The Intent (Developer's source of truth)
├── ground.lock              # The Resolved State (Machine's source of truth)
├── .ground/                 # Local ephemeral state (gitignored)
│   ├── env.sh               # Generated env vars for this project
│   ├── bin/                 # Project-specific shims (python, node, etc.)
│   └── run/                 # PID files, sockets, service data (e.g., pg_data/)
└── src/                     # User code
```

---

2. The Hardware Manifest (Physicalization Engine)

Objective: Accurately map the physical constraints of the host machine. Ground will not guess; it will measure.

Where: $GROUND_HOME/hardware_manifest.json
When: Generated on first ground execution; refreshed via ground doctor.
How: sysinfo + os_info crates, supplemented by direct file/registry reads for edge cases.

2.1 OS & Kernel Detection

· Linux: Parse /etc/os-release for distro/version. Read uname -r for kernel. Check ldd --version for libc (glibc vs. musl).
· macOS: Execute sw_vers; parse output. Check sysctl kern.osrelease.
· Windows: Read registry HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion for build number. Detect MSVC vs. MinGW environment.

2.2 Compute & Instruction Set Detection

· Mechanism: raw-cpuid (x86/x64) or std::arch (ARM) to read CPUID flags.
· Data Captured: Architecture (x86_64, aarch64), physical cores, logical threads, SIMD extensions (AVX2, SSE4.2, NEON).
· Why it matters: If a precompiled binary requires AVX2 and the CPU lacks it, Ground aborts at the Physicalization layer — preventing a cryptic "Illegal Instruction" crash later.

2.3 Network & Storage Profiling

· Storage: Identify filesystem type (NTFS, ext4, APFS) to determine symlink capabilities and case-sensitivity. Measure available space.
· Network: Detect proxy settings (HTTP_PROXY, HTTPS_PROXY). Test DNS resolution speed to select the fastest registry mirror.

2.4 Manifest Schema

```json
{
  "version": "1.0",
  "os": {
    "family": "linux",          // linux, windows, darwin
    "distro": "ubuntu",         // Specific distro or "generic"
    "kernel": "6.8.0-40-generic",
    "libc": "glibc"             // glibc, musl, msvcrt (critical for Compiled/Hybrid)
  },
  "compute": {
    "arch": "x86_64",           // x86_64, aarch64, arm
    "cores": 8,
    "threads": 16,
    "simd": ["avx2", "sse4.2"]  // Determines if optimized binaries can run
  },
  "memory": {
    "total_bytes": 17179869184, // 16GB
    "swap_bytes": 4294967296
  },
  "storage": {
    "ground_path_fs": "ext4",   // Determines symlink vs hardlink capabilities
    "available_bytes": 150000000000
  },
  "network": {
    "has_proxy": false,
    "primary_dns": "1.1.1.1"
  }
}
```

---

3. Core Data Models (The DNA)

These Rust structs define how Ground thinks. They enforce the Execution Model taxonomy.

```rust
// src/models/execution.rs
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ExecutionModel {
    /// Requires a compiler/linker (C, C++, Rust, Go, Swift, Zig)
    /// Ground must manage: toolchain, linker paths, system libs (libc)
    Compiled,

    /// Requires an interpreter engine (Python, JavaScript, Ruby, PHP)
    /// Ground must manage: interpreter binary, script injection, fast startup
    Interpreted,

    /// Requires a Virtual Machine (Java/JVM, C#/.NET, Kotlin)
    /// Ground must manage: JDK/CLR version, bytecode execution, classpath
    Hybrid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeSpec {
    pub name: String,                      // "python", "node", "rust"
    pub version: String,                   // "3.12.1", "20.10.0"
    pub model: ExecutionModel,             // Dictates provisioning strategy
    pub target_triple: Option<String>,     // "x86_64-unknown-linux-gnu" (from Manifest)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Dependency {
    pub ecosystem: String,                 // "pypi", "npm", "crates"
    pub name: String,
    pub version_req: String,               // "^1.2.0", "==2.3.1"
    pub resolved_version: Option<String>,  // Filled by resolver
    pub resolved_hash: Option<String>,     // SHA256 of the artifact
    pub source_url: Option<String>,        // Exact registry URL artifact came from
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectIntent {
    pub name: String,
    pub runtimes: Vec<RuntimeSpec>,
    pub dependencies: Vec<Dependency>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareManifest {
    pub version: String,
    pub os: OsInfo,
    pub compute: ComputeInfo,
    pub memory: MemoryInfo,
    pub storage: StorageInfo,
    pub network: NetworkInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DependencyGraph {
    pub nodes: Vec<Dependency>,
    pub edges: Vec<(String, String)>,      // (parent_ref, child_ref)
}
```

---

4. The Global Content-Addressable Store (GCAS)

Objective: Store every artifact (runtimes, packages, libraries) exactly once, referenced by its cryptographic hash.

4.1 Ingestion Pipeline (How things enter the store)

1. Staging: Download artifact to $GROUND_HOME/tmp/<uuid>.
2. Hashing: Stream the file through a sha2 hasher.
3. Verification: Compare computed hash against the registry's published hash. Mismatch → Quarantine & Alert.
4. Placement: Move file to $GROUND_HOME/store/objects/<first_2_chars>/<full_hash>.
5. Indexing: Insert metadata (ecosystem, name, version, platform, hash, source_url) into index.sqlite.
6. Cleanup: Delete staging file.

4.2 SQLite Schema

```sql
CREATE TABLE objects (
    hash          TEXT PRIMARY KEY,
    ecosystem     TEXT NOT NULL,      -- pypi, npm, crates, runtime
    name          TEXT NOT NULL,
    version       TEXT NOT NULL,
    platform      TEXT,               -- manylinux_x86_64, darwin_arm64, etc.
    source_url    TEXT,
    created_at    TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_lookup ON objects(ecosystem, name, version, platform);
```

4.3 Concurrency & Locking

· Problem: Two terminals running ground add simultaneously might write the same file.
· Solution: OS-level file locking (flock on Linux/macOS, LockFileEx on Windows) on the target hash path during the move. SQLite handles its own WAL (Write-Ahead Logging) concurrency for the index.

4.4 Garbage Collection

· Command: ground clean
· Logic: Scan all ground.lock files in known project directories → build a "referenced hashes" set. Iterate index.sqlite. Any hash not in the set is deleted from disk and DB. Also clears cache/ and tmp/.

---

5. Network Acquisition & Security

Objective: Fetch artifacts reliably, bypass network bottlenecks, and ensure supply-chain integrity.

5.1 The Fetcher Engine

· Stack: reqwest with rustls (modern TLS), tokio for async I/O.
· Connection Pooling: Global pool of keep-alive connections to registries (PyPI, npm, crates.io) to avoid TCP handshake overhead for multi-package downloads.
· Resumability: If a download drops mid-stream, read Content-Length and use HTTP Range headers to resume from the exact byte.

5.2 Registry Fallbacks & Mirrors

· If the primary registry (e.g., pypi.org) times out (threshold: 3000ms), the Fetcher switches to the mirror configured in $GROUND_HOME/ground.toml (e.g., pypi.tuna.tsinghua.edu.cn).

5.3 Provenance & Signatures

· For ecosystems that support it (Sigstore for npm/PyPI), Ground downloads the signature bundle and verifies it using cosign logic before hashing the payload.
· If a registry does not publish a hash (rare), Ground computes it and pins it in ground.lock. Subsequent downloads must match, preventing supply-chain tampering.

5.4 Offline Mode

· If the network is down, Ground checks index.sqlite. If the hash is present, it proceeds. Otherwise it fails fast: "❌ Offline: Artifact <hash> not in local GCAS."

---

6. The Adapter Matrix (Execution Models)

Objective: Provision runtimes and resolve dependencies based on the physical nature of the language.

6.1 Interpreted Languages (Python, Node.js, Ruby, PHP)

· Physical Need: An execution engine (binary) and a memory heap.
· Provisioning:
  · Python: Do not compile from source. Download pre-built standalone binaries from python-build-standalone (Astral/Indygreg). Extract to GCAS.
  · Node.js: Download official .tar.gz / .zip from nodejs.org/dist. Extract to GCAS.
· Dependency Resolution: Invoke native tools in isolated mode — pip-compile (via uv or pip-tools) or npm install --package-lock-only. Parse their output into the unified Ground Graph. Download exact wheels/tarballs, hash, store in GCAS.

6.2 Compiled Languages (Rust, C/C++, Go, Swift)

· Physical Need: Toolchain (compiler, linker, stdlibs) and CPU-specific target triples.
· Provisioning:
  · Rust: Download rustup components (rust-std, rustc) for the specific target triple. Store in GCAS.
  · C/C++: Detect host compiler (GCC/Clang). If missing/wrong version, download standalone LLVM/Clang binaries to GCAS.
· Dependency Resolution:
  · Rust: Run cargo metadata --format-version 1. Parse JSON for the exact tree and Git commit hashes.
  · C/C++: Parse CMakeLists.txt / conanfile.txt via conan in graph-only mode.
  · Crucial: Ground manages the source code of compiled dependencies in GCAS, but compilation happens in the project's isolated target/ or build/.

6.3 Hybrid / Bytecode Languages (Java, C#, Kotlin)

· Physical Need: A VM (JVM/CLR) and bytecode archives (JARs/DLLs).
· Provisioning:
  · Java: Download JDK archives from Adoptium (Eclipse Temurin). Extract to GCAS.
  · C#: Download .NET SDK installers/scripts. Extract portable runtime to GCAS.
· Dependency Resolution: Parse pom.xml / build.gradle. Invoke Maven/Gradle in offline-resolution mode to generate a dependency tree. Download JARs to GCAS.

---

7. Resolution & The Unified Graph

Objective: Solve the "Dependency Hell" matrix across multiple languages in a single project.

7.1 The Solver Engine

1. Ingest: Read ground.yaml.
2. Fan-Out: Pass requirements to the respective Adapters (Python Adapter, Node Adapter, …).
3. Conflict Detection:
   · Namespace Isolation: requests (Python) and request (Node) do not conflict.
   · System Library Clashes: If Python requires libssl.so.1.1 and Rust requires libssl.so.3, Ground flags a Fatal Physical Conflict if they must share the same LD_LIBRARY_PATH.
   · Resolution: Ground forces isolation (Phase 9) or requires one project to statically link the conflicting library.
4. Lockfile Generation: Write ground.lock containing the exact SHA256 of every artifact, the exact registry URL it came from, and the OS/Arch it was resolved for.

7.2 Sample ground.yaml and ground.lock

```yaml
# ground.yaml — The Intent
name: my-project
runtimes:
  - name: python
    version: "3.12.1"
  - name: node
    version: "20.10.0"
dependencies:
  - ecosystem: pypi
    name: requests
    version_req: "^2.31.0"
  - ecosystem: npm
    name: express
    version_req: "^4.18.0"
```

```json
// ground.lock — The Truth
{
  "resolved_for": { "os": "linux", "arch": "x86_64", "libc": "glibc" },
  "artifacts": [
    {
      "ecosystem": "pypi",
      "name": "requests",
      "version": "2.31.0",
      "hash": "a1b2c3d4...",
      "source_url": "https://files.pythonhosted.org/..."
    }
  ]
}
```

---

8. Operational Workflows (The Flight Manual)

8.1 ground init (The Empty Folder)

Trigger: User runs ground init in a directory with no code files.

1. Scan: Check current directory — no package.json, Cargo.toml, or requirements.txt.
2. Prompt: Interactive CLI (dialoguer crate).
   · "Select primary language: [1] Python [2] Node.js [3] Rust"
   · "Select version (Default: Latest Stable):"
3. Intent Generation: Build in-memory ProjectIntent from user input.
4. Manifest Check: Read hardware_manifest.json. If user selected Rust, check compute.arch matches available Rust toolchains.
5. Provisioning Trigger: RuntimeProvider::provision():
   · Fetch official standalone binary URL.
   · Download to $GROUND_HOME/tmp/temp_xyz.
   · Verify SHA-256 against the registry's known-good hash.
   · Move to store/objects/<prefix>/<hash>; create runtimes/python/3.12.1/ symlink tree.
   · Index in index.sqlite.
6. File Generation: Write ground.yaml and initial ground.lock.
7. Output: "✅ Environment ready. Python 3.12.1 linked. Start coding."

8.2 ground adopt (Migration from existing projects)

Trigger: User runs ground adopt in a directory containing package.json / requirements.txt / Cargo.toml.

1. Scan: Detect known manifests via adapters.
2. Inspect Mode: Run each adapter read-only (detect() + import()), producing a proposed ProjectIntent.
3. Diff & Confirm: Print proposed ground.yaml + diff. Ask for confirmation.
4. Resolve: Parse existing lockfiles (package-lock.json, Cargo.lock), map to ground.lock.
5. Ingest: Move / hardlink artifacts into GCAS.
6. Crucial Safety: Do not delete original package.json / requirements.txt. Ground acts as a wrapper. Originals are backed up (.ground/backups/), not deleted — safe rollback guaranteed.

8.3 ground add <pkg>

Trigger: User runs ground add requests in a Python project.

1. Context Detection: Read ground.yaml. See runtimes: [name: python]. Infer ecosystem = pypi.
2. Resolution:
   · Query https://pypi.org/pypi/requests/json.
   · Parse releases dict.
   · Match version_req; filter by manifest.os.family and manifest.compute.arch (selecting py3-none-any.whl or the correct manylinux wheel).
3. Acquisition: Download .whl to $GROUND_HOME/tmp/. Compute SHA-256.
4. GCAS Deduplication: Query index.sqlite. If hash exists → skip download. Otherwise move to store/objects/a1/b2c3...; insert record.
5. Locking: Update ground.yaml + ground.lock with resolved_version and resolved_hash. Regenerate .ground/env.sh and shims.

8.4 ground run <file>

Trigger: User runs ground run src/main.py.

1. Validation: Read ground.lock. Verify all resolved_hash values exist in store/objects/. If missing → ground sync first.
2. Environment Construction: Build an isolated environment in memory; do not modify the global system PATH.
3. Isolation Execution (platform-specific): See Phase 9.
4. Teardown: Process exits — no leftover global state, no venv/ folders created.

---

9. Execution & Isolation (The Runtime)

Objective: Run code exactly as specified, without leaking state to the host OS or other projects.

9.1 The Shim Layer (.ground/bin/)

When a user types python main.py inside a Ground project, they invoke .ground/bin/python — not the system Python.

Shim logic:

1. Read .ground/env.sh to get the exact GCAS hash for this project's Python.
2. Set PYTHONPATH to the GCAS dependency dirs for this project.
3. Execute the real binary: $GROUND_HOME/store/objects/<hash>/bin/python main.py.

9.2 Linux Isolation (bubblewrap)

```bash
bwrap \
  --ro-bind / / \                     # Read-only host filesystem
  --bind $GROUND_HOME/store/objects /deps \  # Mount GCAS read-only
  --bind ./src /app/src \             # Mount project code read-write
  --tmpfs /tmp \                      # Isolated temp
  --unshare-net \                     # Block network (unless permitted)
  --die-with-parent \                 # Kill process if Ground dies
  /deps/<hash>/bin/python main.py
```

9.3 macOS / Windows

· macOS: sandbox-exec with a custom profile restricting writes to the project dir and GCAS.
· Windows: Job Objects to group processes; strict env-var injection (PATH, PYTHONPATH) since Windows lacks native lightweight namespaces. Environment variables are prepended only for the spawned process, never globally.

---

10. Managed Services (Infrastructure)

If ground.yaml specifies a service such as postgres: 15:

1. Check GCAS for the Postgres 15 binary; ingest if missing.
2. Initialize data dir at .ground/run/pg_data.
3. Spawn postgres on a dynamically assigned free local port (e.g., 54321).
4. Inject DATABASE_URL=postgresql://localhost:54321 into the project's env.
5. On ground down, send SIGTERM to the PID stored in .ground/run/pg.pid.

---

11. The Adapter Pattern (Adoption)

Ground does not rewrite npm or pip. It wraps them via Adapters to enable adoption of existing projects.

```rust
// src/adapters/mod.rs
pub trait EcosystemAdapter {
    /// Can this adapter handle the files in this directory?
    fn detect(&self, project_path: &Path) -> bool;

    /// Read existing files and convert to Ground's ProjectIntent.
    fn import(&self, project_path: &Path) -> Result<ProjectIntent>;

    /// Resolve dependencies using native logic (or direct API).
    fn resolve(&self, intent: &ProjectIntent) -> Result<Vec<Dependency>>;
}

// Example: Node adapter
impl EcosystemAdapter for NodeAdapter {
    fn detect(&self, path: &Path) -> bool {
        path.join("package.json").exists()
    }

    fn import(&self, path: &Path) -> Result<ProjectIntent> {
        // Reads package.json, extracts "engines.node", extracts "dependencies".
        // Returns ProjectIntent with ExecutionModel::Interpreted.
        todo!()
    }

    fn resolve(&self, intent: &ProjectIntent) -> Result<Vec<Dependency>> {
        // Runs `npm install --package-lock-only` in isolation,
        // parses package-lock.json into Vec<Dependency>.
        todo!()
    }
}
```

Rule: When ground adopt is run, adapters read existing lockfiles (package-lock.json, Cargo.lock), map to ground.lock, and move artifacts into GCAS. Originals are backed up, not deleted — safe rollback.

---

12. Implementation Sequence (The Assembly Line)

Do not skip phases. Each phase must compile and pass tests before moving to the next.

Phase Deliverable Verification
1. Foundation models crate: HardwareManifest, ProjectIntent, ExecutionModel enum, DependencyGraph. hardware crate populates manifest via sysinfo / os_info and serializes to JSON. Unit test: manifest round-trips and reflects real host values.
2. GCAS store crate: SQLite schema, ingestion pipeline (download → hash → move), file locking, dedup lookup. Unit test: save file by hash, retrieve by hash, idempotent re-ingest.
3. Init / Empty Folder cli crate: interactive wizard, RuntimeProvider::provision() that downloads standalone Python/Node binaries into GCAS. Integration test: ground init yields runnable Python/Node in a temp dir.
4. Resolver & Add PyPI + npm JSON API fetchers, connected to GCAS. Generates ground.lock. Test: ground add requests produces lock with a verifiable SHA-256.
5. Execution Backend runner crate: shim generation, env-var injection, Linux bubblewrap command builder. Test: ground run executes with no host state leakage.
6. Adoption adapters crate: EcosystemAdapter trait + package.json / requirements.txt importers. Test: ground adopt on a sample Node project yields a valid lock + backups.
7. Wiring cli crate: full clap surface for init, add, sync, run, adopt, clean, doctor, down. Full end-to-end on a sample polyglot project.

---

13. Rules of Engagement for Copilot

1. No Magic: Never write "handle the dependency." Specify which API is called, what is parsed, and where it is saved.
2. Rust Idiomatic: Use Result<T, E>, thiserror for diagnostics, serde for all YAML/JSON handling. No unwrap() in library code.
3. Test-Driven: Every adapter and store function must have a unit test using tempfile for temporary directories.
4. Phased, not Big-Bang: Feed prompts one phase at a time. Each phase must compile before the next begins.
5. Determinism: Any operation that resolves versions must be reproducible from ground.lock alone, with zero network calls when artifacts are cached.

Suggested Prompt Sequence

· Prompt 1: "Initialize the Rust workspace. Create the models crate defining HardwareManifest, ProjectIntent, ExecutionModel (Compiled / Interpreted / Hybrid), and DependencyGraph. Include serde derives."
· Prompt 2: "Implement the hardware crate. Populate HardwareManifest using sysinfo and os_info; serialize to $GROUND_HOME/hardware_manifest.json."
· Prompt 3: "Implement the store crate (GCAS). SQLite schema, ingestion pipeline (download → hash → move), file-locking, dedup lookup."
· Prompt 4: "Implement the adapters crate. Start with PythonAdapter: download python-build-standalone to GCAS, extract, and run pip-compile to resolve deps."
· Prompt 5: "Implement the runner crate. Shim generation and Linux bubblewrap command builder."
· Prompt 6: "Wire it all together in cli using clap. Implement init, add, sync, run, adopt, clean, doctor, down."

---