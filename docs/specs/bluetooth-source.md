# Bluetooth Source spec

Status: approved
Owner: Tommi Pääkkö (approved 2026-12-09)
Goal: a phone can play to Cantina over Bluetooth once a Settings user has switched Bluetooth on, and never before.

## Current state

- AirPlay is the only Source: `SourceId` has one variant (`backend/src/model.rs:14-20`), and the wire type `SourcesView` has a single `airplay` field (`backend/src/http/contract.rs:597-598`).
- The Source interface is `id()` plus `send_command()` (`backend/src/source.rs:52-58`). Nothing calls `id()`. Each adapter starts and supervises itself outside that interface (`backend/src/adapters/airplay.rs:67-86`, `backend/src/mock.rs:348-373`, `backend/src/main.rs:41-65`).
- A Source has no on/off state, only `available`, meaning the daemon can be reached (`backend/src/model.rs:193-197`). The Coordinator hands off to any Source that reports `Playing`, without checking anything else (`backend/src/coordinator.rs:343-358`).
- The Coordinator's handoff generation and stale pause-or-drop guard (`backend/src/coordinator.rs:269-295`) have no tests with two Sources: every Coordinator test uses AirPlay alone.
- Settings persist only `device_name`, and applying them restarts Cantina's services (`backend/src/settings.rs:273-276`, `deploy/rpi/apply-settings.sh:30-56`). The Output choice is the precedent for a live change: the handler calls the Coordinator (`backend/src/http/handlers.rs:633-641`).
- On cantina-pi3 (Pi 3B):
  - The Bluetooth controller is rfkill soft-blocked, and that state persists across boots.
  - `libspa-0.2-bluetooth` is not installed.
  - BlueZ 5.82 runs with its defaults, including `AutoEnable=true`.
  - `mpris-proxy` runs for user `cantina` and exports AirPlay's player to BlueZ.
  - The headless WirePlumber override is already correct.

  Source: [research §1–§3, §5.5](../research/bluetooth-a2dp-sink-pi3.md).

## Desired end state

Cantina has a second Source, Bluetooth.

- **Off by default.** While off, the Pi is not discoverable and not connectable, and no phone, not even an already paired one, can play to it.
- **Switching on and off.** A Settings user, behind the PIN, switches Bluetooth on or off. The change takes effect immediately and survives reboots.
- **Pairing.** While Bluetooth is on, a Settings user can open a short pairing window. A phone pairs without a code and is remembered, so it reconnects later on its own.
- **Forgetting.** A Settings user can see the paired phones and forget any of them.
- **Handoff.** A phone that starts playing becomes the active Source through the existing Handoff, and AirPlay is paused. When another Source starts, the phone is paused, or disconnected if it ignores the pause.
- **Volume.** Cantina's master Volume Level stays the only loudness. The phone's slider follows it and moves it. Unlike AirPlay, the phone's volume wins on connect: an iPhone restores its remembered volume for Cantina when playback starts, so Cantina adopts it rather than pushing its own level (owner decision 2026-12-09, after the Pi proof).
- **Player State.** Each Source shows whether it is enabled. AirPlay is always enabled and cannot be switched off.

## Decisions

