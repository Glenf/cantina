# Bluetooth Source tasks

Spec: [docs/specs/bluetooth-source.md](../specs/bluetooth-source.md) (approved 2026-12-09). Criterion numbers below refer to its acceptance criteria.
Tracker: this file. The repo is public, so tasks are not filed as GitHub issues until the owner says so.

Frontier at publication: **T2** (ready). T1 waits on approval to change cantina-pi3.

---

## T1 · Pi provisioning lets a hand-paired phone play through Cantina's Output

Delivers: after `deploy.sh --setup` on cantina-pi3, a phone paired by hand with `bluetoothctl` plays audibly through the active Output, and the controller stays unpowered at boot.
Boundaries: includes the provisioning steps in `setup.sh` and their seam tests:
- the one-time rfkill unblock
- `libspa-0.2-bluetooth`
- `AutoEnable=false`
- masking `mpris-proxy` for `cantina`
- a WirePlumber fragment for the A2DP sink role with hardware volume off

Also includes recording whether the phone's AVRCP `Volume` still appears on `MediaTransport1` with hardware volume off. That answers the spec's volume risk early. No backend code, no UI.
Closes: 1
Status: done (proof: automated checks as before; phone check 2026-12-09 by owner: hidden while off, Just Works pairing, SBC audio heard on 3.5 mm, stream volume stays 1.00, MediaTransport1.Volume present and follows the phone (127 → 31) without changing loudness; power off disconnects the phone)
Blocked by: none
Waiting on: owner approval to change cantina-pi3 (research §6, steps 1–2)

### Acceptance check
After a reboot, `bluetoothctl show` reports `Powered: no` and a phone scan does not find Cantina. After `bluetoothctl power on` and a manual pair, the phone's music plays from the 3.5 mm Output.

### Proof
On cantina-pi3: `deploy.sh --setup`, reboot, `bluetoothctl show`, then a phone scan. Then power on, pair by hand, play, and listen. Capture `wpctl status` with the Bluetooth stream listed and `busctl introspect org.bluez <transport path> org.bluez.MediaTransport1` showing `Volume` (or its absence). Locally: `deploy/rpi/tests/deploy-setup.test.sh`.

### Seam
- Catches: package, config and rfkill state; the audio path from phone to Output; whether AVRCP volume survives with hardware volume off.
- Misses: anything Cantina does; behaviour after a fresh SD-card install (only this Pi is checked).

### Likely files
- `deploy/rpi/setup.sh`: the provisioning steps
- `deploy/rpi/templates/`: the WirePlumber fragment and the BlueZ `main.conf` drop-in
- `deploy/rpi/tests/deploy-setup.test.sh`: seam test
- `docs/raspberry-pi.md`: replace the "disable-bt" hint

Orientation only. The code wins.

### Notes
Keep `deploy.sh` working on macOS `/bin/bash` 3.2. The research file §6 lists the commands. If AVRCP `Volume` is absent with hardware volume off, record it: it decides T5's fallback, which the spec names as an open risk.

---

## T2 · Bluetooth appears as a disabled Source that Settings can switch

Delivers: Player State lists a `bluetooth` Source with `enabled: false` by default. A Settings user can switch it on or off from Settings → Sources. The change shows at once over HTTP and WebSocket and survives a restart of `cantina-server`. Events from a disabled Source never change the active Source.
Boundaries: includes
- a `Bluetooth` `SourceId`
- the Source interface change (desired-enabled command, "can be switched off" capability, delete the unused `id()`)
- Coordinator-owned `enabled` with its own persisted file in the settings directory, default off
- a session-guarded route, the OpenAPI and TS regeneration
- the Settings → Sources switch and Bluetooth label and icon in the UI
- a mock Bluetooth Source for mock mode
- Coordinator tests for "disabled events are ignored" and the persisted flag

