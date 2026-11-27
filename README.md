<p align="center">
  <img src="assets/PeartoLauncher.webp" alt="PeartoLauncher" width="680" />
</p>

<h1 align="center">PeartoLauncher</h1>
<p align="center"><strong>One launcher for your local AI ecosystem.</strong></p>
<p align="center">Windows x64 · Native Rust · Portable · Local and cloud AI</p>

<p align="center">
  <a href="https://github.com/TOKYOSUPERGLAMOUR/PeartoLauncher/releases"><img src="https://img.shields.io/badge/Download_for_Windows-x64-238636?style=for-the-badge" alt="Download PeartoLauncher for Windows x64" /></a>
</p>
<p align="center"><a href="https://github.com/TOKYOSUPERGLAMOUR/PeartoLauncher/releases">All releases</a> · <a href="#getting-started">Quick start</a> · <a href="#features">Features</a> · <a href="#build-from-source">Build from source</a></p>

PeartoLauncher brings AI models, agents, creative tools and integrations into a single desktop launcher. It manages compatible dependencies, installs models on demand and keeps a shared local workspace. The launcher is written in Rust with native Windows UI and WebView2 for supported embedded applications.

> **Release status:** v1.0.0 is the planned first stable release. Windows CI and application startup have passed; third-party rights, security review and broader runtime validation remain open. The download becomes available when an approved release is published.

## Getting started

1. Open [GitHub Releases](https://github.com/TOKYOSUPERGLAMOUR/PeartoLauncher/releases) and download `PeartoLauncher-Windows-x64.zip` from the release assets, together with `SHA256SUMS.txt`.
2. Verify the checksum, then extract the ZIP into a dedicated writable folder.
3. Run `PeartoLauncher.exe`.
4. Install a supported model or AI application from the catalog.

The launcher is portable: no separate launcher installation is required. It creates its `Data` directory at first run. Additional tools, runtimes and models are downloaded on demand. Do not commit or share `Data`.

**Requirements:** Windows x64, Microsoft Edge WebView2 Runtime for embedded applications, internet access for downloads, and sufficient disk space. Local GPU inference requires a supported NVIDIA GPU and a compatible driver for the managed CUDA runtime. Memory and storage requirements depend on your selected models and applications.

See the [user guide](docs/USER_GUIDE.md) for more details.

## Catalog preview

![PeartoLauncher catalog showing applications, model and MCP filters, and hardware monitoring](assets/screenshots/catalog-preview.webp)

*Development-build screenshot (Italian interface). The main launcher interface and catalog have since been translated into English; some diagnostics and upstream interfaces may remain in their original language.*

## Features

| Area | Capabilities |
| --- | --- |
| Local inference | Shared llama.cpp router, GGUF models, context settings and supported vision / speculative decoding presets |
| AI agents | DeepSeek Harness (DSH), Atomic Agent and LLM Wiki, with shared local model configuration |
| Hybrid AI | DSH Hybrid and Atomic Fusion with cloud orchestration and a local worker |
| Creative tools | ComfyUI, Pinokio and compatible catalog applications and workflows |
| MCP and skills | Shared integrations, including Blender, Unreal Engine and ArtCraft where supported |
| Hardware and downloads | Searchable catalog, download progress, process logs and CPU/RAM/GPU/VRAM monitoring |
| Account | Optional browser-based ChatGPT sign-in, subject to account eligibility and integration validation |

The catalog references third-party resources rather than bundling their installations. Some integrations require an existing external application or plugin. Compatibility depends on the selected model, driver, runtime and application.

## Build from source

On Windows x64, install [Rust](https://rustup.rs/), the MSVC C++ build tools and Windows SDK. Install WebView2 Runtime for embedded applications.

```powershell
rustup target add x86_64-pc-windows-msvc
.\scripts\build_windows.cmd
```

The build script runs tests using the checked-in `Cargo.lock`, builds the release executable and creates `dist/PeartoLauncher-Windows-x64.zip`. The portable ZIP contains only `PeartoLauncher.exe`. Windows CI also builds the package; see [development documentation](docs/DEVELOPMENT.md).

## Privacy and security

Local processing does not imply that every integration is offline. Cloud models and third-party network tools can transmit data. Review agent permissions before allowing command execution or file changes. Keep your portable workspace and credentials private.

See [Security](SECURITY.md), [Privacy and data handling](docs/PRIVACY.md) and [third-party notices](THIRD_PARTY_NOTICES.md).

## License and contributions

Original PeartoLauncher code is licensed under [MIT](LICENSE). Copyright © 2026 TOKYOSUPERGLAMOUR.

Third-party software, models, marks and artwork retain their respective terms. PeartoLauncher is an independent project, not an official product of the projects listed in its catalog.

[Changelog](CHANGELOG.md) · [Contributing](CONTRIBUTING.md) · [Release checklist](docs/RELEASE_CHECKLIST.md)
