# Security policy

## Reporting a vulnerability

Do not publish secrets, credentials, exploit details or private workspace content in a public issue. Use GitHub private vulnerability reporting when enabled by the maintainer (Security → Report a vulnerability). If it is unavailable, ask the maintainer for a private reporting channel without including sensitive details in the request.

Include the version, Windows version, affected component, minimal reproduction and redacted logs. There is no guaranteed response-time commitment at this stage.

## Scope

This project installs and launches third-party software, manages local processes and can connect to external AI services. Report issues involving download integrity, archive extraction, local service authentication, OAuth, permission handling, process isolation and data exposure. Upstream vulnerabilities should also be reported to their respective maintainers.

Keep local endpoints bound to loopback, do not expose them to untrusted networks, and do not share `Data`. Use a dedicated test environment for security testing. Only use authorized accounts and applications.

## Supported versions

No public stable release has been approved yet. During preview development, security fixes will be evaluated against the current source tree. This policy does not claim that the launcher or its dependencies have undergone a comprehensive security audit.