No BlueZ, no Linux adapter (T3).
Closes: 11 (in part: events from a disabled Source are ignored)
Status: done (proof: cargo test + clippy, vp check + test; mock-mode /settings/sources rendered Off then On, persisted across restart, 401 without session, disabled cast ignored)
Blocked by: none
Waiting on: none

### Acceptance check
In mock mode, a fresh settings directory shows Bluetooth as "Off" in Settings → Sources, and `GET /api/player` has `sources.bluetooth.enabled == false`. Switching it on while logged in flips both at once. After a restart it is still on. The same request without a session gets a Problem 401. With Bluetooth off, `POST /api/mock/cast/bluetooth` does not make it the active Source.

### Proof
`cargo test --workspace` (Coordinator tests through `AppHandle` with two recording adapters; HTTP tests for the route and guard). `cargo clippy --workspace --all-targets --all-features -- -D warnings`. `vp run check` and `vp test --run`. A rendered page in a browser: `cantina-server` in mock mode with the built SPA, `/settings/sources` logged in, screenshots with the switch off and on.

### Seam
- Catches: `enabled` ownership, persistence across restart, gating of events, session guard, wire shape and drift, what the Settings page shows.
- Misses: real BlueZ power state; phones.

### Likely files
- `backend/src/model.rs`: `SourceId`, `SourceStatus`
- `backend/src/source.rs`: the Source interface
- `backend/src/coordinator.rs`: the enabled owner, request, gating and tests
- `backend/src/mock.rs`: the mock Bluetooth Source
- `backend/src/main.rs`: wiring and the persisted-flag path
- `backend/src/http/{contract,handlers,mod,tests}.rs`: route, wire types and tests
- `openapi.json`, `frontend/src/lib/types/api.generated.ts`: regenerated
- `frontend/src/lib/types/cantina.ts`, `cantina.test.ts`: Source lists and the guard; the test that rejects `'bluetooth'` flips
- `frontend/src/routes/settings/sources/+page.svelte`: the switch
- `frontend/src/lib/components/{SourceIcon,SourceStrip,NowPlaying}.svelte`: the Bluetooth label, icon and token

Orientation only. The code wins.

### Notes
ADR-0001: resource-oriented route under `/api/settings/…`, `{version, data}` envelope, Problem errors with a typed code. ADR-0002: the Rust types are the source of truth; regenerate both artifacts. AirPlay reports itself as not switchable and stays enabled. The Output switch (`put_audio` → `select_output`) is the precedent for a live Coordinator request.

---

## T3 · The Bluetooth adapter keeps BlueZ power matching "enabled"

Delivers: on the Pi, switching Bluetooth on powers the controller and makes it connectable. Switching it off disconnects phones and powers the controller down. The state is restored after bluetoothd or Cantina restarts. An rfkill-blocked controller shows as unavailable, not as off.
Boundaries: the Linux zbus adapter for `Adapter1` power, connectable state and availability, wired in `main.rs`. No playback state, metadata, volume or pairing.
Closes: 2, 3, 4, 8
Status: done (proof on cantina-pi3 2026-12-09, deployed rebased branch: [2] Settings on -> Powered yes, phone connects, ActiveEnterTimestamp unchanged; [3] reboot while on -> Powered yes, phone connects (iPhone needed a tap) and plays without Settings; [8] off during playback -> phone disconnected, Powered no, UI disabled; [4] reboot while off -> 27 samples over 150 s all Powered no, phone cannot connect; bluetoothd restart while on -> PowerOn + MakeConnectable within ~1 s)
Blocked by: T1, T2
Waiting on: none

### Acceptance check
On cantina-pi3, the Settings switch on makes a hand-paired phone able to connect within seconds, with no restart of `cantina.service`. A reboot keeps it on and the phone reconnects. The switch off during playback stops the audio and disconnects the phone. A reboot while off keeps a paired phone out throughout.

### Proof
On cantina-pi3: `bluetoothctl show` and a phone, for each of criteria 2, 3, 4 and 8. `systemctl --user show cantina -p ActiveEnterTimestamp` is unchanged across the switch. `sudo systemctl restart bluetooth` while on, then the state comes back. `deploy/rpi/build.sh` cross-compiles cleanly.