| Decision | Chosen | Rejected, and why |
|---|---|---|
| Who may turn Bluetooth on | A Settings user, from the PIN-protected web UI | Always on like AirPlay: Bluetooth could cause issues and must be opted into (user, 2026-12-09). |
| How long it stays on | Until it is switched off, including across reboots | Auto-off after idle, or off at reboot: a headless Cantina must keep accepting a household's phones without someone opening Settings (user, 2026-12-09). |
| How phones pair | A time-boxed pairing window opened from Settings. Just Works: no code, the paired phone is trusted. | Always pairable while on: any neighbour could pair. Pairing only over SSH: guests could not pair (user, 2026-12-09). |
| Owner of "enabled" | The Coordinator, as part of Player State. It is persisted in a small file of its own in the settings directory and read at startup. | Kept in `settings.env`: saving there runs the restart pipeline. Kept only in BlueZ (`Powered`): BlueZ has no Source concept, and the Coordinator could not ignore a disabled Source's events. |
| How "enabled" reaches the hardware | The Coordinator sends the desired state through the Source interface. The Bluetooth adapter runs all the time and reconciles BlueZ to that state, again after bluetoothd or Cantina restarts. | The Coordinator starts and stops the adapter task: a crashed or stopped task leaves BlueZ unmanaged and possibly connectable while the UI says off. AirPlay is a separate systemd unit that a task stop cannot reach either. |
| Pre-Cantina boot window | `AutoEnable=false` in BlueZ, so the controller stays unpowered until Cantina powers it | BlueZ default `AutoEnable=true` powers the controller at boot. A trusted phone could then connect before Cantina starts and applies "off". |
| Source interface | It gains the desired-enabled command and a "can be switched off" capability. The unused `id()` is deleted. | A second interface just for switchable Sources: two adapters, one seam, and the Coordinator would branch on type. |
| `mpris-proxy` | Masked for user `cantina` | Left running: it lets a phone see and control AirPlay through AVRCP, bypassing Cantina's Handoff, and Cantina reads BlueZ directly anyway. Reversible if the Pi test shows no harm (decided by the agent, who owns it, 2026-12-09). |
| Phone volume | BlueZ hardware volume is off in WirePlumber, so the phone's slider does not attenuate the Bluetooth stream. Cantina mirrors the phone's AVRCP volume to the master Volume Level, as with AirPlay. | PipeWire's default (the phone sets a per-stream volume): a second hidden loudness under the master. |
| Cover art | None for Bluetooth | AVRCP cover art needs BlueZ experimental mode and obexd ([research §5.4](../research/bluetooth-a2dp-sink-pi3.md)). |
| Paired-phone data (GDPR) | Names and addresses stay only in BlueZ's store, are not logged, and are shown and forgettable in Settings | A copy in Cantina: a second store of personal data with no use. |

## Acceptance criteria

1. On a fresh install, a phone cannot find or connect to Cantina. Proof: a phone scan near the Pi, plus `bluetoothctl show` reporting `Powered: no`.
2. Switching Bluetooth on in Settings makes Cantina connectable within seconds, without restarting `cantina.service`. Proof: the Settings switch, then a phone connects; `systemctl --user show cantina -p ActiveEnterTimestamp` is unchanged.
3. Bluetooth stays on after a reboot, and a paired phone reconnects and plays without anyone opening Settings. Proof: reboot the Pi, then connect from the phone.
4. Bluetooth stays off after a reboot when it was off. A previously paired phone cannot connect at any point during or after boot. Proof: reboot with the phone set to auto-connect, and check `bluetoothctl show` and the phone.
5. "Pair a phone" lets a new phone find Cantina by its device name and pair without a code. After the window, Cantina is no longer discoverable, and the phone reconnects later. Proof: pair from a phone, wait out the window, then scan from a second phone.
6. Pairing cannot be started without a Settings session, or while Bluetooth is off. Proof: the API returns a Problem error with no session, and another one while off.
7. A playing phone becomes the active Source and AirPlay is paused. AirPlay starting stops the phone's playback. Proof: on the Pi, both directions, with the web UI showing the active Source.
8. Switching Bluetooth off while a phone plays stops the audio and disconnects the phone within seconds, and the UI shows Bluetooth disabled. Proof: the Settings switch during playback.
9. One loudness: moving the phone's slider changes Cantina's master Volume Level in the UI, and moving Cantina's slider moves the phone's. The Bluetooth stream's own PipeWire volume stays at 100%. Proof: both sliders on the Pi; check the stream with `wpctl status` and `wpctl get-volume`.
10. Settings lists the paired phones, and "forget" removes one so it can no longer connect without pairing again. Proof: forget a phone in Settings, then try to reconnect from it.
11. Coordinator behaviour with two Sources is pinned: handoff in both directions, a stale pause-or-drop being skipped, and events from a disabled Source being ignored. Proof: Coordinator tests through `AppHandle`, green in CI.

