# PeartoLauncher 1.0

PeartoLauncher is a native Rust desktop launcher for Windows x64. It manages AI apps, model files, shared runtimes, skills, and MCP integrations from one catalog. Compatible web interfaces run in the launcher through Microsoft Edge WebView2.

## Run the launcher

Extract the Windows x64 release ZIP into a writable directory and open `PeartoLauncher.exe`. Install the apps and models you need from **Catalog**. Use **Activity** to follow downloads, installations, and running services, and **Logs** to inspect their output.

Web tabs require Microsoft Edge WebView2 Runtime. Some catalog entries require compatible NVIDIA drivers and download additional runtimes or model files during setup.

## Build from source

Install Rust with Cargo, the MSVC build tools, and the Windows SDK. From the project root, run these commands in PowerShell.

```powershell
rustup target add x86_64-pc-windows-msvc
.\scripts\build_windows.cmd
```

The build writes `dist/PeartoLauncher-Windows-x64/PeartoLauncher.exe` and a ZIP containing the executable, legal notices and dependency license inventory. The ZIP checksum is written to `dist/SHA256SUMS.txt`. The build log is at `target/build_windows.log`.

## Update an existing installation

The launcher creates a `Data` folder next to the executable for installed apps, models, configuration, and other local files. Close the launcher and its services before replacing the executable. Keep `Data` beside the new executable and keep it out of source control because it may contain credentials and personal data.

## Support PeartoLauncher

PeartoLauncher is free and open source. If you find it useful, you can support its development with a voluntary contribution via [PayPal](https://paypal.me/francescozani95). Contributions are optional and do not grant additional features or guaranteed support.

## License and third-party components

PeartoLauncher code is licensed under [Apache-2.0](LICENSE), subject to the
separate terms of third-party components. See [NOTICE](NOTICE),
[THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt) and [TRADEMARKS.md](TRADEMARKS.md).
External applications, models and services retain their own licenses and terms;
see [CATALOG_SOURCES.tsv](CATALOG_SOURCES.tsv) for catalog source references.
Some services require separate accounts, permission, payment or acceptance of
terms. PeartoLauncher is independent and is not affiliated with catalog vendors.

The software is provided on an "AS IS" basis as set out in Apache-2.0. No
maintenance, support, updates or availability of third-party services are promised.

## Local data and security

Keep `Data/` private. It can contain credentials, local configuration, logs and
installed resources. Connecting accounts, installing software and using cloud
services may send data to the relevant providers. Review their terms and privacy
policies. Install only resources you trust; catalog entries are not a security
certification. Do not share local logs or configuration without checking them
for personal information and secrets.
