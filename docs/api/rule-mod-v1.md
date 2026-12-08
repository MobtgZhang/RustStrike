# Server Rule Extensions v1

Operators can set `rule_mod` to a local `.wasm` file in the server TOML. Paths resolve from the configuration file. A module runs once during startup and can adjust warmup, live-round and intermission lengths, and the score limit. Restart the server to apply module or configuration changes. Capability discovery and replays use the effective rules. Clients join and play recordings normally.

The example changes the score limit to 2. Compile the included source with WABT's `wat2wasm`.

```sh
wat2wasm assets/mods/short-match.wat -o assets/mods/short-match.wasm
```

Add this key before the `[rules]` table in `configs/server.toml`. Run `ruststrike-server --config configs/server.toml --check-config` before starting the match.

```toml
rule_mod = "../assets/mods/short-match.wasm"
```

## ABI

Export `ruststrike_rule_v1(i32, i32) -> i32`. The server calls it in rule ID order. The first argument is the rule ID and the second is its configured or default value. Return the second argument unchanged to preserve a rule. The server applies all four results together after validation.

| ID | Setting | Range |
| --- | --- | --- |
| 0 | `warmup_ticks` | 1–3600 |
| 1 | `round_ticks` | 60–72000 |
| 2 | `between_ticks` | 1–3600 |
| 3 | `score_limit` | 1–30 |

## Execution Limits

Wasmi runs the module in an isolated instance. The module limit is 64 KiB. It may use one page of linear memory, a 64 KiB value stack, and up to 64 call levels. It has no tables or host imports. The start function and the four calls share 100,000 units of fuel. Invalid modules, resource violations, traps, missing exports, and invalid rule values fail preflight. Normal startup logs errors and falls back to the TOML rules. The extension interface only passes rule identifiers and their values at startup.
