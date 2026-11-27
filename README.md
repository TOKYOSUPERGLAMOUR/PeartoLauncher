<p align="center">
  <img src="assets/PeartoLauncher.webp" alt="PeartoLauncher" width="680" />
</p>

<h1 align="center">PeartoLauncher</h1>
<p align="center"><strong>One launcher for your local AI ecosystem.</strong></p>
<p align="center">Windows x64 · Native Rust · Portable · Local and cloud AI</p>

[Getting started](#getting-started) · [Features](#features) · [Build from source](#build-from-source) · [Security](SECURITY.md) · [Publication checklist](docs/RELEASE_CHECKLIST.md)

> **Release preparation — v1.0.0.** This is a private validation build, not a published stable release. Windows validation, security and third-party redistribution checks remain open.

Maintained by **TOKYOSUPERGLAMOUR** · [MIT license](LICENSE) (original project code)

PeartoLauncher brings AI models, agents, creative tools and integrations into a single desktop launcher. It manages compatible dependencies, installs models on demand and keeps a shared local workspace. The launcher itself is written in Rust with native Windows UI and WebView2 for supported embedded applications.

## Catalog preview

![PeartoLauncher catalog showing installed applications, model and MCP filters, and hardware monitoring](assets/screenshots/catalog-preview.webp)

*Actual development-build screenshot (Italian interface). The planned public release uses English; this preview will be replaced after Windows validation.*

## Features

| Area | Capabilities |
| --- | --- |
| Local inference | Shared llama.cpp router, GGUF models, per-family context settings and supported Vision / speculative decoding presets |
| Agents | DeepSeek Harness (DSH), Atomic Agent and LLM Wiki; shared local model configuration |
| Hybrid AI | DSH Hybrid and Atomic Fusion can use a cloud orchestrator and a local worker |
| Creative AI | ComfyUI, Pinokio and compatible catalog applications and workflows |
| Integrations | Managed skills and MCP connections, including Blender, Unreal Engine and ArtCraft where supported |
| Operations | Searchable catalog, download progress, process logs and CPU/RAM/GPU/VRAM monitoring |
| Account | Optional browser-based ChatGPT sign-in; cloud availability depends on account eligibility and integration validation |

The catalog contains versioned third-party resources, not bundled installations of the listed applications. Compatibility depends on the model, driver, runtime and application. Some integrations require an existing external application or plugin. The main launcher interface and catalog have been translated into English. Some diagnostic messages and upstream application interfaces may still appear in their original language.

## Getting started

**Requirements:** Windows x64, a writable folder, internet access for downloads, and Microsoft Edge WebView2 Runtime for embedded web views. Local GPU inference requires a supported NVIDIA GPU and compatible driver for the managed CUDA runtime. RAM, VRAM and disk requirements depend on the selected resources.

Once an approved release is available, obtain `PeartoLauncher-Windows-x64.zip` and `SHA256SUMS.txt` from this repository's Releases page. Verify the checksum, extract the ZIP, and run `PeartoLauncher.exe`. There is no bundled `Data` directory: the launcher creates it at first run.

Install a model and an agent from the catalog. Choose the model preset and context, then open the agent. See the [user guide](docs/USER_GUIDE.md) for installation, model configuration, privacy and updates.

## Build from source

On Windows x64, install [Rust](https://rustup.rs/), the MSVC C++ build tools and Windows SDK. Install WebView2 Runtime to use embedded applications.

```powershell
rustup target add x86_64-pc-windows-msvc
.\scripts\build_windows.cmd
```

The script runs Rust tests using the checked-in `Cargo.lock`, builds a release binary, checks its AMD64 PE architecture and creates `dist/PeartoLauncher-Windows-x64.zip`. The ZIP contains only `PeartoLauncher.exe`. The build does not create `Data`, and preserves existing data in the distribution folder.

See [development](docs/DEVELOPMENT.md) for CI, tests and release preparation. Real application and GPU tests are opt-in and are not run by ordinary CI.

## Data and privacy

The portable `Data` folder holds models, installed programs, settings, logs, workspaces and credentials. Do not commit or share it. Local processing does not imply all integrations are offline: selecting cloud models or third-party network tools can transmit data. Review agent permissions before allowing code execution or file changes. See [security](SECURITY.md), [privacy and data handling](docs/PRIVACY.md) and the [user guide](docs/USER_GUIDE.md).

## Status and contributions

See the [changelog](CHANGELOG.md), [release checklist](docs/RELEASE_CHECKLIST.md) and [latest release review](docs/RELEASE_REVIEW_2026-11-27.md). Original project code is licensed under MIT. Contributions are made under the same license. Third-party software, models, marks and artwork retain their own terms; see [third-party notices](THIRD_PARTY_NOTICES.md).

The MIT license does not grant rights to third-party artwork, marks, software, models or other material; see the [artwork review register](docs/ARTWORK_RIGHTS.tsv).

PeartoLauncher is an independent project and is not an official product of the third-party projects listed in its catalog.
