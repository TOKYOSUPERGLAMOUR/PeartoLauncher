# Pre-publication audit — PeartoLauncher 1.0.0

Scope: supplied source ZIP, not live Git history or compiled Windows binary.
Status: prepared for private repository update and CI; public release not cleared.

| Check | Status | Evidence / remaining work |
|---|---|---|
| Source archive | PASS | Extracted 142 original files; source, catalog, assets and CI present. |
| Apache-2.0 text and manifest | PASS | Added canonical license text and package metadata; only code the contributor may license. |
| xterm.js notice | PASS (source) | Existing supplied notice preserved and added to packaging plan. Upstream provenance/version still needs confirmation. |
| Cargo dependencies | BLOCKED | 204 locked packages, 203 registry packages; upstream license texts and compatibility not verified here. CI collection script added. |
| External catalog | BLOCKED | 65 entries, listed in CATALOG_SOURCES.tsv; per-item license and service terms not verified. |
| Download integrity | REVIEW | 72 of 79 declared catalog files have SHA256 metadata; seven do not. No hashes invented. Runtime downloads outside this catalog count are not audited. |
| Source secret patterns | PASS (limited) | Common GitHub, OpenAI, AWS, HF, Slack, JWT, private key and credential-URL patterns checked in original non-image files. One URL match is a negative test using user:pass and localhost, not a real credential. No recognizable real secrets found by this check. Not an exhaustive secret scan. |
| Git history / remote secrets | BLOCKED | ZIP has no .git history. Run a dedicated secret scanner on full history and review repository configuration. |
| Artwork / trademarks | BLOCKED | 66 asset files; permissions and provenance not established. Icons and covers deliberately left unchanged. Disclaimer is not permission. |
| Authentication / provider integrations | BLOCKED | OAuth, external service terms and automated access must be reviewed for the actual integrations; not validated here. |
| Packaging and SHA256 | MODIFIED / UNTESTED | Private scratch directory and explicit legal files; checksum output and CI upload added. Requires Windows PowerShell/Cargo test. |
| Windows build / binary scan | BLOCKED | No Windows MSVC environment or resulting executable available. Run CI, inspect binary, package and license review report. |

## Declared catalog files without SHA256
- `comfyui-easy-install`: `ComfyUI-Easy-Install.zip`
- `bolt-diy`: `bolt.diy-v1.0.3.zip`
- `clm`: `d5f9ef0fd9bde185df0ceaad4f4ecc6cfe8c34f6`
- `7-zip`: `7z2606-x64.exe`
- `git-per-windows`: `MinGit-2.56.1-64-bit.zip`
- `node-js`: `node-v24.22.3-win-x64.zip`
- `python`: `python-3.12.10-embed-amd64.zip`

## Release gates

1. Review complete Git history for secrets and rotate any exposed credentials.
2. Run the Windows CI build, including tests, from this source snapshot.
3. Inspect generated `licenses/cargo/DEPENDENCIES.tsv` and `REVIEW_REQUIRED.txt`, collect missing notices (including bundled native code and Rust runtime notices), and verify license obligations. The automated collector is an inventory, not a legal clearance.
4. Verify rights to bundled artwork and workflows, plus terms for each external app, model and account integration; replace or omit content when permission is insufficient.
5. Review unpinned/unhashed downloads and verify vendor signatures or published hashes; do not publish unverified hashes as trusted checksums.
6. Scan the actual release EXE and inspect ZIP contents; verify SHA256SUMS.txt against the final archive.
7. Keep repository private until blockers are resolved. Publish a new immutable version/tag if 1.0.0 is already publicly released.
