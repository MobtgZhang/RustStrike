# Security Reporting

Use the project's GitHub private vulnerability reporting feature. If it is unavailable, use the contact information on a maintainer's profile to request a private channel. Include the build version, affected interface, impact, and minimal reproduction conditions. Remove credentials, player data, and private match records from the report.

The server binds to loopback by default. Player connections use plaintext TCP on loopback, a trusted LAN, or inside an encrypted tunnel. The server owns movement, weapon timing, damage, and match results. It sends player-scoped state and events. Operators use local OS accounts, process controls, and recording files to manage matches. The open `discover` query returns connection capabilities, including the protocol version and map fingerprint.

Replays contain full authoritative inputs and events. On Unix, new replays are readable and writable by the owner. Match operators decide when to share them. Install local WASM modules under the [rule extension limits](docs/api/rule-mod-v1.md). Public competitive deployments require transport protection, abuse controls, and independent review.
