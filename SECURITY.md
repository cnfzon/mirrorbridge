# Security policy

MirrorBridge has no release yet, so no version receives security updates.

## Reporting a vulnerability

Do not put exploit details in a public issue. Use **Report a vulnerability** on the repository's [Security tab](https://github.com/cnfzon/mirrorbridge/security). If that button is missing, open an issue that asks for a private contact and says nothing about the vulnerability.

Do not attach UDIDs, pairing records, signing material, keyboard input or screen recordings.

## Security boundaries

- Input goes only to the device that the user has confirmed is the mirrored one.
- A command is never resent when its delivery is unknown, and never dispatched with stale geometry.
- WDA's HTTP server binds every network interface unless it is configured otherwise, and we found no authentication in its routing code. MirrorBridge must reach it only through a trusted, restricted channel. See the [feasibility report](docs/feasibility-report.md#webdriveragent).
- Logs and diagnostics never contain keyboard text, clipboard contents, credentials, full UDIDs, pairing codes or screen contents.
- MirrorBridge does not bypass the lock screen, device authorization or content protection.
