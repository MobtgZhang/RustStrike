# Playtest and Release Qualification

Use the candidate's immutable revision or archive digest in each report. Record each tested platform, GPU and driver, display and refresh rate, map fingerprint, game mode, player count, and network arrangement. Retain the expected result and the observed result for each exercise.

## Player and Author Sessions

- Ask a new player to launch, adjust one setting, start an offline mission, finish or restart it, and return to the title. Record missed actions, elapsed times, and any readability or control problems. Repeat on the second mission and at a different difficulty.
- Ask an author to create and save a variant of Lock Garden, correct an intentional geometry error, add an original landmark, and open the preview. Record any step that requires help and the resulting map and catalog fingerprints.
- Play relay control with two human teams on separate devices. Record spawn-to-first-contact time, lane choices, wrong turns and missed objectives for each side. Switch uplink roles. Compare credit awards, round results, and replay outcomes across both teams.
- Play calibration with two peers. Try staggered holds, a synchronized hold, timeout and partner rejoin. Record whether each player understands the shared objectives and outcome.
- Repeat a trusted LAN match with reconnect, map change and shutdown. Store server tick percentiles, input acknowledgment percentiles, queued and superseded updates, memory samples, and bytes per peer. Record wired or wireless topology and whether network effects were emulated.

## Candidate Feedback

Begin with invited sessions on qualified devices and trusted endpoints. Use the issue forms for reproducible defects. Confirm the deployment and moderation review before distributing an endpoint beyond the test cohort. Request a brief report with the following fields.

```text
Candidate revision or archive digest
OS, architecture, GPU, driver, resolution and refresh rate
Arena, mode, player count and connection type
Steps and expected behavior
Observed behavior and frequency
Approximate frame or server tick range, if known
Optional screenshot or redacted log excerpt
```

Remove private endpoints, credentials, personal identifiers and local paths from shared logs. Share authoritative recordings only with the operator's approval. Route vulnerabilities through the private process in the security policy. [Security policy](../../SECURITY.md)

Triage crashes, data loss, incorrect results, unrecoverable reconnects, and incompatible published artifacts as release blockers. Prioritize recurring frame-time, audio, control, and navigation problems by affected hardware or game mode. Record the workaround, fix revision, reproduction rate, and retest outcome. Ship after the declared platform and network matrix passes, the known limits are documented, and repeat human sessions find no unresolved blockers.

## Archive Lifecycle

Extract to a user-owned directory and run the executables from there. Keep replay records, custom arenas, and settings outside that directory when replacing the candidate. Uninstall by deleting the extracted directory. The client stores preferences separately in `$XDG_CONFIG_HOME/ruststrike` or `~/.config/ruststrike` on Linux, `%APPDATA%\ruststrike` on Windows, and `~/Library/Application Support/ruststrike` on macOS. Remove those preferences only if a full reset is intended. [Package verification](verification.md#package-test)
