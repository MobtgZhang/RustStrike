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
| `record`, `metrics` | New local paths for replay and metrics output. |
| `ticks` | Optional tick limit for reproducible runs. |
| `seed` | Initial match random seed. |
| `handshake_timeout_ms`, `idle_timeout_ms`, `rejoin_window_ms` | Connection timeouts from 10 to 60,000 ms. Defaults are 3,000, 5,000, and 15,000 ms. |
| `rules` | Table containing `warmup_ticks`, `round_ticks`, `between_ticks`, and `score_limit`. |
| `rule_mod` | Optional local WASM module. See the [rule extension guide](../api/rule-mod-v1.md). |

In a private match, give authorized players a high-entropy token through a private channel. Each client can use `--token-file PATH`. Discovery is open in both modes. The token controls joining and rejoining. OS permissions control server operation. Use the service on loopback, a trusted LAN, or within an encrypted tunnel.

Use `Ctrl+C` to stop gracefully and finalize the replay and metrics. The final metrics sample reports accepted inputs, per-session traffic, connection outcomes, and tick timing. See the [verification guide](verification.md) for the load test and the [API guide](../api/v1.md) for discovery and session details.