## Seams

| Seam | What it catches | What it misses |
|---|---|---|
| Coordinator through `AppHandle`, with recording adapters | Handoff, stale-drop guard, enabled gating, persisted-flag load | Whether BlueZ actually obeys; real D-Bus timing |
| HTTP: Settings and player endpoints (`/api/*`) | Session and PIN guard, Problem errors, the `enabled` field on the wire, OpenAPI drift | What the phone sees; reboot behaviour |
| BlueZ over D-Bus on the Pi (`bluetoothctl show`, `busctl`) | Powered, Discoverable, Pairable and connectable state matching "enabled"; reconciliation after a bluetoothd restart | Audio path and quality; PipeWire volume |
| Phone plus speaker on the Pi | Pairing, reconnect, audible playback, handoff, dropouts under Wi-Fi load | Exact cause of a failure; anything off-Pi |
| Web UI Settings and now-playing | Switch, pairing window, device list, Source enabled state | API clients; hardware state |

## Not being done

- Sending Sources as a map keyed by `SourceId` on the wire (architecture candidate 6). Bluetooth adds a field to the existing shape.
- Connection-aware Source events, separating "connected, idle" from "gone" (candidate 4). Revisit if acceptance criterion 7 or 9 fails because an idle phone reports `Stopped`.
- AAC and LDAC: not available on this Pi build ([research §2.3](../research/bluetooth-a2dp-sink-pi3.md)).
- Bluetooth cover art.
- More than one phone playing at a time. The newest playing phone wins through the normal Handoff.
- Making AirPlay switchable.

## Open risks

- **Volume mirroring.** It depends on the phone and BlueZ reporting AVRCP absolute volume with hardware volume off in WirePlumber; this is untested on hardware ([research §5.3](../research/bluetooth-a2dp-sink-pi3.md)). It would show as acceptance criterion 9 failing. The fallback is to ignore phone volume, which changes the volume decision.
- **Wi-Fi coexistence on the Pi 3B.** cantina-pi3 runs 2.4 GHz-only Wi-Fi on channel 13 with no Ethernet. Dropouts would show in the phone-plus-speaker seam. The shape does not change; the recommended hardware might ([research §4](../research/bluetooth-a2dp-sink-pi3.md)).
- **Idle phones reporting `Stopped`.** The Coordinator clears the track on `Stopped` (`backend/src/coordinator.rs:363-366`). An idle phone could lose its metadata or flicker the active Source. That would bring candidate 4 into scope.
- **Unknown origin of the rfkill block.** If something re-blocks Bluetooth at boot, criterion 3 fails. The adapter must report the blocked state as unavailable, not as off.
- **Just Works pairing.** It has no protection against an active attacker in range while the window is open. The mitigation is the short window behind the PIN.

## Research notes

- Pi state, packages, permissions, codecs, coexistence, BlueZ and WirePlumber defaults, and the verification plan: [bluetooth-a2dp-sink-pi3.md](../research/bluetooth-a2dp-sink-pi3.md). Its §6 plan: steps 1–2 change the Pi and need approval.
- General model support and stack: [bluetooth-a2dp-sink-rpi-2026.md](../research/bluetooth-a2dp-sink-rpi-2026.md).
- Source design friction (architecture review, 2026-12-09): the Source interface lacks a lifecycle; "enabled" has no owner; about 14 edit sites per new `SourceId`; no two-Source handoff tests. Candidates 1 and 2 were chosen (user, 2026-12-09).
- Partly verified claims:
  - `mpris-proxy` behaviour is cited from BlueZ 5.82 source without a full read.
  - The CYW43438 coexistence claims come from datasheet search excerpts.

  Both are marked in the research file.
