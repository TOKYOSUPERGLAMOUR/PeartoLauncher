> Historical baseline. See [the subsequent review](RELEASE_REVIEW_2026-11-27.md) for updated checksum counts and remaining blockers.

# Preliminary release audit

Input: `PeartoLauncher-1.0-Source-Qwen-Turbo-BuildFix.zip`. Initial preparation preserved the application sources. The second pass adds MIT metadata and translates launcher UI labels and catalog descriptions. Downloads, asset bytes, build scripts and locked dependencies are unchanged.

## Findings

- Removed one generated test artifact under `crates/peartolauncher/target/` (6 bytes). No live portable `Data` or `dist` directory was included in the input.
- The catalog has 65 entries, 79 download records; 72 declare SHA-256 values, seven do not. The download routine checks SHA-256 only when an expected value is present. Calculating a file hash for cache/version naming is not verification against a trusted expected digest. Some installation paths may have additional checks; these have not been exhaustively audited.
- Seven manifest records lack declared SHA-256: ComfyUI Easy Install ZIP, bolt.diy ZIP, CLM commit archive, 7-Zip installer, MinGit ZIP, Node.js v24 ZIP and embedded Python ZIP. See the inventory for exact resource names and source URLs. Do not invent digests or replace versions to close this finding.
- A root MIT license has now been added for original project code, with TOKYOSUPERGLAMOUR as author. xterm.js has a bundled MIT notice. Catalog artwork and workflow redistribution rights remain unverified.
- A limited pattern scan of text files did not find obvious private-key headers, GitHub/OpenAI token patterns, common personal email domains or the known personal Windows username paths. This is not a full secret scan or review of binary metadata, history, log fixtures or all credential formats.
- Mocked Bolt and n8n synchronization checks passed in Node.js 22.16.0. No real upstream apps were launched. Rust/Cargo and Windows MSVC were unavailable in the preparation environment; Rust tests, compilation, signing and the release workflow were not executed.

## Publication decision

Keep the repository private until ownership and redistribution rights, OAuth requirements, integrity checks and Windows validation are resolved. The stable release workflow is gated on an explicit repository variable and a root license file; these gates are manual attestations, not automated proof of security or legal compliance.
