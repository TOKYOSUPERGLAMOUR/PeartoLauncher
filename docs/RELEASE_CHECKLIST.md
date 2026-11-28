# Release readiness checklist

**Status:** private preparation only. Do not publish until the following gates are closed.

- [x] MIT selected; author TOKYOSUPERGLAMOUR recorded in `LICENSE`, README and Cargo metadata.
- [ ] Maintainer confirms copyright ownership of original code and rights to included material.
- [ ] Audit all bundled artwork (including the PeartoLauncher mascot), workflow JSON, third-party code and dependency licenses; replace or remove unlicensed material. Finish third-party notices and satisfy redistribution obligations.
- [ ] Establish trusted expected digests or an equivalent authenticated verification method for all executable/archive downloads and transitive installers. Five missing digests have been added; Bolt.diy and CLM remain open. See `CHECKSUM_EVIDENCE.tsv` and `RELEASE_REVIEW_2026-11-27.md`.
- [ ] Run Rust advisory audit and review Node, Python, native and external dependencies; inspect archive/path validation, process permissions and loopback authentication.
- [ ] Confirm Sign in with ChatGPT open-source eligibility, approved branding, scopes, session handling, token storage and refresh/revocation, privacy disclosures and actual authorized inference. See [official documentation](https://developers.openai.com/siwc/token-sharing-open-source).
- [ ] Enable private vulnerability reporting, secret scanning and push protection where available; configure branch protection and require passing CI. Review and pin action versions/commit SHAs before public use.
- [ ] Build cleanly on Windows x64 using the checked-in lockfile; validate the portable ZIP contains only the EXE. Test launch on a clean Windows system and update without destroying `Data`.
- [ ] Test real installs and uninstalls, model inference and all supported context/preset combinations on suitable hardware. Validate DSH, Atomic, Wiki, Bolt, n8n, ComfyUI, Pinokio and MCP connections, with clear supported/unsupported results.
- [ ] Validate OAuth with an explicitly authorized account, not shared CI credentials. Test failures, logout and restart. Verify cloud data disclosure.
- [ ] Replace the included Italian catalog preview with actual redacted screenshots from the validated English build and optionally add a demonstration video; review all claims, remaining Italian diagnostics and the English app layout.
- [ ] Consider Authenticode signing with a trusted signing process. If unsigned, disclose this to users; do not instruct them to ignore Windows security warnings.
- [ ] Run `python scripts/release_check.py --strict` successfully after documenting evidence.
- [ ] Set `RELEASE_APPROVED=true` only after approval. Create the stable `v1.0.0` tag only after all checks pass; verify draft checksums and assets, then publish manually. Keep the repository private until the rights and security checks are resolved.
