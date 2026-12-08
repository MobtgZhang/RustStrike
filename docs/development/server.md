# Dedicated Server Operation

Run the server under the OS account responsible for the match. Use that account's file permissions to control the configuration, recordings, and metrics. Start or stop the process locally or through the host's service manager.

```sh
./ruststrike-server --config configs/server.toml --check-config
./ruststrike-server --config configs/server.toml --record match.jsonl --metrics metrics.jsonl
```

Preflight loads the map, validates the match rules and timeouts, and evaluates the optional rule module. It skips socket binding and output creation. Normal startup uses the configured base rules if a module fails. A successful preflight prints the address, mode, arena fingerprint, and effective score limit without disclosing the player token.

## Configuration

Paths in TOML are relative to the configuration file. Paths supplied on the command line are relative to the working directory. Command-line values override matching TOML keys.

| Key | Purpose |
| --- | --- |
| `listen` | IP address and port. Defaults to `127.0.0.1:4000`. |
| `mode` | `public` for an open player join or `private` for a credentialed join. |
| `player_token` | Shared secret required in private mode. Omit this key in public mode. |
| `map` | Arena TOML. Defaults to the bundled Relay 9 arena. |
| `rotation` | Up to 15 additional local map paths. When set, a completed match advances to the next arena and the list wraps to the starting map. |
| `record`, `metrics` | New local paths for replay and metrics output. |
| `ticks` | Optional tick limit for reproducible runs. |
| `seed` | Initial match random seed. |
| `handshake_timeout_ms`, `idle_timeout_ms`, `rejoin_window_ms` | Connection timeouts from 10 to 60,000 ms. Defaults are 3,000, 5,000, and 15,000 ms. |
| `rules` | Table containing `warmup_ticks`, `round_ticks`, `between_ticks`, `score_limit`, and the optional `relay_control`, `requisition`, and `cooperative` toggles. |
| `rule_mod` | Optional local WASM module. See the [rule extension guide](../api/rule-mod-v1.md). |

In a private match, give authorized players a high-entropy token through a private channel. Each client can use `--token-file PATH`. Discovery is open in both modes. The token controls joining and rejoining. OS permissions control server operation. Use the service on loopback, a trusted LAN, or within an encrypted tunnel.

For relay control, use `--relay-control --map assets/maps/breakwater-terminal.toml` or set `relay_control = true` under `[rules]`. Every map in a relay rotation must declare two valid operation sites. The server checks all configured maps before binding. Allow players to save the server address for rediscovery. Rotation keeps the listener and starts fresh sessions with a new map fingerprint. Players use **Join Server → Check server** to select the next arena and reconnect. With `--record match.jsonl`, rotation writes `match.jsonl`, then `match.jsonl.0001.jsonl`, and so on. Supply a new destination prefix for each server run.

Enable `--requisition` or set `requisition = true` for competitive elimination and relay control. Players start a match with three credits. During preparation they may buy either Barrier for two credits or Arc for three. Barrier absorbs half of incoming damage until its 30-point capacity is spent. Arc unlocks the alternate weapon for the round. Winners earn three credits and other players earn two, up to a balance of nine. The kit resets each round. The balance resets when a new match begins. Use `warmup_ticks` to give players time to choose.

Enable `--cooperative` or set `cooperative = true` with a relay operation map and at least two Aqua starts. Cooperative calibration assigns every player to Aqua. Two players must hold both sites concurrently for their full hold durations. A missed hold resets calibration progress. If fewer than two players remain connected, the match returns to waiting and starts a fresh round when a partner returns. Use this mode independently of `relay_control` and `requisition`.

The tested map limits are four players on Switchyard, eight on Relay 9, and sixteen each on Furnace Quay and Breakwater Terminal. The 32-socket limit includes discovery, new handshakes, and active sessions. See the workload and environment in the [qualification record](verification.md#p0-qualification).

Use `Ctrl+C` to stop gracefully and finalize the replay and metrics. The final metrics sample reports accepted inputs, per-session traffic, connection outcomes, and tick timing. `tick_work_p50`, `tick_work_p95`, and `tick_work_p99` are per-map upper bounds from 100 µs buckets. Ranks at or above 19.9 ms use the observed maximum. `max_tick_lateness` records scheduler delay separately. See the [verification guide](verification.md) for the load test and the [API guide](../api/v1.md) for discovery and session details.
