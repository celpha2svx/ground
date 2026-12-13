# Ground Manager

Ground is an experimental Rust project for unified project environments, package acquisition, hardware-aware resolution, and isolated execution. Its architecture and current implementation status are documented in [`docs/archi.md`](docs/archi.md), [`docs/DECISIONS.md`](docs/DECISIONS.md), and [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md).

## Current Status

This is an early prototype, not a production-ready package or environment manager. It currently acquires direct packages from PyPI, npm, and crates.io, stores verified archives in a local content-addressable store, creates hardware snapshots, and writes a transitional lockfile. Linux `ground run` uses bubblewrap when available. Runtime provisioning, full transitive resolution, adoption/import, and portable service provisioning are not complete. See the implementation plan for verified capabilities and remaining gates.

## Build from Source

Requirements: Rust stable. Linux sandbox execution additionally requires bubblewrap.

```bash
cargo test
cargo build --release
cargo install --path . --locked
```

Run the development CLI with `cargo run -- <command>`. Ground is licensed under [Apache-2.0](LICENSE).

## Example

```bash
cargo run -- init
cargo run -- add lodash --language javascript --version 4.17.21
cargo run -- doctor --refresh
cargo run -- sync --refresh-manifest
```

`ground add` downloads and verifies an archive, then records its exact version in `ground.yaml`. `ground sync` resolves currently indexed direct dependencies. It does not yet install dependencies into a runnable project environment.

## Documentation

- [Architecture blueprint](docs/archi.md)
- [Locked architecture decisions](docs/DECISIONS.md)
- [Implementation and deployment checklist](docs/IMPLEMENTATION_PLAN.md)