### Seam
- Catches: BlueZ power and connection obeying "enabled"; reconciliation; availability when blocked.
- Misses: playback events; audio quality.

### Likely files
- `backend/src/adapters/bluetooth.rs` (new): Linux adapter
- `backend/src/adapters/mod.rs`
- `backend/src/main.rs`
- `backend/Cargo.toml`: zbus features if needed

Orientation only. The code wins.

### Notes
Follow `adapters/airplay.rs` for supervising D-Bus connections and shutdown. Verify Linux compilation via `deploy/rpi/build.sh`.

---

## T4 · Phone playback drives Player State and Handoff

Delivers: a connected phone's playing, paused or stopped state and its track info appear in Player State. Play, pause, next and previous reach the phone. A phone that starts playing takes over from AirPlay, and AirPlay starting pauses the phone, or disconnects it if it ignores the pause.
Boundaries: `MediaTransport1` state, `MediaPlayer1` metadata and control, and pause-or-drop. Coordinator tests for handoff in both directions and the stale pause-or-drop guard. No volume, no pairing, no artwork.
Closes: 7, 11 (in part: handoff and stale drop)
Status: done (proof on cantina-pi3 2026-12-09 with an iPhone and a Mac AirPlay sender: [7] AirPlay -> Bluetooth handoff with title/artist/position/duration, AirPlay stopped; web UI pause/play/next/previous reach the phone; paused phone stays active and keeps its track for 2 min 40 s; Bluetooth -> AirPlay pauses the phone and it stays connected; phone disconnect -> Stopped, no track, no controls; [11] two-Source Coordinator tests green)
Known issue (deferred by owner 2026-12-09): disconnecting a paused phone produced a brief spurious Bluetooth Playing, which handed off from AirPlay for ~27 s. Likely cause, unconfirmed: during teardown the transport still reads active while MediaPlayer1 is gone or reports stopped, and the rule at adapters/bluetooth.rs:81 treats that as Playing. Confirm with dbus-monitor on the system bus during a disconnect before fixing.
Blocked by: T3
Waiting on: none

### Acceptance check
On cantina-pi3, play on the phone: the web UI shows Bluetooth active with the track title, and AirPlay pauses. Start AirPlay: the phone stops and AirPlay is active. The web UI's pause and next work on the phone.

### Proof
On cantina-pi3 with a phone and an AirPlay sender, both directions; the web UI open. `cargo test --workspace` for the two-Source Coordinator tests through `AppHandle`.

