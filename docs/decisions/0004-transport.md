# ADR 0004 — Transport for Trusted Local Matches

**Status** — Accepted for local alpha on December 8, 2026. Independent review and public service acceptance are pending.

Retain bounded TCP with length-prefixed JSON and explicit wire version 2. Keep player-capacity admission separate from socket limits. Relay control is an advertised rule extension for relay-aware clients. Elimination continues to omit relay-specific inputs and rule fields.

The December 23, 2026 revision adds pose data, shot samples and anonymous audible events. Those changes require matching v2 peers. Replay rules also advance to 2 since the hit volumes and timing changed. The server uses up to eight ticks of history within one live round, subject to current cover and friendly interception. See the [wire contract](../api/v1.md).

In the earlier v1 measurements on the reference host, sixteen Breakwater players ran for 120 seconds at 60 offered inputs per player per second with 2 ms one-way simulated delay, yielding 30 ms p99 input acknowledgment and zero tick overruns. At 45 ± 5 ms one-way delay a shorter debug run yielded 117 ms p99. The moving-target baseline also showed a current-state hit discrepancy under delay. Changing transport alone would leave the server's hit-resolution policy unchanged. Workload details are in the [verification record](../development/verification.md#p0-qualification).

TCP's ordered delivery, including retransmission, can make a lost segment hold up newer snapshots. Use representative device-to-device networks and loss scenarios to measure that effect before choosing a replacement. A future transport experiment should specify latency and bandwidth budgets, authenticate peers, encrypt credentials and payloads, and negotiate a version without changing existing elimination clients' wire behavior.

The service binds to loopback by default. It supports explicit endpoint discovery, trusted local use, and tunnels managed by the operator. The deployment review must evaluate identity and credential lifecycle, transport confidentiality and integrity, moderation, replay distribution and retention, and scoped access. See the [server operator guide](../development/server.md) and [security policy](../../SECURITY.md).
