# Ground V3 Implementation and Deployment Plan

**Status date:** 2026-12-08
**Purpose:** Living implementation checklist and audit record for bringing the current prototype toward the v3 blueprint and a supportable release.
**Rule:** Check an item only when its code, tests, and documented behavior agree. A passing compile alone is not completion.

## Project Goal

Ground is a project environment and dependency orchestration layer. It should safely understand existing projects, coordinate native ecosystem tools, manage runtimes and artifacts through a verified content-addressable store, and run projects reproducibly within explicit host and hardware constraints. Its architecture must accept new languages and package ecosystems without turning language support into a closed list of special cases.

Execution model, ecosystem, build system, runtime provider, and platform target are separate concepts. For example, Kotlin may use a JVM or native compiler; C and C++ projects can use CMake, Meson, Conan, vcpkg, or system packages. Adapters should preserve native semantics rather than reimplement every ecosystem's solver.

## Current Baseline

The repository is one Rust binary crate with modules under `src/`; there are no separate models or adapters crates yet. The initial v3 audit baseline was 30 passing tests; after completing Phase 0 the verified baseline is 39 passing tests, with clean formatting and strict Clippy with the known `clippy::iter-kv-map` warning in hardware scanning exempted. Re-run these gates after changes; do not treat this historical result as proof of the current tree.

| Area | Current state | V3 gap |
|---|---|---|
| CLI | `init`, `add`, `sync`, `run`, `up`, `down`, `doctor` exist | No `adopt`, `clean`, or `test`; no documented stable CLI compatibility policy |
| Project intent | `ground.yaml` stores project, runtimes, direct dependencies, infrastructure, scripts | No `ExecutionModel`; dependency fields do not capture ecosystem, version requirement, resolved pin, or source |
| Hardware | Linux-oriented CPU, memory, OS, storage, and network scan | Schema differs from v3; no canonical global manifest, refresh/version policy, complete macOS/Windows implementation, or broad hardware enforcement |
| GCAS | SHA-256 object storage, SQLite package index, language-aware key, legacy index migration, audit | Flat object layout; no global path abstraction, platform/source metadata, locking/WAL policy, durable quarantine, or garbage collection |
| Acquisition | PyPI, npm, crates.io metadata/download paths; checksum verification; exact acquired version | No mirrors, resumability, offline policy, signature/provenance verification, shared connection pool, or broad artifact/platform selection |
| Resolution | Direct dependencies looked up in GCAS and written to a lockfile | No transitive graph, dependency constraints, native solver adapters, full platform identity, or lockfile schema migration |
| Adoption | Runtime inference from a few project files | No adapter trait, read-only inspection, lockfile import, diff/confirmation, backup, rollback, or bridge mode |
| Runtime and execution | Host Python/Node/Rust; Linux bubblewrap for child execution; service URL injection | No runtime installation, shims, GCAS dependency installation/linking, network/resource policy, Rust compile isolation, macOS/Windows isolation, or additional languages |
| Services | Host PostgreSQL/Redis tools, configured ports, data paths, readiness and stop logic | Not bundled/provisioned; not live-tested on this host; dynamic ports, supervision, robust failure rollback, cross-platform behavior, and service policy remain |
| Doctor/security | Hardware output, CAS audit, OSV query for locked direct dependencies | Hardware path/schema mismatch; no full graph scan, policy/severity controls, machine-readable report, SBOM, signatures, or complete provenance |
| Delivery | Local `cargo` project | No CI matrix, supported-platform contract, signed artifacts, installer validation, upgrade/migration policy, or release process |

## Locked Decisions and v3 Alignment

The eight architecture decisions are binding in `DECISIONS.md`. This plan implements that record; the old “resolve these contradictions” approach is replaced as follows:

