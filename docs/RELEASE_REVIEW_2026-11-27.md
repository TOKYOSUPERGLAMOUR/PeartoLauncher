# Release review — 2026-11-27

Status: **private validation only**. The target public release is v1.0.0, maintained by TOKYOSUPERGLAMOUR under MIT for original launcher code.

## Download integrity

Five previously missing SHA-256 values were taken from publisher-controlled release pages or the official CPython SBOM. See [checksum evidence](CHECKSUM_EVIDENCE.tsv) for exact sources. The values are now used by the existing download verification path. No version or download URL was changed. Published digests were transcribed; file bytes, release signatures and the 72 previously declared digests have not been independently revalidated.

Two archive downloads remain unresolved: Bolt.diy v1.0.3 and CLM at the pinned commit. The source archive endpoints do not supply a verified digest in the reviewed material. Do not use a guessed checksum. Obtain the exact archives via the official source, verify their tag/commit identity and provenance, and record the trusted digest and review date. GitHub-generated source archives may change representation; prefer an immutable publisher asset or a verified source checkout when necessary. Transitive installers, npm/pip packages, model downloads and private recipes still require their own review. Python 3.12.10 is a superseded maintenance release: assess its security fixes and test an updated supported runtime before public distribution.

## Artwork and dependencies

Blender's official logo and trademark policies allow certain secondary, referential uses; they do not establish redistribution rights for the scenic cover supplied with this project. Epic's brand materials and each third-party image must be reviewed separately. All 62 artwork files remain unverified, including launcher branding; no evidence of image ownership or permission was supplied. For each asset record the rights holder, source, applicable terms, attribution and evidence of permission. Set the register status to VERIFIED only after review; replace or remove unresolved assets. A project name or upstream software license is not proof of artwork rights.

The 203 registry dependencies still require their exact locked-version license texts and RustSec advisory review. xterm's bundled notice is retained; its distribution provenance remains open. On the Windows build machine, run `cargo metadata --locked --format-version 1` to inspect declared dependency licenses, then review actual package and native-component notices. Run an up-to-date `cargo audit` against Cargo.lock, record the advisory database date, and resolve findings rather than suppressing them. The automated metadata gate does not perform these reviews.

## OAuth source inspection

Reviewed against https://developers.openai.com/siwc/token-sharing-open-source/sign-in and https://developers.openai.com/siwc/ui-ux-guidelines. The inspected code uses dynamic client registration, a random loopback callback port, PKCE S256, state and nonce checks, JWKS signature/issuer/audience validation, protected Windows DPAPI storage, token refresh and an authenticated local adapter. No actual sign-in was performed. The initial button label was aligned with the documented wording. This is not a complete conformance audit: the current single-account implementation, account switching, failed reauthorization, refresh rotation, revocation, UI branding, adapter authorization boundaries and third-party client use still need tests and review. Do not treat an eligible account as a guarantee of access to a particular model. See [privacy disclosure](PRIVACY.md).

## Automated checks and publication

`python scripts/release_check.py` validates catalog metadata and artwork checksums, reporting unresolved items. `--strict` additionally blocks public release preparation when an artwork record is missing approval evidence or a download lacks its expected digest. This tests evidence presence, not the validity of that evidence. The tagged release workflow now runs the strict check in addition to its manual RELEASE_APPROVED gate. Private branch CI reports unresolved items while permitting the normal build/test process. Keep the repository private. A maintainer-supplied Italian development screenshot is included as a labeled catalog preview. Replace it with a redacted capture from the validated English Windows build before public release.

Executed locally: both mocked JavaScript synchronization suites, metadata checks, strict rejection of incomplete evidence, JSON/YAML/TOML parsing, a limited credential-pattern scan (no matches), archive integrity. Not executed: Windows/MSVC build, Rust tests, real dependency installs, live GPU/agent/MCP tests, OAuth tests, RustSec scan, GitHub CI or publication.
