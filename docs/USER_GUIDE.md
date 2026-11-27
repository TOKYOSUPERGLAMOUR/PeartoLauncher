# User guide

## Install and update

1. Extract the approved release ZIP into a writable directory. Avoid deeply nested paths, because some Windows installers have path-length limitations.
2. Launch `PeartoLauncher.exe`. `Data` is created at first run.
3. Install the desired resources from the catalog. Allow their prerequisite installations to finish before opening an agent.
4. To update PeartoLauncher, close the launcher and all managed applications, back up `Data`, and replace only the executable. Do not overwrite or delete `Data`. Managed application versions follow the catalog and their recipes; they are not necessarily the latest upstream releases.

To verify a release checksum from PowerShell:

```powershell
Get-FileHash .\PeartoLauncher-Windows-x64.zip -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

Compare the hashes before extracting. A release checksum verifies file integrity against the published value, not the trustworthiness of the publisher.

## Models and agents

Install a compatible GGUF family and select an available preset. A preset requiring Vision or draft files is usable only when its dependencies are installed. The default local context is 32K; higher settings (up to 256K in the UI) depend on model support and available memory. Local models are exposed to managed clients through the shared router rather than standalone chat applications. Close managed clients before changing model configuration, then reopen them.

DSH and Atomic support optional Hybrid/Fusion orchestration. Choose an authorized cloud model and an installed local worker. The local router has limited concurrent inference capacity; multiple workers do not guarantee parallel GPU generation. DSH may need a new session to apply settings.

ChatGPT sign-in is optional and does not require Codex CLI in the browser-based integration. Account eligibility, authorized model availability, OAuth validation and the behavior of each downstream application must be confirmed before public release. Do not enter tokens into logs or issue reports.

## Skills and MCP

Use the catalog to install or toggle managed skills and configure supported MCP integrations. Close managed clients when changing shared settings. Blender, Unreal Engine and ArtCraft may require external installations, enabled plugins or CLI setup. LLM Wiki may use an adapter instead of a native MCP client. Shared configuration is not a guarantee that every client supports every tool or skill.

MCP tools and agents can act on files and applications. Grant only the access required for the task. Review the upstream application and tool permissions.

## Troubleshooting

- Download or installation failure: inspect the corresponding log and the upstream resource; report the version and relevant redacted lines.
- Model fails to load: check runtime compatibility, model architecture, complete files and available memory. For context errors, reduce prompt size or choose a supported larger context.
- Embedded interface fails: check the WebView2 Runtime, the application log and its expected local service endpoint.
- When moving the portable folder, close all managed processes first and keep `Data` with the executable. Revalidate linked external paths and MCP connections after moving.

Never attach the complete `Data` directory to a public issue.