- **D1 – immutable manifests:** canonical snapshots live at `$GROUND_HOME/manifests/<ISO8601_Timestamp>_<MachineUUID>.json`; lockfiles and resolution cite `manifest_id`.
- **D2 – intent/native lockfiles:** `ground.yaml` is intent, native files remain preserved and are authoritative in Bridge Mode, and `ground.lock` is Ground's resolved truth. Managed Mode must be explicit.
- **D3 – filesystem paths:** use the central Ground Home resolver; Windows never derives paths from `HOME`.
- **D4 – adapters:** ecosystem and runtime adapters are versioned capabilities rather than central language hard-coding.
- **D5 – lock format:** migrate to strict YAML `lockfile_version: "1.0"` with full graph, manifest reference, provenance, target, and adapter metadata.
- **D6 – isolation:** levels are explicit and fail-closed; Windows Job Objects are not labeled as filesystem or network isolation on their own.
- **D7 – hardware:** collect and persist raw measurements plus provenance; no NVMe/network-type inference.
- **D8 – services:** v1 provisions portable services in GCAS and does not rely on host package-managed PostgreSQL/Redis binaries.

## Working Agreements

- Implement one phase at a time; each phase must meet its exit gate before the next is considered complete.
- Preserve user files and native manifests. Adoption starts read-only, then presents a diff and requires explicit confirmation before writing.
- Use typed models and structured parsers. Keep registry, runtime, ecosystem, and isolation backends behind narrow interfaces.
- Every downloaded executable or package is size-limited, staged, hash-verified, and atomically published. Never execute an unverified artifact.
- Resolve deterministically from the lockfile and cached artifacts; make offline behavior explicit.
- Test library code without `unwrap()` on user-controlled input. Tests use isolated temporary roots and local fixture servers, not the user's global store.
- Keep release claims tied to a published OS/architecture/capability matrix.

## Phase 0: Architecture Contract and Repository Baseline

**State:** [x] Complete

- [x] Add `DECISIONS.md` checks to architecture review; do not reopen D1-D8 in implementation code without a decision amendment.
- [x] Define v3 project-intent and lockfile schemas, including migration to `lockfile_version: "1.0"`, `manifest_id`, package dependency children, adapter metadata, and the current `ground.yaml` shape.
- [x] Define identifiers: language, ecosystem, package, artifact, runtime, execution model, platform triple, and source.
- [x] Define adapter lifecycle: detect, inspect/import, resolve, fetch/verify, install/link, execute; specify which operations may write or execute subprocesses.
- [x] Define bridge/adopt/managed modes and what each may read, write, preserve, back up, or roll back.
- [x] Establish support policy for registry outages, offline operation, unsupported platforms, and unavailable sandbox capabilities.
- [x] Capture baseline `cargo test`, `cargo fmt --check`, Clippy, and CLI help; note host-only prerequisites separately.

**Exit gate:** schemas and compatibility decisions are approved in-repository; current tests pass unchanged; each future phase has an explicit supported-platform scope.

## Phase 1: Core Models and Schema Evolution

**State:** [x] Complete

- [x] Add typed `ExecutionModel` (`Compiled`, `Interpreted`, `Hybrid`) and runtime capability metadata.
- [x] Add `RuntimeSpec`, `ProjectIntent`, dependency requirement/resolution models, artifact provenance, platform identity, and graph node/edge models.
- [x] Separate ecosystem IDs (for example `pypi`, `npm`, `crates`) from language/runtime IDs (`python`, `node`, `rust`).
- [x] Add schema version fields and validated conversions between legacy config/lock formats and v3.
- [x] Add structured diagnostic codes and actionable error context without leaking credentials or full proxy URLs.
- [x] Add round-trip, invalid-input, unknown-field/forward-compatibility, and migration fixtures.

**Exit gate:** old project files load or receive a deliberate migration diagnostic; model round trips are deterministic; no unsupported ecosystem is silently discarded.

## Phase 2: Ground Home and Physicalization

**State:** [ ] Partial (Linux immutable snapshots and exact lock refresh verified; macOS/Windows and target predicates remain)

- [x] Implement cross-platform `GroundHome` resolution (D3) with `GROUND_HOME` override and secure directory creation.
- [x] Create immutable manifest snapshots only under `$GROUND_HOME/manifests/` (D1, D7); do not maintain a mutable canonical hardware manifest in implementation paths.
- [x] Align the Linux serialized snapshot schema to v3 (schema version, OS/libc, arch/SIMD, memory bytes, storage filesystem/available bytes, proxy/DNS metadata).
- [ ] Implement macOS and Windows hardware detection behind platform modules; Linux is verified and unsupported fields remain explicit unknowns.
- [x] Add snapshot refresh semantics, atomic create-new writes, exact manifest-ID lock refresh, and host smoke coverage.
- [ ] Check declared target triples and required SIMD/libc/OS constraints with enforceable predicates before runtime selection or execution.
- [ ] Complete cross-platform serialization fixtures, mocked platform probes, and macOS/Windows host smoke scans.

