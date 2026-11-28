# External catalog and artwork review — 2026-11-28

Source: PeartoLauncher-1.0-GitHub-PayPal.zip; catalog.json and 66 files in assets/. This is a partial legal/technical review, not permission or legal clearance. No code, artwork or existing legal notices were altered. Latest local Git changes (WebView2/Gitleaks) were reported by the maintainer and are not present in this source snapshot.

## Inventory
65 catalog entries; 79 declared downloads; 7 missing declared hashes. Evidence statuses: {'UPSTREAM_ONLY': 17, 'UNVERIFIED': 39, 'RESTRICTED_REVIEW': 6, 'PINNED_METADATA': 3}. PINNED_METADATA indicates exact revision metadata or license page located, not full distribution clearance. UPSTREAM_ONLY means current upstream license evidence, not verification of the exact artifact. RESTRICTED_REVIEW means specific conditions still need assessment. UNVERIFIED means no reliable license evidence for the actual resource in this review. All runtime recipes, transitive installs, patches, and terms must still be checked where relevant. The catalog does not grant any third-party rights.

## Release blockers
1. Artwork: all 66 files inventoried; four account icons are recognizable modified logos. Replace with independent generic icons or obtain permission. Review all 60 catalog artwork files, especially named covers with recognizable brand marks; mascot provenance also needs confirmation. Old assets may remain in Git history or old release artifacts; review those before changing visibility. Do not assume AI generation or a disclaimer grants brand rights.
2. ChatGPT: chatgpt.rs uses dynamic registration, localhost callbacks and local DPAPI storage, consistent in outline with documented OSS sign-in. However Service::start creates an authenticated loopback API, main.rs shares its connection with managed clients and workspace.rs exports the local capability key. Review whether requests from independent applications are within the connected app's authorized scope. Sign in with ChatGPT terms 3.1 prohibit general-purpose access for other tools and require user consent for background use. Do not expose or charge for plan access. Confirm provider permission or disable sharing across independent tools and use separately authorized APIs instead. This is a potential scope issue, not a proven violation.
3. n8n: verify local independent user installation and custom node/embedding model with vendor. Remotion, LFM, DINOv3 and packs have individual conditions. Confirm licenses of exact resources and transitive downloads. Keep GPL programs independent and do not distribute them as linked launcher code.
4. Higgsfield: vendor terms allow third-party MCP clients subject to conditions. Confirm exact OAuth registration flow, user disclosures, security, spend controls and separate terms. Ensure privacy notice is shown before processing account data. Inspect Grok/Claude integration terms if enabled.
5. Verify the seven unhashed catalog files with official checksum or signature before automatic installation; do not substitute self-generated hashes for upstream verification. Inspect downloads outside catalog.json as well.
6. Final build and smoke test; verify the WebView2 notice is packaged and repeat secret scan on final commit and remote refs. Old release/tag is distinct from current source.

## Sources checked
- https://openai.com/brand/
- https://openai.com/policies/sign-in-with-chatgpt-terms/revisions/2026-11-04/
- https://developers.openai.com/siwc/token-sharing-open-source
- https://x.ai/legal/brand-guidelines
- https://www.anthropic.com/legal
- https://higgsfield.ai/terms-of-use-agreement
- Further per-item source URLs in the TSV. No permission requests were submitted. No legal approval is implied.
