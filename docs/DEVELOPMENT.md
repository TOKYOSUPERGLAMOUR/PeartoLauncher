# Development

## Layout

- `crates/peartolauncher/src/`: launcher, catalog, model routing, installers, local process management and client integrations.
- `crates/peartolauncher/workflows/`: bundled workflow JSON files.
- `assets/`: embedded branding and catalog artwork.
- `scripts/`: Windows build and packaging.
- `tests/`: mocked JavaScript integration checks used by CI.
- `crates/peartolauncher/tests/`: Rust integration tests.

## Tests

```powershell
cargo test --locked --workspace --target x86_64-pc-windows-msvc -- --test-threads=1
node tests/test_bolt_sync.mjs
node tests/test_n8n_sync.mjs
```

The default Windows CI runs the build script and mocked JavaScript checks. Historical release-candidate smoke tests are archived outside this repository. Tests using real accounts, GPUs or installed applications must run in an isolated test workspace with explicit authorization. Never use production credentials in CI.

## Release process

After maintainer approval of licensing, artwork, dependencies and security checks, set repository variable `RELEASE_APPROVED` to `true` and add the approved `LICENSE` file. Push an annotated `v1.0.0` tag after green CI and completed release checks. The release workflow builds the tag, generates the ZIP and checksum, and creates a **draft** stable release. Review the assets and notes before publishing manually. Do not tag the draft package while these gates remain unresolved.

The crate version is still `1.0.0` from the input source. The first public tag is planned as the stable `v1.0.0`. Version and technical catalog identifiers are unchanged. English UI labels are separate from internal filter keys.

For dependency maintenance, review Dependabot updates individually. Run a current Rust advisory audit (e.g. `cargo audit` with a trusted cargo-audit installation) and inspect native, Node and Python dependencies separately. Neither advisory scanning nor passing unit tests establishes that a downloaded executable is safe.
