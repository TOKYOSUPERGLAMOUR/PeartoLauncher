# Third-party notices — preliminary inventory

This is an inventory for release preparation, not a completed licensing audit or permission to redistribute third-party content. The original project code is licensed under MIT by TOKYOSUPERGLAMOUR. That license does not supersede third-party terms. The maintainer must confirm rights and include all applicable notices before public distribution.

## Bundled code and content

- xterm.js and FitAddon: an MIT notice is included in [`crates/peartolauncher/src/terminal_web/LICENSE-xterm.txt`](crates/peartolauncher/src/terminal_web/LICENSE-xterm.txt). The supplied notice identifies a Playwright trace viewer distribution; verify the exact package versions and provenance and preserve all applicable copyright notices.
- Rust dependencies: `Cargo.lock` records 203 registry packages (plus the local crate). Obtain actual package license expressions and required notice texts from the locked sources; review transitive/native dependencies as well. The inventory in `docs/DEPENDENCY_INVENTORY.tsv` lists package versions, not verified licenses.
- Embedded workflow JSON, application integration scripts and branding: check source provenance and redistribution rights for each, including copied or adapted upstream code.
- Catalog art: logos and covers remain embedded in the executable. Ownership, permission and trademark status have not been established by the supplied archive. See `docs/ARTWORK_RIGHTS.tsv` for an asset-by-asset review register. Retain attribution where required and replace any asset lacking permission before distribution.

## Separately downloaded resources

`crates/peartolauncher/src/catalog.json` lists 65 entries and 79 download records. The resource source links are provided in `docs/CATALOG_INVENTORY.tsv`. Applications, models, skills, runtimes and their transitive downloads are governed by their own licenses and service terms. A source link is not a license grant. Model use and redistribution may be restricted separately from code.

The standard portable ZIP contains only the executable, not the downloaded runtimes or models. A final license bundle must accompany the release where required. Review whether notices need to be shipped alongside the executable or made available within it; the draft release workflow also attaches the preliminary notices separately.

## Follow-up review

See [release review](docs/RELEASE_REVIEW_2026-11-27.md). The artwork register now has fields for policy references and approval evidence; none of the unverified images is cleared merely by adding these fields.