**Exit gate:** each supported platform produces a valid versioned manifest; refresh is intentional and atomic; compatibility failures identify the exact unmet requirement.

## Phase 3: GCAS V3, Integrity, and Concurrency

**State:** [ ] Partial (hash store, SQLite index, migration, and audit exist)

- [ ] Move to `$GROUND_HOME/store/index.sqlite` and sharded `objects/<first-two-hash-chars>/<full-hash>` paths with a migration from the current flat layout.
- [ ] Replace or evolve package table into artifact/object metadata keyed by hash with ecosystem, name, version, platform, source URL, artifact kind, and creation time.
- [ ] Enable SQLite WAL, busy timeout, schema migrations, and transactional object-index publication.
- [ ] Add cross-process per-hash locking (platform abstraction); make duplicate concurrent ingestion idempotent.
- [ ] Implement staged ingestion under `$GROUND_HOME/tmp`, fsync, atomic placement, checksum verification, and quarantine metadata on mismatch.
- [ ] Add safe object read/link APIs; verify referenced bytes before execution or installation.
- [ ] Implement `ground clean` only after a reference index exists: discover configured/registered projects, parse lockfiles, dry-run by default, protect active references, then transactionally remove unreachable objects and expired temp/cache files.
- [ ] Test crash points, concurrent ingestion, index/object disagreement, corruption, missing objects, migration, permissions, and dry-run deletion plans.

**Exit gate:** no partial index/object states after failures; concurrent duplicate ingestion is safe; clean can prove every deletion is unreferenced and offers a reviewable dry run.

## Phase 4: Fetcher, Mirrors, Offline Mode, and Provenance

**State:** [ ] Partial (blocking HTTP acquisition/checksum verification exists for three registries)

- [ ] Add a process-wide HTTP client/pool and configurable timeout, proxy, concurrency, and size limits.
- [ ] Parse `$GROUND_HOME/ground.toml` for registry/mirror configuration and redact secrets in diagnostics.
- [ ] Implement per-registry primary/mirror fallback with checksum equality enforced across sources.
- [ ] Add resumable downloads only where server Range/ETag semantics are verified; otherwise restart safely.
- [ ] Add offline mode that consults GCAS before any request and fails with the missing artifact identity.
- [ ] Retain exact metadata URL, artifact URL, checksum algorithm/value, timestamp, and registry identity in the lock/provenance record.
- [ ] Establish signature/provenance verification policy per ecosystem; implement only verified formats and clearly report unavailable signatures.
- [ ] Add local HTTP fixture tests for retry, timeout, mirror, range, checksum mismatch, oversized body, malformed metadata, offline cache hit/miss.

**Exit gate:** online and offline behavior is deterministic; registry or mirror bytes are never trusted without expected digest verification; no credentials appear in logs.

## Phase 5: Ecosystem Adapters and Full Dependency Graph

**State:** [ ] Partial (direct metadata acquisition for PyPI/npm/crates.io; no adapter contract or full graph)

- [ ] Add versioned `EcosystemAdapter` and `RuntimeProvider` traits (D4); implement `inspect()`, `resolve()`, and `provision_runtime()` with capability/version declarations and no hidden writes in detect/inspect.
- [ ] Implement Python, npm, and Cargo adapters first, using native solvers (`uv`/pip-compatible resolver, npm lock tooling, `cargo metadata`) where required.
- [ ] Resolve version requirements, transitive dependencies, optional/peer/dev dependencies, platform markers, features, workspace/path/Git sources, and target triples according to each native ecosystem's semantics.
- [ ] Select compatible wheels/native artifacts using OS, architecture, ABI, libc, and Python/Node/runtime constraints; store source archives where compilation is intended.
- [ ] Normalize the native graph into Ground nodes/edges while retaining native identity and metadata; detect cycles and ecosystem-scoped conflicts.
- [ ] Record exact resolved graph, source URL, hashes, runtime/toolchain, and target in `ground.lock`; sort deterministically.
- [ ] Make `ground sync` fetch/install only lock-pinned artifacts and perform zero resolution network calls when lock and cache suffice.
- [ ] Test with representative real-world fixture projects, lockfile changes, optional dependencies, platform markers, and offline clean-cache/warm-cache scenarios.

