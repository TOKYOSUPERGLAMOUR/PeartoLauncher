# Contributing

The project is in private release preparation. Public contributions will open after release approval. By submitting original code for inclusion, contributors agree to license it under the MIT license. Do not submit material you lack permission to distribute.

For a proposed change, describe the problem and intended behavior first. Keep changes focused, use the existing Rust style, preserve compatibility with saved `Data`, and add or update relevant tests. Do not change catalog resource URLs, checksums or runtime versions without documenting the upstream source and compatibility evidence. Do not include downloaded binaries, models, private logs or credentials in a pull request.

Run the Windows x64 build and tests described in [development](docs/DEVELOPMENT.md). For UI changes, provide redacted screenshots; for runtime changes, state which real integrations were tested and which were mocked. Report security issues privately as described in [SECURITY.md](SECURITY.md).