### Seam
- Catches: event mapping, Handoff in both directions, the stale-drop guard, transport commands.
- Misses: volume; pairing; how an idle phone reports state over time (watch for the spec's `Stopped` risk).

### Likely files
- `backend/src/adapters/bluetooth.rs`
- `backend/src/coordinator.rs` (tests)

Orientation only. The code wins.

### Notes
If an idle phone reports `Stopped` and clears its track or flickers the active Source, stop. That is the spec's open risk, and it reopens architecture candidate 4: report it, don't patch around it.

---

## T5 · The phone's volume mirrors the master Volume Level

Delivers: moving the phone's volume slider changes Cantina's master Volume Level, and moving Cantina's slider moves the phone's. The Bluetooth stream's own PipeWire volume stays at 100%.
Boundaries: AVRCP absolute volume through `MediaTransport1.Volume`, mapped like AirPlay's sender volume, but without the `initial` push: the phone's volume wins on connect. Volume only.
Closes: 9
Status: done (proof: phone check 2026-12-09 by owner: phone buttons move the UI slider and the UI slider moves the phone's, while playing. The initial push was dropped by owner decision: the iPhone restores its own remembered volume when playback starts, about 2-7 s after connecting, and overrode every push.)
Blocked by: T4
Waiting on: none (T1: AVRCP `Volume` present and follows the phone with hardware volume off)

### Acceptance check
On cantina-pi3, the phone's volume buttons move the UI's master slider. The UI slider moves the phone's slider. `wpctl get-volume` on the Bluetooth stream reads 1.00 throughout.

### Proof
On cantina-pi3 with a phone: both directions; `wpctl status` / `wpctl get-volume <stream id>`.

### Seam
- Catches: volume mapping and its direction, the initial push on connect.
- Misses: phones that do not support absolute volume.

### Likely files
- `backend/src/adapters/bluetooth.rs`

Orientation only. The code wins.

### Notes
If T1 found no AVRCP `Volume` with hardware volume off, this task is blocked on a design change: the spec's fallback is to ignore phone volume. Report it rather than choosing.

---

## T6 · Settings opens a pairing window

Delivers: while Bluetooth is on, a Settings user presses "Pair a phone". For about three minutes Cantina is discoverable under its device name, and a phone pairs without a code and is trusted. Starting pairing without a session, or while Bluetooth is off, returns a Problem error.
Boundaries: a `NoInputNoOutput` `Agent1` that accepts only while the window is open, the window itself, the route, and the button. No device list and no forget (T7).
Closes: 5, 6
Status: done (proof: phone check 2026-12-09 by owner: not visible while closed; "Pair a phone" made Cantina Pi3 visible, the phone paired without a code and played, and the device is Paired and Trusted; the window closed after 180 s (Discoverable and Pairable no); the phone reconnected outside the window with no agent call. HTTP tests cover the no-session and Bluetooth-off errors. Screenshot from mock mode.)
Blocked by: T3
Waiting on: none

### Acceptance check
On cantina-pi3, press "Pair a phone": a new phone finds Cantina by name and pairs without a code. After the window, a second phone's scan does not find Cantina, and the first phone reconnects later. The route returns a Problem error without a session, and another while Bluetooth is off.

### Proof
On cantina-pi3 with two phones. HTTP tests for the guard and the off-state error. A rendered `/settings/sources` page with the window open, as a screenshot.

### Seam
- Catches: the agent's accept window, discoverability timing, the guard, the button's states.
- Misses: man-in-the-middle during the window (an accepted risk in the spec).

### Likely files
- `backend/src/adapters/bluetooth.rs`
- `backend/Cargo.toml`: the zbus `service` feature for the agent
- `backend/src/http/*`
- `frontend/src/routes/settings/sources/+page.svelte`

Orientation only. The code wins.

### Notes
Do not log phone names or addresses (GDPR, spec decision).

---

## T7 · Settings lists and forgets paired phones

Delivers: Settings → Sources lists the paired phones by name, and "forget" removes one so it cannot reconnect without pairing again.
Boundaries: listing BlueZ `Device1` objects that are paired, `Adapter1.RemoveDevice`, the route, and the list UI. No pairing.
Closes: 10
Status: done (proof: phone check 2026-12-09 by owner: Settings listed the paired phone by name with Forget; forget disconnected it and removed it from BlueZ (0 paired); its reconnect failed; it paired again through the window and the list showed it while the window was open (fix c8d0671). The log line names no phone. HTTP tests cover the session guard and the 404. Screenshot from mock mode.)
Blocked by: T3
Waiting on: none

### Acceptance check
On cantina-pi3, with a hand-paired phone, Settings lists it. Press forget: it disappears, and the phone's reconnect fails until it pairs again.

### Proof
On cantina-pi3 with a phone. HTTP tests for the session guard. A rendered `/settings/sources` page with one paired phone, as a screenshot.

### Seam
- Catches: the list, removal, the guard, what the page shows.
- Misses: phones that cache the pairing and retry. BlueZ refuses those, which the reconnect attempt shows.

### Likely files
- `backend/src/adapters/bluetooth.rs`
- `backend/src/http/*`
- `frontend/src/routes/settings/sources/+page.svelte`

Orientation only. The code wins.

### Notes
Phone names and addresses are personal data. Show them only behind the session, and never log them.