**Exit gate:** full graphs reproduce from lockfile on a clean cache; unsupported dependency forms fail with adapter-specific explanations; same package names in different ecosystems remain independent.

## Phase 6: Existing-Project Inspection, Adoption, and Rollback

**State:** [ ] Not started (inference only; no `adopt` command)

- [ ] Add `ground inspect` with read-only adapter detection and a report of all discovered manifests, lockfiles, runtimes, and ambiguous ownership.
- [ ] Add `ground adopt --dry-run` (D2). Native files remain preserved; bridge/managed mode is explicit, and the command proposes `ground.yaml`, normalized lock state, file actions, and a diff without modifying the project.
- [ ] Implement importers for `package.json` plus npm lock formats, Python `pyproject.toml`/requirements and supported lock formats, and Cargo manifests/lockfiles.
- [ ] For mixed projects, import all detected ecosystems and require explicit resolution of ambiguous/conflicting project metadata.
- [ ] Add explicit bridge mode (native managers remain active) and managed mode (Ground takes responsibility for sync/run); never infer takeover silently.
- [ ] On confirmed adopt, preserve originals; write backups/transaction journal under `.ground/backups`; apply changes atomically and offer tested rollback.
- [ ] Do not modify or delete native files by default. Document exactly which files each mode reads or writes.
- [ ] Test dry-run purity using file hashes, cancellation, partial failure rollback, backup restore, existing user edits, and polyglot fixtures.

**Exit gate:** a user can preview every change, cancel with no changes, adopt supported projects, and return to the original state with verified rollback.

## Phase 7: Runtime Provisioning and Init Wizard

**State:** [ ] Not started (init writes a minimal file; run uses host runtimes)

- [ ] Add `ground init` scanning for empty/existing project state and interactive/non-interactive modes.
- [ ] Add runtime providers for Python standalone distributions, official Node releases, and a defined Rust toolchain strategy; record source, platform, license, checksum/signature, and extraction metadata.
- [ ] Resolve runtime distributions by exact version, OS, architecture, ABI/libc, and required components; verify before extraction.
- [ ] Extract safely (path traversal, symlink, file-count, and size protections), store by content hash, and create runtime pointers/shims without copying duplicates.
- [ ] Add runtime install/list/remove commands with reference checks and no silent replacement of user-installed runtimes.
- [ ] Generate initial lock and local environment metadata; make latest-version selection resolve to an exact pin immediately.
- [ ] Test init in empty, detected, ambiguous, offline, low-storage, and pre-existing manifest cases.

**Exit gate:** an initialized project can run using the selected Ground-managed runtime without relying on a host installation; interrupted setup can resume or roll back cleanly.

## Phase 8: Execution Shims, Environments, and Isolation

**State:** [ ] Partial (Python/Node/Rust host execution and Linux bubblewrap path exist)

- [ ] Execute only lock-selected runtimes and dependencies (D5, D6); generate `.ground/bin` shims and per-project environment descriptions.
- [ ] Install/link dependencies from verified CAS into an isolated environment without mutating global PATH or user package directories.
- [ ] Require `ground.lock`; check every referenced hash and runtime before launch, with a precise `ground sync` remediation message.
- [ ] Complete Linux bubblewrap policy: read-only host roots, project-only writable mounts, read-only dependency/runtime mounts, protected secrets, configurable network access, and process lifetime control.
- [ ] Add resource controls for memory/CPU/process count where supported and report capability limits explicitly.
- [ ] Decide Rust compile isolation; compile in the project build area using a managed toolchain and sandboxed build processes.
- [ ] Implement macOS and Windows backends or explicitly defer support with safe fail-closed errors; test on actual CI runners.
- [ ] Add hybrid JVM/.NET execution and compiled C/C++/Go/Swift adapters as separately gated capabilities.
- [ ] Test environment leakage, path traversal, symlink escape, home/credential visibility, network policy, child-process cleanup, non-UTF8 args, and exit-code forwarding.

