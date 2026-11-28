# Privacy and local data

Scope: PeartoLauncher v1.0.0 Alpha for Windows. This notice describes the launcher, not the separate privacy practices of third-party applications or services. It is based on the supplied source snapshot and is not a comprehensive audit of all network activity or third-party components.

## Local storage

The launcher uses a `Data/` directory beside the executable. Depending on what you configure, it can contain application settings, models, runtimes, installed applications, workflows, logs, cached files and account-related information. Installed applications may maintain their own files and databases. Logs and workflows may contain personal data, paths, prompts or secrets. Keep this directory private and protect backups.

The ChatGPT and Higgsfield OAuth implementations in the reviewed source store their saved account data in `Data/Config/chatgpt.dpapi` and `Data/Config/higgsfield.dpapi`, using Windows Data Protection API (DPAPI). This does not mean that all files or credentials belonging to other integrations are encrypted. Local application processes can receive connection details or keys for configured integrations. DPAPI is not protection against every process or attacker running as the same Windows user.

## Network connections

Catalog downloads, dependency installation and upstream release checks can contact GitHub and other distribution servers. Connecting accounts or using cloud AI services can send authentication information, prompts, files or other inputs to the relevant providers, depending on the integration and the user's actions. Providers may receive network information such as IP addresses and request metadata. Managed applications, browser interfaces, MCP servers and skills may make their own network requests and process data under their own terms.

The launcher includes local account and application bridges. Supported tools may access a configured local bridge and send requests to the connected service. Do not expose local endpoints or share their access keys. Review the permissions, provider terms and privacy notices before connecting a service or enabling an integration.

## Managing your data

Disconnect accounts using the available account controls. If needed, revoke access with the relevant provider separately; removing a local credential does not necessarily revoke it remotely. Close the launcher and managed applications before deleting local files. Back up anything you wish to keep and remove `Data/` to delete launcher-managed local files; external applications may also store data elsewhere. Provider-side data must be managed through the respective provider.

## Public support and donations

GitHub issues, pull requests and other public repository activity are visible according to GitHub's settings. Do not attach credentials, private logs, medical information or other sensitive content. Optional donations are handled by PayPal under its own terms and privacy notice, not by a payment processor implemented inside PeartoLauncher.

## Scope and updates

No blanket claim is made that the launcher or every managed application operates offline, that all data stays on the device, or that third-party telemetry is disabled. This document should be revised when data handling or integrations change. Questions about this notice may be raised in the repository's issue tracker without disclosing private information. Use the private channel in the [security policy](../SECURITY.md) for vulnerabilities.
