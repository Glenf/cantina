# Cantina Research: Bluetooth A2DP Sink on Raspberry Pi (Late 2026)

Date: 2026-12-07  
Target project: **Cantina** (Raspberry Pi audio receiver appliance: Rust backend + SvelteKit SPA + PipeWire, running AirPlay / Spotify Connect / Caldera under one lingering `cantina` user; see [rpi-install-base.md](../rpi-install-base.md))  
Question: Can a Pi running Cantina act as a Bluetooth audio sink (a phone streams A2DP audio to the Pi, and the Pi plays it)? Which Pi models support this?  
Verification policy: Each claim is cited to the source that owns it: Raspberry Pi documentation and packages, BlueZ source and docs, PipeWire and WirePlumber source and docs, Debian package pages, and kernel source. BlueZ, PipeWire, and WirePlumber docs were read from `master`. Where `master` may differ from the version packaged in trixie, the text says so. Unverified points are marked **Gap**.

---

## TL;DR

- **Feasible: yes.** Raspberry Pi OS Lite (trixie) already ships `bluez` and `bluez-firmware` ([pi-gen stage2 package list](https://github.com/RPi-Distro/pi-gen/blob/master/stage2/01-sys-tweaks/00-packages)). PipeWire's `libspa-0.2-bluetooth` plugin supports the `a2dp_sink` role ([WirePlumber Bluetooth config](https://pipewire.pages.freedesktop.org/wireplumber/daemon/configuration/bluetooth.html)). By default it plays a connected phone's stream to the speakers (`bluez5.media-source-role = playback`, [same page](https://pipewire.pages.freedesktop.org/wireplumber/daemon/configuration/bluetooth.html)). Cantina's existing WirePlumber override already sets `monitor.bluez.seat-monitoring = disabled`. That is the setting a headless, lingering-user PipeWire needs for Bluetooth ([deploy/rpi/templates/wireplumber-50-headless.conf](../../deploy/rpi/templates/wireplumber-50-headless.conf)).
- **Current hardware targets:** the **Pi 2B has no radio**. It needs a USB Bluetooth dongle. The **Pi 3B has Bluetooth 4.1**, and its Wi-Fi is **2.4 GHz only**, on the same combo chip ([sbc-models.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/sbcs/sbc-models.adoc)).
- **Recommended model:** a **Pi 3B+, 4B or 5** (dual-band Wi-Fi plus Bluetooth 4.2/5.0 on a CYW43455). Put Wi-Fi on **5 GHz** or Ethernet so that Wi-Fi and Bluetooth do not share 2.4 GHz.
- **Codecs on stock trixie:** **SBC / SBC-XQ and aptX / aptX-HD only, as a sink.** **AAC is not available** (Debian and Raspberry Pi build PipeWire without FDK-AAC). **LDAC cannot be decoded** (PipeWire 1.4.2 has no LDAC decoder, and Debian ships only the LDAC *encoder*). iPhones therefore fall back to **SBC**.
- **Cantina integration:** use the `zbus` crate the backend already has, on the **system** bus (`org.bluez`). Detect a stream with `MediaTransport1.State` (`idle` / `pending` / `active`). Read metadata and send transport commands with `MediaPlayer1` (AVRCP). For Handoff, call `MediaPlayer1.Pause()` or `Device1.Disconnect()`. Pairing needs an `org.bluez.Agent1` object with `NoInputNoOutput`, and that needs zbus's `service` feature (today the backend enables only `proxy`).

---

## Part 1: Hardware

### 1.1 Built-in Bluetooth by model

| Model | Built-in Bluetooth | Wi-Fi band | Radio chip (from Raspberry Pi firmware file names) | RAM | Source |
|---|---|---|---|---|---|
| Pi 1 A/B/A+/B+, **Pi 2B**, Pi Zero (non-W) | **None** | None | None | — | [sbc-models.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/sbcs/sbc-models.adoc) (no wireless module listed for Pi 2B or earlier); [zero-intro.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/zero/zero-intro.adoc) ("models without the W suffix have no wireless capabilities") |
| **Pi 3B** | 4.1 + BLE | 2.4 GHz only (802.11b/g/n) | BCM43430 family (`brcmfmac43430-sdio.raspberrypi,3-model-b.*`) | 1 GB | [sbc-models.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/sbcs/sbc-models.adoc); [firmware-nonfree trixie](https://github.com/RPi-Distro/firmware-nonfree/tree/trixie/debian/added-firmware/brcm) |
| Pi 3B+ / 3A+ | 4.2 + BLE | 2.4 / 5 GHz (802.11b/g/n) | CYW43455 (`brcmfmac43455-sdio.raspberrypi,3-model-b-plus.*`) | 1 GB (3B+) / 512 MB (3A+) | same |
| Pi 4B | 5.0 + BLE | 2.4 / 5 GHz (802.11ac) | CYW43455 (`…,4-model-b.*`) | 1–8 GB | same |
| Pi 5 | 5.0 + BLE | 2.4 / 5 GHz (802.11ac) | CYW43455 (`…,5-model-b.*`) | 1–16 GB | same |
| Pi Zero W / WH | 4.0 + BLE (per Raspberry Pi docs) | 2.4 GHz only | BCM43430 (`…,model-zero-w.*`) | 512 MB | [zero-models.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/zero/zero-models.adoc) |
| Pi Zero 2 W | 4.2 + BLE | 2.4 GHz only | BCM43430 / 43430B0 / 43436 variants (`…,model-zero-2-w.*`) | 512 MB | same; [firmware-nonfree trixie](https://github.com/RPi-Distro/firmware-nonfree/tree/trixie/debian/added-firmware/brcm) |
| Pi 400 / 500 / 500+ | Bluetooth 5 + BLE | 2.4 / 5 GHz (802.11ac) | 43455 (`…,500.txt` exists for the 500) | 4 / 8 / 16 GB | [keyboard-computers/intro.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/keyboard-computers/intro.adoc) |
| CM4 / CM5 (wireless variants only) | Bluetooth 5 + BLE | 2.4 / 5 GHz (802.11ac) | 43455 (`…,4-compute-module.txt`, `…,5-compute-module.txt`) | varies | [compute-module/introduction.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/compute-module/introduction.adoc) ("Compute Modules 4 and 5 offer optional Wi-Fi and Bluetooth") |

Notes:
- The Raspberry Pi documentation does not name the radio chip for every board. The chip column is inferred from the per-board NVRAM and firmware file names in Raspberry Pi's own `firmware-nonfree` package ([RPi-Distro/firmware-nonfree, trixie](https://github.com/RPi-Distro/firmware-nonfree/tree/trixie/debian/added-firmware/brcm)) and from the Bluetooth patch files in `bluez-firmware` (`BCM43430A1.hcd`, `BCM43430B0.hcd`, `BCM4345C0.hcd`, `BCM4345C5.hcd`; [RPi-Distro/bluez-firmware](https://github.com/RPi-Distro/bluez-firmware/tree/HEAD/debian/firmware/broadcom)).
- On the Zero W, Zero 2 W, 3 and 4, the onboard Bluetooth controller uses the PL011 `UART0`. The mini UART is then the primary UART on GPIO 14/15 ([configuration/interfaces.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/configuration/interfaces.adoc)). Nothing in Cantina uses the GPIO UART, so this conflict does not apply.
- **Conflict with the current install doc:** [rpi-install-base.md](../rpi-install-base.md) §5 Stage 1 suggests `dtoverlay=disable-bt` on the Pi 3B. That overlay disables onboard Bluetooth ([firmware overlays README](https://github.com/raspberrypi/firmware/blob/master/boot/overlays/README), `disable-bt`; on the Pi 5 it is `disable-bt-pi5`). A Bluetooth Source requires removing that line.

### 1.2 Models without a radio (Pi 2B): USB dongle

BlueZ talks to any HCI controller. USB controllers use the kernel's generic `btusb` driver ("Bluetooth HCI USB driver. This driver is required if you want to use Bluetooth devices with USB interface", [drivers/bluetooth/Kconfig](https://github.com/torvalds/linux/blob/master/drivers/bluetooth/Kconfig), `BT_HCIBTUSB`). With a dongle, the BlueZ / PipeWire stack below is the same as with onboard Bluetooth.

**Gap:** Whether a particular dongle works depends on its chipset firmware being in `firmware-*` packages. Raspberry Pi does not publish a compatibility list. Choose a dongle whose chipset has in-kernel `btusb` support and firmware in Debian, and test it on the Pi 2B.

### 1.3 Wi-Fi / Bluetooth coexistence on the onboard combo chip

- The CYW43455 is a "single-chip combo device" with **1x1 SISO** Wi-Fi and Bluetooth. It offers an "option for separate BT antenna" ([Infineon CYW43455 product page](https://www.infineon.com/cms/en/product/wireless-connectivity/airoc-wi-fi-plus-bluetooth-combos/wi-fi-5-802.11ac/cyw43455/)). The Raspberry Pi docs describe each board's module as "a radio module that acts as two components" ([sbc-models.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/sbcs/sbc-models.adoc)).
- Raspberry Pi's 43455 NVRAM enables firmware Bluetooth coexistence (`btc_mode=1`, plus `btc_params*` tuning) ([brcmfmac43455-sdio.txt](https://github.com/RPi-Distro/firmware-nonfree/blob/trixie/debian/added-firmware/brcm/brcmfmac43455-sdio.txt)). Wi-Fi and Bluetooth airtime on 2.4 GHz is therefore arbitrated by firmware, not run in parallel.
- **What this means for Cantina (inference, not measured):** Classic Bluetooth always uses 2.4 GHz. On the **Pi 3B** and Zero (2) W, Wi-Fi is also 2.4 GHz only, so an A2DP stream and network traffic share one 2.4 GHz radio. The Pi 3B is the worst case. On a 3B+/4B/5 with Wi-Fi on 5 GHz, or on Ethernet, Bluetooth has the 2.4 GHz band to itself.
- **Does this hurt AirPlay or Spotify quality?** Only one Source plays at a time (Handoff), so concurrent Bluetooth audio plus AirPlay audio is not the normal case. The real risks are (a) Bluetooth stutter while Wi-Fi carries other traffic (web UI, Plex artwork, Spotify prefetch) on a 2.4 GHz-only board, and (b) AirPlay jitter if a phone stays connected to the Pi's Bluetooth while AirPlay plays. **Gap:** No primary source quantifies this on Raspberry Pi hardware. Measure it on the Pi 3B: A2DP plus an `iperf3` run on 2.4 GHz Wi-Fi, and listen for dropouts.

---

## Part 2: Software stack on Raspberry Pi OS (trixie)

### 2.1 Package versions

| Package | Debian trixie | Raspberry Pi archive (trixie, arm64) | Source |
|---|---|---|---|
| `bluez` | 5.82-1.1 | 5.82-1.1+rpt2 | [packages.debian.org/trixie/bluez](https://packages.debian.org/trixie/bluez); [archive.raspberrypi.com Packages](https://archive.raspberrypi.com/debian/dists/trixie/main/binary-arm64/Packages.gz) |
| `pipewire` / `libspa-0.2-bluetooth` | 1.4.2-1 | 1.4.2-1+rpt5 | [packages.debian.org/trixie/arm64/libspa-0.2-bluetooth](https://packages.debian.org/trixie/arm64/libspa-0.2-bluetooth); same archive |
| `wireplumber` | 0.5.8-2 | — (Debian's) | [packages.debian.org/trixie/wireplumber](https://packages.debian.org/trixie/wireplumber) |
| `bluez-firmware`, `pi-bluetooth` | — | 1.2-13+rpt3, 0.1.20 | [archive.raspberrypi.com Packages](https://archive.raspberrypi.com/debian/dists/trixie/main/binary-arm64/Packages.gz) |
| `bluez-alsa-utils` (alternative) | 4.3.1-3 | — | [packages.debian.org/trixie/bluez-alsa-utils](https://packages.debian.org/trixie/bluez-alsa-utils) |

Raspberry Pi OS Lite installs `bluez` and `bluez-firmware` by default ([pi-gen `stage2/01-sys-tweaks/00-packages`](https://github.com/RPi-Distro/pi-gen/blob/master/stage2/01-sys-tweaks/00-packages); pi-gen defaults to `RELEASE=trixie`, [build.sh](https://github.com/RPi-Distro/pi-gen/blob/master/build.sh)). Cantina's PipeWire setup needs `libspa-0.2-bluetooth` in addition. **Gap:** Check on the Pi whether it is already pulled in (`dpkg -s libspa-0.2-bluetooth`), and add it to `deploy/rpi/setup.sh` if it is not.

### 2.2 BlueZ + PipeWire/WirePlumber (recommended)

- PipeWire's `bluez5` SPA plugin talks to `bluetoothd` over the system D-Bus. WirePlumber's BlueZ monitor creates device and node objects for connected devices ([WirePlumber Bluetooth config](https://pipewire.pages.freedesktop.org/wireplumber/daemon/configuration/bluetooth.html)).
- `bluez5.roles` includes `a2dp_sink` in the default set `[ a2dp_sink a2dp_source bap_sink bap_source hfp_hf hfp_ag ]` ([same page](https://pipewire.pages.freedesktop.org/wireplumber/daemon/configuration/bluetooth.html); [pipewire-props(7)](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/master/doc/dox/config/pipewire-props.7.md)). The Pi therefore offers itself as an A2DP sink without any extra configuration.
- `bluez5.media-source-role` defaults to `playback`, "playing the incoming stream out to speakers". The other value, `input`, exposes the phone as a capture source ([WirePlumber Bluetooth config](https://pipewire.pages.freedesktop.org/wireplumber/daemon/configuration/bluetooth.html)). With the default, phone audio goes into the same PipeWire graph as the other Sources. This fits Cantina's decision that the PipeWire default sink is the audio bus ([cantina-v1.md](../specs/cantina-v1.md)).
- Recommended Cantina hardening (a WirePlumber fragment next to `50-headless.conf`): limit roles to `[ a2dp_sink ]`. This stops the Pi from offering HFP/HSP headset or A2DP source profiles to phones. `bluez5.roles` is a documented monitor property ([WirePlumber Bluetooth config](https://pipewire.pages.freedesktop.org/wireplumber/daemon/configuration/bluetooth.html)).

### 2.3 Codec support as a sink (decode side), stock trixie

| Codec | PipeWire 1.4.2 decoder | Packaged in Raspberry Pi OS / Debian trixie? | Usable as sink | Source |
|---|---|---|---|---|
| SBC / SBC-XQ | Yes (`a2dp-codec-sbc.c` sets `.decode`) | Yes (`libsbc1`) | **Yes** | [a2dp-codec-sbc.c @1.4.2](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/a2dp-codec-sbc.c); [libspa-0.2-bluetooth deps](https://packages.debian.org/trixie/arm64/libspa-0.2-bluetooth) |
| aptX / aptX-HD | Yes (`aptx_decode`) | Yes (`libfreeaptx0`) | **Yes** (Android senders) | [a2dp-codec-aptx.c @1.4.2](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/a2dp-codec-aptx.c); same deps |
| AAC | Yes, in source (`a2dp-codec-aac.c`) when built with FDK-AAC (or FAAC+FAAD) | **No.** Neither Debian's nor Raspberry Pi's `libspa-0.2-bluetooth` depends on an AAC library. `libfdk-aac2t64` is in Debian **non-free** | **No** | [meson_options.txt](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/master/meson_options.txt) (`bluez5-codec-aac`); [Debian deps](https://packages.debian.org/trixie/arm64/libspa-0.2-bluetooth); [RPi archive deps](https://archive.raspberrypi.com/debian/dists/trixie/main/binary-arm64/Packages.gz); [Debian search: fdk-aac](https://packages.debian.org/search?keywords=fdk-aac&searchon=names&suite=trixie&section=all) |
| LDAC | **No** in 1.4.2 (no `.decode` in `a2dp-codec-ldac.c`). `master` adds an optional `bluez5-codec-ldac-dec` that needs an LDAC decoder library | Only `libldacbt-enc2` / `libldacbt-abr2` (encoder) | **No** | [a2dp-codec-ldac.c @1.4.2](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/a2dp-codec-ldac.c); [meson_options.txt](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/master/meson_options.txt); [spa/plugins/bluez5/meson.build](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/master/spa/plugins/bluez5/meson.build); [Debian search: ldac](https://packages.debian.org/search?keywords=ldac&searchon=names&suite=trixie&section=all) |
| LC3 / Opus (LE Audio, PipeWire-specific) | Libraries are linked (`liblc3-1`, `libopus0`) | Yes | Not relevant to phone A2DP today | [Debian deps](https://packages.debian.org/trixie/arm64/libspa-0.2-bluetooth) |

Practical result: **iPhones will use SBC** (no AAC). Android phones can negotiate aptX/aptX-HD if the phone supports it. Otherwise they also use SBC. Adding AAC would mean rebuilding `pipewire` against non-free `libfdk-aac`. That is not recommended: it adds a custom package to maintain on two architectures.

### 2.4 Alternative: bluez-alsa

`bluez-alsa-utils` 4.3.1 is packaged in Debian trixie ([packages.debian.org](https://packages.debian.org/trixie/bluez-alsa-utils)). The Debian build enables aptX/aptX-HD, LDAC (encoder libraries only), Opus, LC3-SWB and mSBC, and leaves **AAC commented out** (`#	--enable-aac`) ([debian/rules](https://sources.debian.org/src/bluez-alsa/4.3.1-3/debian/rules/); [debian/control](https://sources.debian.org/src/bluez-alsa/4.3.1-3/debian/control/)). It has no codec advantage over PipeWire on trixie. It would also add a second audio path outside the PipeWire graph that Cantina already uses for Handoff and master volume. **Reject for Cantina.**

---

## Part 3: Headless pairing

### 3.1 BlueZ primitives

- **Agent.** A pairing agent registers with `org.bluez.AgentManager1.RegisterAgent(object agent, string capability)`, where `capability` is one of `DisplayOnly`, `DisplayYesNo`, `KeyboardOnly`, `NoInputNoOutput`, `KeyboardDisplay`. It is made the default with `RequestDefaultAgent(object)` ([org.bluez.AgentManager.rst](https://github.com/bluez/bluez/blob/master/doc/org.bluez.AgentManager.rst)).
- The agent implements `org.bluez.Agent1`. `RequestAuthorization(device)` is called "to authorize an incoming pairing attempt which would in other circumstances trigger the just-works model". `AuthorizeService(device, uuid)` is called when `bluetoothd` "needs to authorize a connection/service request". Either can reply `org.bluez.Error.Rejected` ([org.bluez.Agent.rst](https://github.com/bluez/bluez/blob/master/doc/org.bluez.Agent.rst)).
- **Visibility.** `Adapter1.Discoverable` (default false) with `DiscoverableTimeout` (default 180 s; 0 = forever). `Adapter1.Pairable` (default true) "only affects incoming pairing requests", with `PairableTimeout` (default 0 = forever). Docs note these are global settings that "should only be used by the settings application" ([org.bluez.Adapter.rst](https://github.com/bluez/bluez/blob/master/doc/org.bluez.Adapter.rst)). `Adapter1.Alias` is read-write, so Cantina can set the advertised name.
- **Trust.** `Device1.Trusted` (read-write) and `Device1.Blocked` ("any incoming connections from the device will be immediately rejected") ([org.bluez.Device.rst](https://github.com/bluez/bluez/blob/master/doc/org.bluez.Device.rst)). A trusted device can reconnect without the agent's `AuthorizeService` prompt.
- **`/etc/bluetooth/main.conf`.** `Name`, `Class`, `DiscoverableTimeout`, `PairableTimeout`, `AlwaysPairable` ("Always allow pairing even if there are no agent registered", default false), `JustWorksRepairing` (default `never`) and `SecureConnections` (default `on`) are all set here ([src/main.conf](https://github.com/bluez/bluez/blob/master/src/main.conf)).
- **D-Bus permission.** The upstream and Debian 5.82 policy lets *any* user send to `org.bluez` (`<policy context="default"><allow send_destination="org.bluez"/>`). Only root may own the name ([src/bluetooth.conf](https://github.com/bluez/bluez/blob/master/src/bluetooth.conf); [Debian 5.82-1.1 copy](https://sources.debian.org/src/bluez/5.82-1.1/src/bluetooth.conf/)). The unprivileged `cantina` user can therefore register the agent and toggle discoverable without sudo or polkit.

### 3.2 Recommended pairing flow for Cantina

1. At startup, the backend registers an `Agent1` object with capability **`NoInputNoOutput`** and calls `RequestDefaultAgent`. The Pi has no screen, so pairing uses "just works".
2. The Pi is **not discoverable by default**. The Web UI (PIN-protected Settings, [web-settings.md](../specs/web-settings.md)) has a "Pair new phone" button. It sets `Discoverable = true` with a **short `DiscoverableTimeout`** (for example 120 s) and arms the agent to accept *one* pairing in that window.
3. In `RequestAuthorization`, accept only while the pairing window is open. After a successful pair, set `Device1.Trusted = true`. Reject everything outside the window. In `AuthorizeService`, accept A2DP / AVRCP for trusted devices only.
4. Settings lists paired devices and offers "Forget" (`Adapter1.RemoveDevice`) and "Block" (`Device1.Blocked`).

**Security considerations:**
- Just Works (`NoInputNoOutput`) gives **no MITM protection**. Anyone in radio range during an open pairing window can pair. Keep the window short, opened only by a logged-in Settings user, and closed after the first success.
- Leaving `Discoverable` on with timeout 0, or `AlwaysPairable = true`, makes the Pi an open speaker for anyone nearby. Do not use either.
- Keep `SecureConnections = on` (the default) and `JustWorksRepairing = never` (the default), so that a stranger cannot silently re-pair as a known device ([src/main.conf](https://github.com/bluez/bluez/blob/master/src/main.conf)).
- Restricting `bluez5.roles` to `a2dp_sink` (Part 2.2) avoids exposing headset profiles (HFP/HSP, which carry a microphone path).
- **AI Act / GDPR:** not relevant. Paired-device MAC addresses and phone names are personal data of household members, so store them only in BlueZ's own state (`/var/lib/bluetooth`) and do not log them more than needed.

---

## Part 4: Integration with Cantina

### 4.1 Bus and objects

All Bluetooth objects live on the **system** bus under service `org.bluez`, unlike Cantina's session-bus AirPlay adapter ([rpi-install-base.md](../rpi-install-base.md) §2). The backend needs a `zbus::Connection::system()` alongside the session connection.

| What | Interface / member | Path | Source |
|---|---|---|---|
| Device appears / disappears | `org.freedesktop.DBus.ObjectManager` `InterfacesAdded` / `InterfacesRemoved` on `/` | — | (standard D-Bus; BlueZ policy allows `ObjectManager`, [bluetooth.conf](https://github.com/bluez/bluez/blob/master/src/bluetooth.conf)) |
| Connected phone | `org.bluez.Device1.Connected` (bool, `PropertiesChanged`), `Disconnect()` | `/org/bluez/hci0/dev_XX_XX…` | [org.bluez.Device.rst](https://github.com/bluez/bluez/blob/master/doc/org.bluez.Device.rst) |
| **Audio actually streaming** | `org.bluez.MediaTransport1.State`: `idle` ("not streaming"), `pending` ("streaming but not acquired"), `active` ("streaming and acquired"); also `Codec`, `Device`, `Volume` | `…/dev_XX/fdN` | [org.bluez.MediaTransport.rst](https://github.com/bluez/bluez/blob/master/doc/org.bluez.MediaTransport.rst) |
| Metadata and transport (AVRCP controller role) | `org.bluez.MediaPlayer1`: `Play()`, `Pause()`, `Stop()`, `Next()`, `Previous()`; properties `Status` (`playing`/`stopped`/`paused`/`forward-seek`/`reverse-seek`/`error`), `Position` (ms), `Track` dict (`Title`, `Artist`, `Album`, `Genre`, `TrackNumber`, `NumberOfTracks`, `Duration` ms, experimental `ImgHandle`), `Name` | `…/dev_XX/playerN` | [org.bluez.MediaPlayer.rst](https://github.com/bluez/bluez/blob/master/doc/org.bluez.MediaPlayer.rst) |

Mapping onto Cantina's domain ([GLOSSARY.md](../../GLOSSARY.md), `SourceId` in `backend/src/model.rs`):
- New `SourceId::Bluetooth`. A wire-type change, so regenerate `openapi.json` and `api.generated.ts` per [AGENTS.md](../../AGENTS.md).
- **Availability** = adapter `Powered`. **Playing** = any `MediaTransport1.State == "active"`. Transport state is better than `MediaPlayer1.Status`, because some phones do not send AVRCP status but audio flowing is unambiguous.
- **Track** comes from `MediaPlayer1.Track`. **Artwork:** the `Track` dict only offers `ImgHandle`, "valid only during the lifetime of an OBEX BIP connection" (experimental). Treat Bluetooth as **no artwork** in v1. **Gap:** AVRCP cover art over OBEX BIP needs `obexd` and was not evaluated.
- **Handoff:**
  - *Bluetooth starts while another Source plays:* the transport goes `active`. The coordinator promotes Bluetooth and pauses or drops the others as today.
  - *Another Source starts while Bluetooth plays:* call `MediaPlayer1.Pause()` (sends AVRCP pause to the phone). If the phone ignores it (as some AirPlay senders do, see [cantina-v1.md](../specs/cantina-v1.md) risks), fall back to `Device1.Disconnect()`. That is the Bluetooth equivalent of shairport-sync's `DropSession()`.

**Shortcut option:** BlueZ ships `mpris-proxy`, which bridges `org.bluez.MediaPlayer1` to standard **MPRIS** (`org.mpris.MediaPlayer2.Player`, `PlaybackStatus`, `Metadata` with `xesam:title`…) on the **session** bus ([tools/mpris-proxy.c](https://github.com/bluez/bluez/blob/master/tools/mpris-proxy.c)). Debian installs it as a systemd *user* unit, `/usr/lib/systemd/user/mpris-proxy.service` ([Debian bluez filelist](https://packages.debian.org/trixie/arm64/bluez/filelist)), with `ConditionUser=!@system` ([mpris-proxy.service.in](https://github.com/bluez/bluez/blob/master/tools/mpris-proxy.service.in); [Debian patch](https://sources.debian.org/src/bluez/5.82-1.1/debian/patches/Do-not-start-mpris-proxy-for-system-users.patch/)). UID 1000 `cantina` is not a system user, so it will likely start in the lingering session. This could let Cantina reuse MPRIS-reading code. It still needs `MediaTransport1.State` from the system bus for "is audio flowing" and `Device1.Disconnect()` for a hard drop, so **talking to `org.bluez` directly is simpler**. Consider disabling `mpris-proxy` for the `cantina` user to avoid a duplicate MPRIS player on the session bus. **Gap:** confirm on hardware whether it is enabled for `cantina`.

### 4.2 Volume

- `MediaTransport1.Volume` is 0–127 for A2DP and is writeable "only when the transport was acquired by the sender" ([org.bluez.MediaTransport.rst](https://github.com/bluez/bluez/blob/master/doc/org.bluez.MediaTransport.rst)). In the Pi-as-sink case, PipeWire maps it onto the Bluetooth node's volume.
- PipeWire `bluez5.hw-volume` defaults to `[ hfp_ag hsp_ag a2dp_source ]` ([pipewire-props(7)](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/master/doc/dox/config/pipewire-props.7.md); [WirePlumber Bluetooth config](https://pipewire.pages.freedesktop.org/wireplumber/daemon/configuration/bluetooth.html)). **Inference (verify on HW):** these names describe the *remote* device's role (phone = AG / A2DP source). If so, AVRCP absolute volume is on by default when a phone streams to the Pi, and the phone's volume buttons move the Bluetooth stream node's volume.
- **Conflict with Cantina's volume model:** Cantina makes the PipeWire default sink the single master volume, and it disables per-receiver volume (shairport-sync `ignore_volume_control`, go-librespot `external_volume`) to avoid double attenuation ([cantina-v1.md](../specs/cantina-v1.md); [rust-sveltekit3-stack-2026.md](rust-sveltekit3-stack-2026.md) Part 3). Two options:
  1. **Consistent with other Sources (recommended for v1):** drop `a2dp_source` from `bluez5.hw-volume` so the stream node stays at 100 %. Master volume stays in Cantina. The phone then attenuates in software, so tell users to set phone volume to max.
  2. **Phone buttons control the Pi:** keep hw-volume, subscribe to `MediaTransport1.Volume` changes, and mirror them into `wpctl set-volume @DEFAULT_AUDIO_SINK@`, writing back on UI changes. Nicer UX but introduces two-way sync. Defer.

### 4.3 Rust crates

| Crate | Version | Notes for Cantina | Source |
|---|---|---|---|
| `zbus` | 6.6.0 (already in `backend/Cargo.toml` with `["proxy", "tokio"]`) | Pure Rust, no `libdbus`, so it keeps the `cargo-zigbuild` zero-C-deps cross-compile ([rust-sveltekit3-stack-2026.md](rust-sveltekit3-stack-2026.md) §2.2, §2.4). Write `#[proxy]` traits for `Adapter1`, `Device1`, `MediaTransport1`, `MediaPlayer1`, `AgentManager1`. **Serving the `Agent1` object requires the `service` feature**, which is currently not enabled. | [docs.rs/zbus](https://docs.rs/zbus), [crates.io/crates/zbus](https://crates.io/crates/zbus) |
| `bluer` | 0.17.4 (official BlueZ Rust bindings, repo `bluez/bluer`) | Higher-level API including agents. It depends on the `dbus` / `dbus-tokio` / `dbus-crossroads` crates, which link the C `libdbus`. That would add a target sysroot (or vendored libdbus) to the macOS → armv7/aarch64 cross-build. **Not recommended** given the existing zbus choice. | [crates.io/crates/bluer](https://crates.io/crates/bluer), [github.com/bluez/bluer](https://github.com/bluez/bluer), [docs.rs/bluer](https://docs.rs/bluer) |

Like zbus today, gate the Bluetooth adapter under `cfg(target_os = "linux")`. macOS mock mode should simulate a Bluetooth Source like the other three.

---

## Part 5: Resource cost and headless gotchas

### 5.1 RAM (1 GB budget)

- New resident processes: `bluetoothd` (already installed and normally running on Raspberry Pi OS Lite, since `bluez` is in the default image; [pi-gen](https://github.com/RPi-Distro/pi-gen/blob/master/stage2/01-sys-tweaks/00-packages)) plus the in-process `libspa-0.2-bluetooth` plugin inside the existing `pipewire` process. No new daemon is needed besides `bluetoothd`, and SBC/aptX decoding runs inside PipeWire.
- **Gap:** No primary source gives RSS figures. Expect `bluetoothd` in the low tens of MB at most. This is an estimate, not a measurement. Measure on the Pi 3B with `ps -o rss,cmd -C bluetoothd,pipewire` idle and while streaming, and add a row to [rpi-install-base.md](../rpi-install-base.md) §4. Against the documented ~185–270 MB steady state, this should fit comfortably.
- CPU: SBC decoding is light. **Gap:** measure aptX-HD decoding on the Pi 3B, though aptX-HD is optional.

### 5.2 PipeWire user session vs system service

- WirePlumber's BlueZ monitor is integrated with logind. It creates Bluetooth audio devices only for the user on the **active** logind session. A lingering user with no login session is never "active", so by default **Bluetooth audio would silently not appear** for `cantina`. WirePlumber documents the fix for "a dedicated user that is always allowed to use the Bluetooth audio devices … for a (possibly headless) music player daemon": set `monitor.bluez.seat-monitoring = disabled` ([WirePlumber Bluetooth config](https://pipewire.pages.freedesktop.org/wireplumber/daemon/configuration/bluetooth.html)). The upstream `mixin.systemwide-session` profile sets the same thing, plus `support.logind = disabled` ([wireplumber.conf](https://gitlab.freedesktop.org/pipewire/wireplumber/-/blob/master/src/config/wireplumber.conf)).
- **Cantina already ships this override** in `~/.config/wireplumber/wireplumber.conf.d/50-headless.conf` ([template](../../deploy/rpi/templates/wireplumber-50-headless.conf)). No change is needed here.
- `bluetoothd` stays a **system** service (root, owns `org.bluez` per [bluetooth.conf](https://github.com/bluez/bluez/blob/master/src/bluetooth.conf)). That matches the topology rule of "minimal system services, audio under `cantina`". PipeWire in the user session reaches it over the system bus, and the D-Bus policy allows that.
- Only one PipeWire instance should claim BlueZ media endpoints. With no desktop or greeter on Lite, `cantina`'s instance is the only one. Do not run a second PipeWire as another user.

---

## Part 6: Recommendation

**Feasible: yes, with low effort on the OS side and moderate effort in the backend.**

- **Recommended hardware:** **Pi 4B** (or Pi 5 / 3B+) with Wi-Fi on **5 GHz** or Ethernet. A **Pi 3B** works but uses one 2.4 GHz radio for both Wi-Fi and Bluetooth, so it is the coexistence worst case; prefer Ethernet there. A **Pi 2B** needs a USB dongle (untested chipset risk). Zero W / Zero 2 W have 512 MB RAM and 2.4 GHz-only Wi-Fi, so they are outside Cantina's 1 GB target.
- **OS changes:** remove `dtoverlay=disable-bt` from the install doc for Bluetooth builds. Make sure `libspa-0.2-bluetooth` is installed. Add a WirePlumber fragment limiting `bluez5.roles` to `[ a2dp_sink ]` (and, for option 1 in §4.2, `bluez5.hw-volume` without `a2dp_source`). Set `Name`/`Alias` from `settings.env` like the other receiver names. Keep BlueZ defaults for `SecureConnections` and `JustWorksRepairing`.
- **Backend:** new `SourceId::Bluetooth` adapter on the system bus via zbus (`proxy` + `service`), a `NoInputNoOutput` agent with a time-boxed, Settings-initiated pairing window, transport-state-driven Handoff, and AVRCP pause with `Disconnect()` fallback.

**Known risks:**
1. **Codec quality:** SBC only for iPhones (no AAC on stock trixie); no LDAC decode. Audibly fine for most listeners, but not "hi-fi".
2. **2.4 GHz coexistence on the Pi 3B / Zero:** unquantified. Test before committing to the 3B as a Bluetooth target.
3. **AVRCP behaviour varies by phone:** pause may be ignored, metadata may be missing, and there is no artwork in v1.
4. **Volume model:** AVRCP absolute volume conflicts with Cantina's single-master-volume rule unless disabled or mirrored (§4.2). The exact `hw-volume` role semantics are inferred and need a hardware check.
5. **Pairing security:** Just Works pairing has no MITM protection. The mitigation is a short, authenticated pairing window.
6. **Docs version skew:** BlueZ / WirePlumber / PipeWire docs were read from `master`. Trixie ships BlueZ 5.82, PipeWire 1.4.2 and WirePlumber 0.5.8. The D-Bus APIs used here (`MediaPlayer1`, `MediaTransport1`, `Agent1`, `Adapter1`) are long-standing, and codec findings were checked against the 1.4.2 tag. Re-check property names against the installed versions with `busctl introspect org.bluez <path>` on the Pi.