**Exit gate:** execution uses only locked artifacts; tests prove no undeclared host runtime/dependency leakage; platform support claims match tested isolation guarantees.

## Phase 9: Managed Services Lifecycle

**State:** [ ] Partial (host-installed PostgreSQL/Redis start/stop logic exists; no live daemon test on current host)

- [ ] Implement the locked v1 GCAS-provisioned portable-service contract (D8); remove any documented requirement for host package-managed PostgreSQL/Redis binaries.
- [ ] Resolve versions from lock/runtime provider; allocate free local ports safely and persist selected endpoints.
- [ ] Write credentials with platform-appropriate restrictive ACLs; never expose secrets in status/errors/logs.
- [ ] Track process identity, PID, executable, data directory, and ownership to prevent stopping unrelated services.
- [ ] Ensure startup rollback stops every service already started if a later service fails; make start/stop idempotent and recover stale state.
- [ ] Add readiness checks at protocol level (PostgreSQL/Redis handshake), health/status, logs, restart policy, and data retention semantics.
- [ ] Inject service URLs only into project child environments; avoid secret exposure through global state.
- [ ] Test real PostgreSQL and Redis on CI, port conflicts, stale PIDs, startup failure rollback, credential permissions, custom data paths, and repeated up/down.

**Exit gate:** service operations are idempotent, ownership-safe, secret-safe, recoverable, and tested against real supported service versions.

## Phase 10: Doctor, Supply-Chain Policy, and SBOM

**State:** [ ] Partial (hardware scan, GCAS integrity audit, OSV lookup for current lock)

- [ ] Store hardware manifest in canonical Ground Home and report whether it is stale or incompatible with lock target.
- [ ] Audit every lock-referenced artifact, runtime, signature/provenance record, and installed link.
- [ ] Query vulnerability sources for the full transitive graph; add configurable severity thresholds, exception expiry, offline cache, and clear exit-code policy.
- [ ] Emit human-readable and machine-readable JSON/SARIF reports.
- [ ] Generate SPDX or CycloneDX SBOMs from the resolved graph with artifact hashes and source metadata.
- [ ] Verify supported signatures/provenance and document trusted roots/key rotation; never imply signatures were checked when unavailable.
- [ ] Add diagnostics for compatibility failures, disk/memory constraints, stale manifests, damaged caches, and unsupported capabilities.
- [ ] Test advisory response errors, stale/offline advisory data, malformed lockfiles, false-positive policy overrides, and report determinism.

**Exit gate:** doctor audits the locked graph and runtime supply chain, produces stable machine-readable output, and distinguishes “no findings” from “could not check.”

## Phase 11: CLI, Configuration, and User Workflows

**State:** [ ] Partial (current command subset is wired)

- [ ] Implement stable commands: `init`, `inspect`, `adopt`, `add`, `sync`, `run`, `up`, `down`, `doctor`, `clean`, and `test` or explicitly remove unsupported commands from blueprint claims.
- [ ] Add global configuration (`ground.toml`), `GROUND_HOME`, verbosity, offline mode, mirrors, proxy, timeout, and resource policies.
- [ ] Support consistent config/lock paths and project-root discovery; avoid commands silently assuming a current-directory file when flags are supported elsewhere.
- [ ] Add non-interactive/CI modes, deterministic output, structured diagnostics, and stable exit codes.
- [ ] Document bridge vs managed behavior, supported ecosystems, requirements, data locations, migration, rollback, and known limitations.
- [ ] Test CLI end-to-end in temporary projects and isolated Ground Homes, including interruption and repeated commands.

**Exit gate:** documented command examples run as written; CLI behavior is stable and scriptable; all file writes are reviewable and covered by tests.

## Phase 12: Compatibility, Reliability, and Performance Gates

**State:** [ ] Not started

