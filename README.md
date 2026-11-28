<p align="center">
  <img src="assets/PeartoLauncher.webp" alt="PeartoLauncher" width="680">
</p>

<h1 align="center">PeartoLauncher</h1>
<p align="center">Your AI workspace. One native Windows launcher.</p>
<p align="center">
  <a href="https://github.com/TOKYOSUPERGLAMOUR/PeartoLauncher/releases/tag/v1.0.0"><strong>Download Windows x64</strong></a> Â·
  <a href="LICENSE">Apache-2.0</a> Â·
  <a href="https://paypal.me/francescozani95">Support via PayPal</a>
</p>

**Public alpha Â· Windows x64 Â· Portable Â· Native Rust**

PeartoLauncher brings AI applications, local models, agents, runtimes, MCP servers and skills into a single desktop workspace. Install the resources you need from the catalog, manage their local configuration, monitor your hardware and open compatible web interfaces inside the launcher.

## Features

- **Dashboard:** CPU, GPU, RAM and VRAM monitoring.
- **Catalog:** install and manage AI applications, local models, runtimes, MCP servers and skills.
- **AI workflows:** integrations for local inference, image generation, agents and automation.
- **Accounts:** optional supported AI account connections and local integrations.
- **Activity and logs:** monitor downloads, installations and running services.
- **Portable setup:** application data is stored in a `Data` directory alongside the executable.

![PeartoLauncher Catalog](assets/screenshots/catalog-preview.webp)

## Download and install

1. Open the [v1.0.0 Alpha release](https://github.com/TOKYOSUPERGLAMOUR/PeartoLauncher/releases/tag/v1.0.0).
2. Download `PeartoLauncher-Windows-x64.zip` and `SHA256SUMS.txt`.
3. Extract the ZIP to a writable directory.
4. Run `PeartoLauncher.exe`.
5. Open **Catalog** and install the resources you need.

To check the archive before extraction, run the following command in PowerShell from the download directory and compare the result with `SHA256SUMS.txt`:

```powershell
Get-FileHash .\PeartoLauncher-Windows-x64.zip -Algorithm SHA256
```

### Requirements

- Windows x64.
- Internet access for downloading resources and using cloud integrations.
- Microsoft Edge WebView2 Runtime for embedded web interfaces.
- Disk space, GPU memory and compatible drivers as required by the selected apps and models.

The launcher is free; external services may require separate accounts, subscriptions, fees or acceptance of their terms.

## Updating

Close PeartoLauncher and its managed services. Back up `Data/` locally and keep it next to the replacement executable. Keep the license and notice files supplied with the new release. Never publish or share `Data/` without reviewing it for credentials and personal information.

## Build from source

Install Rust with Cargo, the MSVC build tools and Windows SDK. From the repository root:

```powershell
rustup target add x86_64-pc-windows-msvc
.\scripts\build_windows.cmd
```

The build produces the Windows executable and ZIP under `dist/`, including third-party notices and license files. The archive checksum is written to `dist/SHA256SUMS.txt`; the build log is `target/build_windows.log`.

## Documentation and policies

- [Privacy and local data](docs/PRIVACY.md)
- [Security and vulnerability reporting](SECURITY.md)
- [Support and donations](SUPPORT.md)
- [Contributing](CONTRIBUTING.md)
- [Third-party notices](THIRD_PARTY_NOTICES.txt)
- [Branding and trademarks](TRADEMARKS.md)
- [Catalog source inventory](CATALOG_SOURCES.tsv)

## Alpha status

This is an early release, not a production-ready system. Bugs, installation failures, breaking changes and service incompatibilities may occur. Back up important data. Do not use it as the sole copy of important work or as a security boundary.

## License and third-party software

PeartoLauncher code that its contributors are entitled to license is released under [Apache License 2.0](LICENSE). See [NOTICE](NOTICE) and [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt) for additional notices. Third-party applications, models, services, artwork and trademarks remain subject to their respective rights and terms. The launcher is independent and is not affiliated with or endorsed by the catalog providers. No third-party permissions are granted or implied by inclusion in the catalog.

The software is provided on an "AS IS" basis under Apache-2.0. No maintenance, availability, updates or support are guaranteed.

## Support development

PeartoLauncher is free and open source. Optional contributions help support development; they do not purchase extra features or guarantee support.

[Support via PayPal](https://paypal.me/francescozani95)

