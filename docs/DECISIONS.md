# Ground Manager: Critical Decisions (Locked)

**Status:** Locked on 2026-12-08
**Authority:** This record controls implementation. Do not deviate without an explicit decision update here and reassessment of affected implementation-plan phases.

## Decision 1: Manifest Immutability vs Refresh

**Locked decision:**

- Hardware manifests are immutable, versioned snapshots.
- Location: `$GROUND_HOME/manifests/<ISO8601_Timestamp>_<MachineUUID>.json`.
- `ground doctor --refresh` creates a new manifest; it never overwrites an existing snapshot.
- Each `ground.lock` records the `manifest_id` it was resolved against.
- If hardware changes, the user explicitly re-resolves with `ground sync --refresh-manifest`.

**Rationale:** Reproducibility requires identifying the exact hardware snapshot used during resolution.

## Decision 2: Intent vs Native Lockfiles

**Locked decision:**

- `ground.yaml` is high-level, editable user intent.
- Native project files and lockfiles are preserved during adoption and remain authoritative in Bridge Mode.
- `ground.lock` is Ground's resolved truth: the full graph, hashes, and manifest reference.
- Adoption never deletes native files by default.
- Bridge Mode wraps native tools without replacing them.
- Managed Mode gives Ground control; native files become read-only references.

**Rationale:** Non-destructive migration builds trust.

## Decision 3: Filesystem Paths

**Locked decision:**

- `$GROUND_HOME`, when set, takes precedence.
- Linux/macOS default: `~/.ground/`.
- Windows default: `%LOCALAPPDATA%\ground\`.
- Never derive the Windows default from `%USERPROFILE%` or `HOME`.
- Project-local `.ground/` is ephemeral state only and is gitignored.

**Rationale:** Platform conventions matter for user trust.

## Decision 4: Universal Package Support (Adapters)

**Locked decision:**

- Adapters are versioned plugins/modules with declared capabilities.
- Each adapter implements `inspect()`, `resolve()`, and `provision_runtime()` as applicable to its declared capabilities.
- Adapters declare their `ExecutionModel` (`Compiled`, `Interpreted`, or `Hybrid`).
- One language does not imply one package manager; Python may use pip, conda, Poetry, and others.
- Adapter contracts are versioned; breaking changes require migration.

**Rationale:** Extensibility without central hard-coding.

## Decision 5: Lock Format

**Locked decision:**

- `lockfile_version` is the string `"1.0"` for this schema.
- Format is YAML with strict schema validation and backward migrations.
- The lock records `manifest_id` and a complete package graph.
- Each package records `name`, `version`, `ecosystem`, `source_url`, `registry_checksum`, `ground_sha256`, `target_platform`, and child dependency hashes in `dependencies[]`.
- The lock records `adapter_metadata`, including the adapter version used.

**Rationale:** Reproducibility requires complete provenance.

## Decision 6: Isolation Promises

**Locked decision:**

- Fail closed: if requested isolation is unavailable, Ground refuses to run.
- Isolation levels are explicit:
  - **Level 1 (Environment):** process-scoped PATH/environment injection; default on all platforms.
  - **Level 2 (Filesystem):** read-only host and read-write project; Linux uses bubblewrap, macOS uses the selected sandbox backend, and Windows uses the selected Windows isolation backend.
  - **Level 3 (Network):** block external network access unless explicitly allowed; Linux uses a network namespace, with platform-equivalent enforcement elsewhere.
  - **Level 4 (Resources):** CPU/RAM limits where supported; Linux uses cgroups and Windows uses Job Objects.
- Users specify the required level in `ground.yaml`.
- If the OS cannot provide the requested level, return an error rather than falling back.

**Rationale:** Security guarantees must be explicit and enforceable.

**Implementation constraint:** Windows Job Objects provide process grouping/resource controls, not filesystem or network isolation by themselves. Windows Level 2/3 must use an additional mechanism that demonstrably enforces those controls; otherwise those levels are unavailable and must fail closed. Verify the supported macOS sandbox mechanism on each claimed OS release.

## Decision 7: Hardware Fields

**Locked decision:**

- Record raw measured values only; do not infer or guess.
- Measure compute architecture, core/thread counts, and CPUID/SIMD flags using appropriate platform APIs (`sysinfo`, `raw-cpuid`, or `std::arch`).
- Measure total memory and swap bytes via `sysinfo`.
- Measure filesystem type, available bytes, and block-device type using platform-specific APIs; Linux rotational status may use `/sys/block/*/queue/rotational`.
- Measure DNS latency and capture proxy URLs from environment variables, handling/redacting credentials.
- Detect OS/kernel/libc using `os_info` and documented direct platform reads.
- Hardware checks are enforceable predicates with explainable diagnostics.

**Rationale:** Predictability requires measured facts, not assumptions.

## Decision 8: Service Binaries

**Locked decision:**

- V1 uses Ground-provisioned portable service binaries via GCAS; it does not rely on system package managers or host-installed services.
- Provisioned services live under `$GROUND_HOME/services/<engine>/<version>/<platform>/`.
- Download and verify binaries, store artifacts in GCAS by SHA-256, then safely extract to the managed services tree.
- Run services with project-isolated data under `.ground/run/<service>_data/`.
- Manage lifecycle with Ground-owned PID/process metadata.

**Rationale:** Zero-setup requires Ground to own the service stack.

**Implementation constraint:** Before enabling a service provider, define trusted distribution sources, signatures/checksums, supported platforms, licensing, safe extraction rules, and upgrade/data migration policy. A host-tool fallback is not the V1 behavior.

## Change Control

Any proposed deviation must include the affected decision number, technical reason, security/reproducibility impact, migration path, and updates to `IMPLEMENTATION_PLAN.md`. Until approved, implementation follows this record and unsupported guarantees fail closed.