- [ ] Build a support matrix by OS, architecture, libc/ABI, filesystem, execution model, ecosystem, and runtime version.
- [ ] Add CI for Linux x86_64/aarch64, macOS supported architectures, and Windows architectures as they are claimed.
- [ ] Add locked fixture projects for each adapter and a mixed-language project; test adoption, offline sync, execution, services, doctor, clean, and rollback.
- [ ] Add property/fuzz tests for manifest parsing, lock parsing, archive extraction, path normalization, and adapter inputs.
- [ ] Add concurrency/crash tests for GCAS, migration tests across every supported schema, and process cleanup tests.
- [ ] Benchmark cold/warm acquisition, hashing, graph resolution, startup time, memory use, store deduplication, and concurrent operations against native tools.
- [ ] Add dependency/license audits, secret scanning, SBOM for Ground itself, and security review of subprocess and archive boundaries.
- [ ] Define deprecation, lock migration, backward compatibility, and data recovery policies.

**Exit gate:** every claimed capability is covered in CI; reliability/performance budgets and known limitations are published; no unreviewed security-critical warnings remain.

## Phase 13: Packaging and Deployment

**State:** [ ] Not started

- [ ] Define supported release targets and minimum OS/kernel/toolchain prerequisites from tested CI.
- [ ] Produce reproducible release binaries for each target; record source commit, build environment, dependency lock, and build provenance.
- [ ] Sign release artifacts and publish checksums, SBOM, provenance/attestation, and release notes.
- [ ] Replace or validate the current README install-script URL; publish a versioned installer with signature/checksum verification and rollback-safe upgrades.
- [ ] Package through appropriate channels (for example, GitHub releases and platform package managers) without requiring users to pipe unverified scripts into a shell.
- [ ] Test install, upgrade, downgrade policy, uninstall, permissions, PATH/shim setup, `GROUND_HOME` migration, and preservation of user data on clean VMs.
- [ ] Publish security policy, vulnerability disclosure channel, support policy, compatibility matrix, and release cadence.
- [ ] Run a release candidate against fresh machines, offline machines with seeded cache, existing adopted projects, and upgrade paths.

**Exit gate:** signed artifacts install and upgrade on every claimed platform; release provenance and SBOM are available; rollback and user-data preservation are verified; deployment instructions are reproducible.

## Phase 14: Operational Readiness and Ongoing Audit

**State:** [ ] Not started

- [ ] Define telemetry as opt-in, minimal, documented, and controllable; default to no collection until a reviewed privacy policy exists.
- [ ] Define cache/store retention and cleanup policy, ensuring only demonstrably unreferenced artifacts are collected.
- [ ] Track adapter compatibility against upstream registry/tool changes with scheduled fixtures.
- [ ] Triage security advisories for Ground and its dependencies; publish response SLAs and patched releases.
- [ ] Maintain schema/lockfile migration tests and support at least the documented prior release window.
- [ ] Review this plan at each phase boundary; record completed checkboxes with commit/test evidence and revise scope only through an explicit decision.

**Exit gate:** ownership, maintenance, security response, compatibility, migration, and data-retention responsibilities are assigned and documented.

## Evidence Log

| Date | Phase/item | Evidence | Result |
|---|---|---|---|
| 2026-12-08 | Current prototype baseline | `cargo test`: 30 tests passed after plan creation | Pass |
| 2026-12-08 | Current prototype lint/format | `cargo fmt --check`; `cargo clippy --all-targets -- -D warnings -A clippy::iter-kv-map` | Pass; only the documented hardware iterator lint is exempted |
| 2026-12-08 | Locked architecture decisions | `DECISIONS.md` is the canonical binding record; implementation plan aligned to D1-D8 | Decision record complete |
| 2026-12-09 | Phase 0 architecture contract | `cargo test`: 39 passed; `cargo fmt --check`: pass; strict Clippy pass with only `clippy::iter-kv-map` exempted | Phase 0 complete; later phases remain unchecked |
| 2026-12-09 | Phase 1 core models and schema evolution | `cargo test`: 41 passed; `cargo fmt --check`: pass; strict Clippy pass with only `clippy::iter-kv-map` exempted | Phase 1 complete; later phases remain unchecked |
