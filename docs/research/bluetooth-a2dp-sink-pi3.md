# Research: Bluetooth A2DP sink on the live Pi 3B (`cantina-pi3.local`)

Date: 2026-12-09
Scope: the facts needed to design a Bluetooth Source (a phone streams A2DP audio to the Pi) for **this** board. General background, other Pi models and alternative stacks are covered in `git show 6018dc7:docs/research/bluetooth-a2dp-sink-rpi-2026.md` (branch `feat/airplay-volume-sync`). This file re-checks the claims that matter here against the installed versions.
Method: read-only SSH to `cantina@cantina-pi3.local`, plus primary sources pinned to the installed versions: BlueZ **5.82** tag, PipeWire **1.4.2** tag, WirePlumber **0.5.8** (the Pi's own `/usr/share/wireplumber` files), and Debian/Raspberry Pi package metadata. Nothing on the Pi was changed.
Markers: **Observed** = command output from the Pi. **Inference** = reasoning, not verified. **Gap** = no primary source found, or the question needs hardware testing.

---

## TL;DR: blockers and key facts

1. **Blocker: the controller is rfkill soft-blocked.** `hci0` has `soft=1`, BlueZ reports `PowerState: off-blocked` and `Powered: no`. systemd-rfkill persisted the block in `/var/lib/systemd/rfkill/platform-soc-amba-3f201000.serial:bluetooth` (= `1`, written Dec 5 06:14, the first-boot day). Setting `Adapter1.Powered = true` while blocked fails with `org.bluez.Error.Blocked`; BlueZ 5.82 does not unblock rfkill itself. `/dev/rfkill` is `crw-rw-r-- root root`, so user `cantina` cannot unblock it either. A one-time root `rfkill unblock bluetooth` in `setup.sh` is required. systemd-rfkill then persists the new state. *What set the block is unknown* (only the current boot's journal exists).
2. **Blocker: `libspa-0.2-bluetooth` is not installed.** `dpkg` reports `not-installed`, `/usr/lib/aarch64-linux-gnu/spa-0.2/bluez5/` does not exist, and `wpctl status` shows no Bluetooth device. The candidate is `1.4.2-1+rpt5` from archive.raspberrypi.com. Without it, WirePlumber's `monitors/bluez.lua` has no `api.bluez5.enum.dbus` factory.
3. **Already correct:** `bluez 5.82-1.1+rpt2` runs as a system service. The BCM43430A1 firmware patch loads (`BCM43438A1 37.4MHz Raspberry Pi 3-0141`). No `disable-bt` or `miniuart-bt` overlay is set. Cantina's WirePlumber override `monitor.bluez.seat-monitoring = disabled` is installed, and it is exactly what a lingering headless user needs.
4. **Radio situation is the worst case:** the controller is Bluetooth **4.1** (HCI version 7), Wi-Fi is **2.4 GHz only** and currently on **channel 13 (2472 MHz)**, and **Ethernet has no carrier**. A2DP and all network traffic will share one 2.4 GHz combo radio. Firmware coexistence is enabled (`btc_mode=1`), but no primary source quantifies its effect on audio. This must be measured.
5. **Codecs as sink on this build:** **SBC (and SBC-XQ), aptX and aptX-HD only.** No AAC (no AAC codec plugin is packaged). No LDAC decode in 1.4.2. iPhones will use SBC.
6. **D-Bus permissions are sufficient.** The installed policy lets any user send to `org.bluez`, and lets root (bluetoothd) call `org.bluez.Agent1` on clients. `cantina` is not in group `bluetooth`, and does not need to be. The backend needs zbus's `service` feature to serve `Agent1`; today it enables only `proxy` and `tokio`.
7. **Volume:** with PipeWire's defaults, the phone's AVRCP absolute volume drives the Bluetooth stream node's volume (hardware volume is on for this direction; confirmed in the 1.4.2 source). That stacks on top of Cantina's master volume unless the design chooses otherwise (§5.3).
8. **Artwork:** AVRCP cover art needs `bluetoothd` running with experimental features plus `obexd`. Neither is the case (no `-E`, `Experimental` unset, `bluez-obexd` not installed). Treat Bluetooth as having no artwork.
9. **Surprise: `mpris-proxy` is already running** as a `cantina` user service. It has registered shairport-sync's MPRIS player with BlueZ (`Player registered: sender=:1.14`). That has side effects once Bluetooth is powered (§5.5).

---

## 1. Pi state

### Observed on cantina-pi3

```text
$ tr -d '\0' </proc/device-tree/model; uname -r
Raspberry Pi 3 Model B Rev 1.2
6.18.65+rpt-rpi-v8            # Debian 13 (trixie), aarch64

$ dpkg-query -W bluez bluez-firmware libspa-0.2-bluetooth pipewire wireplumber
bluez 5.82-1.1+rpt2            install ok installed
bluez-firmware 1.2-13+rpt3     install ok installed
libspa-0.2-bluetooth           not-installed
pipewire 1.4.2-1+rpt5          install ok installed
wireplumber 0.5.8-2            install ok installed
(pi-bluetooth: not installed; hciuart.service: not found)

$ cat /sys/class/bluetooth/hci0/device/uevent
DRIVER=hci_uart_bcm
OF_FULLNAME=/soc/serial@7e201000/bluetooth
OF_COMPATIBLE_0=brcm,bcm43438-bt

$ sudo -n dmesg | grep -i bluetooth   (trimmed)
Bluetooth: hci0: BCM43430A1 'brcm/BCM43430A1.raspberrypi,3-model-b.hcd' Patch
Bluetooth: hci0: BCM43438A1 37.4MHz Raspberry Pi 3-0141
Bluetooth: hci0: BCM43430A1 (001.002.009) build 0508
Bluetooth: MGMT ver 1.23

$ sudo -n btmgmt --index 0 info
hci0: addr B8:27:EB:12:C8:8E version 7 manufacturer 15 class 0x000000
  supported settings: powered connectable fast-connectable discoverable bondable link-security ssp br/edr le advertising secure-conn ...
  current settings: ssp br/edr le secure-conn          # note: no "powered"

$ hciconfig -a   (trimmed)
hci0: Type: Primary  Bus: UART  BD Address: B8:27:EB:12:C8:8E  DOWN
  Features: 0xbf 0xfe 0xcf 0xfe 0xdb 0xff 0x7b 0x87

$ for d in /sys/class/rfkill/rfkill*; do ...; done
rfkill0 name=hci0 type=bluetooth soft=1 hard=0
rfkill1 name=phy0 type=wlan      soft=0 hard=0
$ cat /var/lib/systemd/rfkill/platform-soc-amba-3f201000.serial:bluetooth   # mtime Dec 5 06:14
1
$ ls -la /dev/rfkill
crw-rw-r-- 1 root root 10, 242 ... /dev/rfkill

$ bluetoothctl show   (trimmed)
Controller B8:27:EB:12:C8:8E (public)
  Manufacturer: 0x000f (15)  Version: 0x07 (7)
  Alias: cantina-pi3  Class: 0x00000000
  Powered: no  PowerState: off-blocked
  Discoverable: no  DiscoverableTimeout: 0x000000b4 (180)  Pairable: no
  Roles: central, peripheral

$ journalctl -b -u bluetooth   (trimmed)
bluetoothd[530]: Bluetooth daemon 5.82
bluetoothd[530]: Bluetooth management interface 1.23 initialized
bluetoothd[530]: Failed to set mode: Failed (0x03)
bluetoothd[530]: Player registered: sender=:1.14 path=/_1_17      # :1.14 = /usr/bin/mpris-proxy, UID 1000

$ cat /proc/530/cmdline     ->  /usr/libexec/bluetooth/bluetoothd      (no -E / --experimental)
$ grep -v '^\s*#' /etc/bluetooth/main.conf | grep -v '^$'
[General] [BR] [LE] [GATT] [CSIS] [AVDTP] [AVRCP] [Policy] [AdvMon]     # every key commented out

$ grep -v '^#' /boot/firmware/config.txt   (trimmed)
dtparam=audio=on ... arm_64bit=1 ... [all] enable_uart=1  gpu_mem=16      # no disable-bt / miniuart-bt
$ cat /boot/firmware/cmdline.txt -> console=serial0,115200 console=tty1 ... cfg80211.ieee80211_regdom=FI

$ ip -br link; cat /sys/class/net/eth0/carrier
eth0  DOWN  <NO-CARRIER,...>      0
wlan0 UP    192.168.10.199/24
$ nmcli -f IN-USE,SSID,CHAN,FREQ,RATE,SIGNAL dev wifi list --rescan no
*  <ssid>  13  2472 MHz  130 Mbit/s  66
$ cat /etc/NetworkManager/conf.d/wifi-powersave-off.conf -> wifi.powersave = 2
```

### Interpretation (with sources)

- **Controller:** onboard Broadcom/Cypress BCM43438 (`brcm,bcm43438-bt`), attached by the kernel `hci_uart_bcm` serdev driver on PL011 `serial@7e201000`. No `hciattach`/`pi-bluetooth` userspace is involved on this kernel. Manufacturer 15 is Broadcom. HCI/LMP version 7 is Core Spec **4.1**, matching Raspberry Pi's spec for the 3B: "Bluetooth 4.1 and Bluetooth Low Energy (BLE)" ([sbc-models.adoc, Raspberry Pi 3 Model B](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/sbcs/sbc-models.adoc)). Note: Infineon's current CYW43438 datasheet advertises Bluetooth 5.1 ([CYW43438 datasheet](https://www.infineon.com/dgdl/Infineon-YW43438_Single-Chip_IEEE_802_11_b_g_n_MAC_Baseband_Radio_with_Integrated_Bluetooth_5-DataSheet-v16_00-EN.pdf?fileId=8ac78c8c882315570188262f3ff11a8a)). The firmware patch shipped for the Pi 3B reports 4.1, and that is what matters.
- **UART layout:** `enable_uart=1` with `console=serial0` puts the console on the mini-UART, while Bluetooth keeps the PL011. This is the standard layout and does not conflict. `miniuart-bt` would move Bluetooth to the mini-UART, and the overlay README warns that it "uses a lower baudrate, and should only be used with low-bandwidth peripherals" ([overlays README](https://github.com/raspberrypi/firmware/blob/master/boot/overlays/README)). **Do not use it for A2DP.** `disable-bt` "Disable[s] onboard Bluetooth" (same README). It is absent here, but [docs/raspberry-pi.md](../raspberry-pi.md) Stage 1 still suggests it as optional, so that line must change for Bluetooth builds.
- **rfkill:** BlueZ 5.82 marks the adapter `OFF_BLOCKED` at creation when `rfkill_get_blocked()` is true. When a mode change fails with `MGMT_STATUS_RFKILLED`, it returns `org.bluez.Error.Blocked` and does not unblock ([src/adapter.c @5.82](https://github.com/bluez/bluez/blob/5.82/src/adapter.c), `btd_adapter_new`, `property_set_mode_complete`). systemd-rfkill restores the saved per-device state at boot (observed in the journal). **Gap:** the `Failed (0x03)` at startup is the generic MGMT "Failed" status, not `RFKILLED` (0x12). Its exact cause is not established; likely AutoEnable trying to power a blocked controller. Re-check after unblocking.
- **`main.conf` effective values** are the compiled defaults, because every key is commented out ([src/main.conf @5.82](https://github.com/bluez/bluez/blob/5.82/src/main.conf); [src/main.c @5.82](https://github.com/bluez/bluez/blob/5.82/src/main.c) `init_defaults`):

  | Key | Effective value | Note |
  |---|---|---|
  | `Name` | hostname (`cantina-pi3`), via the hostname plugin; the compiled fallback is "BlueZ 5.82" | `Adapter1.Alias` is writable at runtime |
  | `Class` | `0x000000` (`btd_opts.class = 0x000000`) | Only major/minor bits are used. Service-class bits come from registered profiles. **Inference:** set `Class = 0x000414` (Audio/Video : Loudspeaker) so phones show a speaker icon. This is cosmetic and unverified |
  | `DiscoverableTimeout` | 180 s (`DEFAULT_DISCOVERABLE_TIMEOUT`). The sample comment line reads `0`, but it is commented out | Observed `0xb4` = 180 |
  | `PairableTimeout` | 0 (no timer) | |
  | `AlwaysPairable` | false ("Always allow pairing even if there are no agent registered") | Keep false. Pairing needs a registered agent |
  | `JustWorksRepairing` | `never` | Keep. Prevents silent re-pair as a known device |
  | `SecureConnections` | `on` | Keep |
  | `Experimental` | false | Hides experimental D-Bus properties (cover art, §5.4) |
  | `AutoEnable` | true ("enable all controllers when they are found") | Powers hci0 automatically once rfkill is cleared |
  | `ReconnectAttempts` | 7 | Applies to link loss |

- **Wi-Fi band:** the Pi 3B is "single-band (2.4 GHz) 802.11b/g/n Wi-Fi" ([sbc-models.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/sbcs/sbc-models.adoc)). It is observed on channel 13, at the top of the 2.4 GHz band. Ethernet is not connected.

---

## 2. What PipeWire/WirePlumber needs for an A2DP sink

### 2.1 Package

`libspa-0.2-bluetooth` is the only missing piece of the audio stack.

```text
$ apt-cache policy libspa-0.2-bluetooth
  Installed: (none)   Candidate: 1.4.2-1+rpt5 (archive.raspberrypi.com trixie/main)   also 1.4.2-1 (deb.debian.org)
$ apt-cache show libspa-0.2-bluetooth | grep Depends    (1.4.2-1+rpt5)
Depends: libspa-0.2-modules (= 1.4.2-1+rpt5), libbluetooth3, libc6, libdbus-1-3, libfreeaptx0, libglib2.0-0t64,
         liblc3-1, libldacbt-abr2, libldacbt-enc2, libopus0, libsbc1, libusb-1.0-0
$ ls /usr/lib/aarch64-linux-gnu/spa-0.2/
aec alsa audioconvert audiomixer audiotestsrc avb control filter-graph libspa.so support test v4l2 videoconvert videotestsrc   # no bluez5/
```

- Debian's file list for the same version contains `spa-0.2/bluez5/libspa-bluez5.so` and codec plugins `aptx`, `faststream`, `g722`, `lc3`, `ldac`, `opus-g`, `opus` and `sbc`. **There is no AAC plugin** ([packages.debian.org filelist](https://packages.debian.org/trixie/arm64/libspa-0.2-bluetooth/filelist)). The RPi `+rpt5` dependency list is identical to Debian's, with no AAC library. **Gap:** the `+rpt5` file list was not read directly. Confirm with `dpkg -L` after install.
- WirePlumber loads `bluez5/libspa-bluez5` through `api.bluez5.* = bluez5/libspa-bluez5` (Pi `/usr/share/wireplumber/wireplumber.conf` line 12). `wpctl status` currently lists only the ALSA "Built-in Audio" device and sink.
- **Gap:** WirePlumber's journal shows no Bluetooth error at the default log level, so the missing plugin fails silently.

### 2.2 WirePlumber 0.5.8 configuration relevant to a headless lingering user

**Seat monitoring.** The BlueZ monitor "only [creates] device and node objects for Bluetooth audio devices if the user is currently on the 'active' logind session". To support "a dedicated user that is always allowed to use the Bluetooth audio devices … for example for a (possibly headless) music player daemon", set the `monitor.bluez.seat-monitoring` feature to `disabled` ([WirePlumber 0.5.8 docs, bluetooth.rst](https://gitlab.freedesktop.org/pipewire/wireplumber/-/blob/0.5.8/docs/rst/daemon/configuration/bluetooth.rst)). In the installed script, `config.seat_monitoring = Core.test_feature("monitor.bluez.seat-monitoring")`. When it is false, the script calls `monitor = createMonitor()` unconditionally instead of waiting for the logind `active` state (Pi `/usr/share/wireplumber/scripts/monitors/bluez.lua` lines 16, 543–564).

Observed on the Pi:

```text
$ cat ~/.config/wireplumber/wireplumber.conf.d/50-headless.conf
wireplumber.profiles = { main = { monitor.bluez.seat-monitoring = disabled } }
$ loginctl show-user cantina -p Linger -p State   ->  State=active  Linger=yes
$ loginctl list-sessions  ->  session 1 class=manager (user@1000), plus transient SSH sessions; no seat
```

This override is already in the repo ([deploy/rpi/templates/wireplumber-50-headless.conf](../../deploy/rpi/templates/wireplumber-50-headless.conf), installed by `deploy/rpi/setup.sh`, documented in [docs/raspberry-pi.md](../raspberry-pi.md) Stage 2). **It is sufficient for seat handling; no change is needed.** The `main` profile already requires `hardware.bluetooth`, which wants `monitor.bluez` (Pi `wireplumber.conf` lines 67–78, 685–688), so the monitor is in the default profile.

**Monitor and device properties** (`monitor.bluez.properties` in a WirePlumber fragment). The Pi's `wireplumber.conf` sets none, so the plugin defaults apply ([pipewire-props.7.md @1.4.2](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/doc/dox/config/pipewire-props.7.md)):

| Property | Default (1.4.2) | Relevance |
|---|---|---|
| `bluez5.roles` | `[ a2dp_sink a2dp_source bap_sink bap_source bap_bcast_sink bap_bcast_source hfp_hf hfp_ag ]` | `a2dp_sink` is on by default. **Recommended:** restrict to `[ a2dp_sink ]` so the Pi does not offer HFP (microphone path), A2DP source or LE Audio |
| `bluez5.codecs` | all | Optional. The effective set is limited by what can decode (§2.3) |
| `bluez5.enable-hw-volume` | boolean that "override[s] device quirk list and enable[s] hardware volume" | Only overrides quirks. The per-device list below is the main switch |
| `bluez5.hw-volume` (device prop) | doc: `[ hfp_ag hsp_ag a2dp_source ]` | See §5.3. `a2dp_source` names the **remote** role, so this covers phone → Pi |
| `bluez5.auto-connect` (device prop) | "Disabled by default if the property is not specified" | Affects PipeWire *initiating* connections. Phones connect to the sink themselves, so it is not needed |
| `bluez5.media-source-role` (node prop) | `playback` = "playing stream to speakers"; `input` = "appear as source node" | Keep `playback`. The phone stream then links to the default sink, which is Cantina's Output |
| `bluez5.dummy-avrcp-player` | false | Leave false. `mpris-proxy` already registers a player (§5.5) |

**Remote-role naming, confirmed in source.** In PipeWire 1.4.2, a transport on the local `A2DP_SINK_ENDPOINT` gets profile `SPA_BT_PROFILE_A2DP_SOURCE`, which is the remote's role (`media_endpoint_to_profile`). Hardware volume is enabled when `device->hw_volume_profiles & transport->profile` (`spa_bt_transport_volume_enabled`). The compiled default `DEFAULT_HW_VOLUME_PROFILES` includes `A2DP_SOURCE | A2DP_SINK`. Source: [spa/plugins/bluez5/bluez5-dbus.c @1.4.2](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/bluez5-dbus.c). **So yes: by default, a phone streaming to the Pi uses AVRCP absolute volume (hardware volume), unless the quirk database disables it for that device.**

### 2.3 Codecs available as sink on this build

A codec is offered on a sink endpoint only if it implements `decode` (`codec_has_direction(..., SPA_BT_MEDIA_SINK)` returns `codec->decode`; [bluez5-dbus.c @1.4.2](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/bluez5-dbus.c)).

| Codec | Decoder in 1.4.2 | Packaged | Sink on cantina-pi3 |
|---|---|---|---|
| SBC / SBC-XQ | yes ([a2dp-codec-sbc.c](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/a2dp-codec-sbc.c) `.decode`) | `libspa-codec-bluez5-sbc.so` | **Yes** |
| aptX / aptX-HD | yes ([a2dp-codec-aptx.c](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/a2dp-codec-aptx.c)) | `…-aptx.so` + `libfreeaptx0` | **Yes** (Android senders that support it) |
| AAC | yes in source ([a2dp-codec-aac.c](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/a2dp-codec-aac.c)), built only `if fdk_aac_dep.found()` ([meson.build](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/meson.build)) | **no AAC plugin in package** | **No** |
| LDAC | **no** `.decode` in [a2dp-codec-ldac.c @1.4.2](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/a2dp-codec-ldac.c) | encoder libs only | **No** |

Result: **iPhones use SBC. Android uses aptX(-HD) or SBC.** **Gap:** the CPU cost of aptX-HD decoding on the Cortex-A53 has not been measured.

---

## 3. D-Bus permissions for user `cantina`

### Observed on cantina-pi3

```text
$ id cantina
uid=1000(cantina) gid=1000(cantina) groups=...,27(sudo),29(audio),...,102(netdev),...   # NOT in bluetooth(103)
$ getent group bluetooth   ->  bluetooth:x:103:          (no members)
$ cat /usr/share/dbus-1/system.d/bluetooth.conf   (trimmed)
<policy user="root">
  <allow own="org.bluez"/> <allow send_destination="org.bluez"/>
  <allow send_interface="org.bluez.Agent1"/> <allow send_interface="org.bluez.MediaEndpoint1"/>
  <allow send_interface="org.bluez.MediaPlayer1"/> <allow send_interface="org.bluez.Profile1"/> ...
  <allow send_interface="org.freedesktop.DBus.ObjectManager"/> <allow send_interface="org.freedesktop.DBus.Properties"/>
  <allow send_interface="org.mpris.MediaPlayer2.Player"/>
</policy>
<policy context="default"> <allow send_destination="org.bluez"/> </policy>
$ ls /etc/dbus-1/system.d/  ->  shairport-sync-dbus.conf  shairport-sync-mpris.conf      # no local bluez override
$ sudo -n true  ->  succeeds (cantina has passwordless sudo)
```

This matches upstream ([src/bluetooth.conf @5.82](https://github.com/bluez/bluez/blob/5.82/src/bluetooth.conf)).

- **Calling BlueZ** (properties, `RegisterAgent`, `Device1.Disconnect`, `MediaPlayer1.Pause`, `MediaTransport1.Volume`): allowed for any user by `context="default" send_destination="org.bluez"`. The `bluetooth` group is not referenced by this policy, so membership is not needed. BlueZ 5.82 has no polkit checks on these calls. **Inference:** this is from the absence of polkit code paths in the files read. Confirm with the verification plan, §6 step 4.
- **BlueZ calling Cantina's agent:** bluetoothd runs as root, and the root policy allows `send_interface="org.bluez.Agent1"`. bluetoothd can therefore call `Release`, `RequestAuthorization` and `AuthorizeService` on an object exported by `cantina`'s system-bus connection.
- **What the backend must implement or call** (BlueZ 5.82 docs: [Adapter](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.Adapter.rst), [Agent](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.Agent.rst), [MediaTransport](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.MediaTransport.rst), [MediaPlayer](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.MediaPlayer.rst)):
  - `org.bluez.AgentManager1.RegisterAgent(path, "NoInputNoOutput")` + `RequestDefaultAgent(path)` on `/org/bluez`. Observed: `AgentManager1` is present on `/org/bluez`.
  - **Serve** `org.bluez.Agent1` → needs zbus feature `service` ([backend/Cargo.toml](../../backend/Cargo.toml) has `features = ["proxy", "tokio"]`).
  - `Adapter1` on `/org/bluez/hci0`. Observed as writable: `Powered`, `Discoverable`, `DiscoverableTimeout`, `Pairable`, `PairableTimeout`, `Connectable`, `Alias`; method `RemoveDevice`. `Class` is read-only, so set it in `main.conf`.
  - `Device1.Trusted` (rw), `Device1.Blocked`, `Device1.Disconnect()`.
  - `MediaTransport1.State` (`idle`/`pending`/`active`), `Codec`, `Volume` (uint16 0–127 for A2DP). The doc says Volume is "only writeable when the transport was acquired by the sender", but the 5.82 `set_volume` setter has no owner check: it validates the type and calls `media_transport_set_volume` ([profiles/audio/transport.c @5.82](https://github.com/bluez/bluez/blob/5.82/profiles/audio/transport.c)). **Gap:** whether a phone acts on a Pi-side write (the AVRCP volume-changed notification) varies by phone. Test it.
  - `MediaPlayer1` on `…/dev_XX/playerN`: `Play/Pause/Stop/Next/Previous`, `Status`, `Position`, `Track` (`Title`, `Artist`, `Album`, `Duration`, …).
- **rfkill is outside D-Bus:** `/dev/rfkill` is root-writable only (observed). Clearing the block is a provisioning step, not a runtime backend action.

---

## 4. Wi-Fi + Bluetooth coexistence on the CYW43438

| Claim | Source |
|---|---|
| The Pi 3B wireless module "acts as two components": 2.4 GHz-only Wi-Fi and Bluetooth 4.1/BLE | [sbc-models.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/sbcs/sbc-models.adoc) |
| The CYW43438 shares one 2.4 GHz antenna between WLAN and Bluetooth through an integrated switch. The BT and WLAN cores exchange coexistence signalling directly, without the host. It supports a 2-wire external coexistence interface and enhanced coexistence (ECI) | [Infineon CYW43438 datasheet](https://www.infineon.com/dgdl/Infineon-YW43438_Single-Chip_IEEE_802_11_b_g_n_MAC_Baseband_Radio_with_Integrated_Bluetooth_5-DataSheet-v16_00-EN.pdf?fileId=8ac78c8c882315570188262f3ff11a8a). **Caveat:** taken from search excerpts of the datasheet, not a full read of the PDF |
| The Pi's NVRAM enables firmware BT coexistence with Cypress-tuned parameters | Observed below |

```text
$ readlink -f /lib/firmware/brcm/brcmfmac43430-sdio.raspberrypi,3-model-b.txt -> /usr/lib/firmware/brcm/brcmfmac43430-sdio.txt
$ grep -n -i -E 'btc|coex' that file
61:# Improved Bluetooth coexistence parameters from Cypress
62:btc_mode=1
63:btc_params8=0x4e20
64:btc_params1=0x7530
$ dmesg: brcmfmac: Firmware: BCM43430/1 wl0: Jun 14 2023 ... version 7.45.96.s1
```

**Where the sources are silent:** neither Raspberry Pi nor Infineon publishes figures for A2DP dropouts, throughput loss or latency under concurrent Wi-Fi load on this chip. They also do not document what `btc_params1`/`btc_params8` do. Raspberry Pi's documentation says nothing about Bluetooth audio quality on the 3B. **Inference:** the risk is BT stutter while Wi-Fi is busy (web UI, artwork, AirPlay buffering for another Source during Handoff), and Wi-Fi throughput loss while A2DP is active. Mitigations within reach: Ethernet (eth0 is present but unplugged), and keeping Wi-Fi traffic low while BT plays. Channel choice does not separate the radios, because Classic BT hops across the whole 2.4 GHz band. **Measure this (§6 step 7).**

---

## 5. How a Bluetooth Source maps onto Cantina

Current code on this branch: `SourceId` has only `Airplay` ([backend/src/model.rs:14](../../backend/src/model.rs)). Adapters implement `SourceAdapter { id(), send_command(SourceCommand) }` and emit `SourceEvent`s ([backend/src/source.rs](../../backend/src/source.rs)). The Coordinator does Handoff on `PlaybackChanged{Playing}` and then dispatches `PauseOrDrop` to the previous source. It handles sender volume via `VolumeChanged{initial}` / `SetVolume` ([backend/src/coordinator.rs:273-405](../../backend/src/coordinator.rs)). The AirPlay adapter already chooses between the system and session bus (`DbusBus::System => Connection::system()`, [airplay.rs:376](../../backend/src/adapters/airplay.rs)).

### 5.1 Source and Player State

- New `SourceId::Bluetooth` (`"bluetooth"`). This is a wire change, so regenerate `openapi.json` and `api.generated.ts` per [AGENTS.md](../../AGENTS.md). Add it to `SourceId::ALL`. Update [GLOSSARY.md](../../GLOSSARY.md) "Source", which still says AirPlay is the only one.
- `AvailabilityChanged.available` = `Adapter1.Powered` (false while rfkill-blocked; `PowerState` gives the reason).
- `PlaybackChanged`: **Inference / recommendation:** treat `MediaTransport1.State == "active"` as `Playing`, because it means audio is flowing. Treat `idle` with a connected device as `Paused`, and no connected device as `Stopped`. `MediaPlayer1.Status` refines this when the phone provides AVRCP, but not every sender sends it.
- `MetadataChanged` from `MediaPlayer1.Track` (`Title`/`Artist`/`Album`/`Duration` ms) and `Position`. `artwork: None` (§5.4).
- `SourceCapabilities`: play/pause/next/previous are true only when a `MediaPlayer1` object exists for the connected device.

### 5.2 Handoff

- **Bluetooth starts while another Source plays:** the transport goes `active` → `PlaybackChanged{Bluetooth, Playing}` → the existing Coordinator path promotes Bluetooth and sends `PauseOrDrop` to AirPlay (`DropSession`). No Coordinator change is needed.
- **Another Source starts while Bluetooth plays:** `PauseOrDrop` for Bluetooth = `MediaPlayer1.Pause()` (AVRCP PAUSE to the phone). Fall back to `Device1.Disconnect()` if the transport is still `active` after a short timeout, or if no `MediaPlayer1` exists. Disconnect is the equivalent of shairport-sync `DropSession`. **Gap:** whether a given phone honours AVRCP pause is phone-specific.
- **Audio mixing during the overlap:** with `media-source-role = playback`, the BT stream links to the default sink alongside other streams. Until the phone actually pauses, both are audible. That is the same behaviour as today's AirPlay handoff window.

### 5.3 Volume

Cantina has one master Volume Level per Output (PipeWire default sink). It already syncs sender sliders: on `VolumeChanged{initial:true}` it pushes its own level to the sender, and later sender moves set master ([coordinator.rs:385-405](../../backend/src/coordinator.rs)). With PipeWire defaults, AVRCP absolute volume also drives the **BT stream node** volume (§2.2), which stacks on top of master. Options:

1. **Mirror AirPlay's model (fits existing code). Inference, verify on hardware:** remove `a2dp_source` from `bluez5.hw-volume` (device rule), so PipeWire keeps the BT node at 100 % and does not follow AVRCP volume. The adapter reads `MediaTransport1.Volume` (0–127 → 0–100) as `VolumeChanged`, and writes it on `SetVolume`. **Gap:** with hw-volume off, does BlueZ still update `MediaTransport1.Volume` from the phone's SetAbsoluteVolume, and does the phone still send at full scale? The [MediaTransport doc](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.MediaTransport.rst) marks Volume `optional`. Test with an iPhone and an Android phone.
2. **Ignore phone volume:** hw-volume off and no Volume sync. The phone attenuates in software, so users must max the phone. Simplest, but worse UX.
3. **Keep PipeWire's hw-volume:** the phone controls the BT node and Cantina controls master. Two attenuators, which conflicts with the single-master-volume rule. Not recommended.

### 5.4 Artwork

`MediaPlayer1.Track.ImgHandle` is `[experimental]` and "valid only during the lifetime of an OBEX BIP connection to the ObexPort" ([MediaPlayer.rst @5.82](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.MediaPlayer.rst)). `ObexPort` is registered with `G_DBUS_PROPERTY_FLAG_EXPERIMENTAL` ([profiles/audio/player.c @5.82](https://github.com/bluez/bluez/blob/5.82/profiles/audio/player.c)). Fetching the image goes through `org.bluez.obex.Image1 [experimental]` on obexd ([doc/org.bluez.obex.Image.rst @5.82](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.obex.Image.rst); [obexd/client/bip.c](https://github.com/bluez/bluez/blob/5.82/obexd/client/bip.c)). On the Pi, bluetoothd runs without `-E`, `Experimental` is unset, and `bluez-obexd` is not installed (observed). **Conclusion:** no Bluetooth artwork in v1. Adding it means enabling experimental mode, a session-bus obexd, and phone support for AVRCP 1.6 cover art. The phone-support part is **Gap**, untested.

### 5.5 Existing `mpris-proxy` (side effect to decide on)

```text
$ systemctl --user status mpris-proxy  ->  loaded (/usr/lib/systemd/user/mpris-proxy.service; enabled; preset: enabled), active (running), PID 922
$ busctl --system list | grep :1.14  ->  :1.14  922  mpris-proxy  cantina  user@1000.service
journal: bluetoothd: Player registered: sender=:1.14 path=/_1_17
```

`mpris-proxy` bridges session-bus MPRIS players to BlueZ, and BlueZ `MediaPlayer1` to session-bus MPRIS ([tools/mpris-proxy.c](https://github.com/bluez/bluez/blob/5.82/tools/mpris-proxy.c)). It is already exporting shairport-sync's MPRIS player to BlueZ. **Inference:** once Bluetooth is powered, a connected phone could see AirPlay metadata and send AVRCP commands to shairport-sync, and the phone's player will also appear as an extra MPRIS player on the session bus. Cantina's AirPlay adapter binds the fixed name `org.mpris.MediaPlayer2.ShairportSync` ([airplay.rs:337](../../backend/src/adapters/airplay.rs)), so it will not get confused. Still, the design should **decide whether to mask `mpris-proxy` for `cantina`** to keep one owner of AVRCP behaviour. **Gap:** effect on real phones untested.

### 5.6 Pairing model (unchanged from prior research, re-checked at 5.82)

Use a `NoInputNoOutput` agent. Open a Settings-initiated, time-boxed `Discoverable` window, with `DiscoverableTimeout` defaulting to 180 s. Accept `RequestAuthorization` only while the window is open, then set `Trusted = true`, and accept `AuthorizeService` for trusted devices only. Keep `AlwaysPairable=false`, `JustWorksRepairing=never` and `SecureConnections=on`. Just Works has no MITM protection, so the short, authenticated window is the mitigation. Paired-phone names and MACs are household personal data (GDPR): keep them in BlueZ's `/var/lib/bluetooth` and do not log them. Not an AI Act matter.

---

## 6. Proposed verification plan for the Pi (to run later, NOT run now)

Run in order. Steps 1–2 change system state and need explicit approval.

```bash
# 1. Provisioning (root, one-time; candidate for deploy/rpi/setup.sh)
sudo rfkill unblock bluetooth                   # systemd-rfkill persists this
sudo apt-get install -y libspa-0.2-bluetooth
dpkg -L libspa-0.2-bluetooth | grep bluez5/     # expect libspa-bluez5.so + codec .so; confirm no aac
# optional /etc/bluetooth/main.conf: [General] Class = 0x000414 ; then sudo systemctl restart bluetooth

# 2. WirePlumber fragment (as cantina), e.g. ~/.config/wireplumber/wireplumber.conf.d/51-bluetooth.conf
#    monitor.bluez.properties = { bluez5.roles = [ a2dp_sink ] }
#    (plus a monitor.bluez.rules entry for bluez5.hw-volume if the design picks §5.3 option 1)
systemctl --user restart wireplumber

# 3. Controller up
bluetoothctl show | grep -E 'Powered|PowerState|Class'   # expect Powered: yes, PowerState: on
journalctl -b -u bluetooth | tail                          # 0x03 error gone? Endpoints registered?
busctl --system tree org.bluez                             # expect /org/bluez/hci0 (+ PipeWire endpoints)

# 4. Permission proof as unprivileged cantina (no sudo)
busctl --system set-property org.bluez /org/bluez/hci0 org.bluez.Adapter1 Alias s "Cantina"
busctl --system get-property org.bluez /org/bluez/hci0 org.bluez.Adapter1 Alias

# 5. Pair one phone manually (interactive agent, temporary)
bluetoothctl   # agent NoInputNoOutput; default-agent; discoverable on; pairable on
               # pair from phone; then: trust <MAC>; discoverable off

# 6. Stream end to end
wpctl status                                         # expect bluez_input.<MAC> stream linked to the default sink
busctl --system introspect org.bluez /org/bluez/hci0/dev_XX_XX_XX_XX_XX_XX/fdN   # State=active, Codec, Volume
busctl --system introspect org.bluez /org/bluez/hci0/dev_XX_XX_XX_XX_XX_XX/player0  # Status, Track
busctl --system call org.bluez /org/bluez/hci0/dev_XX/player0 org.bluez.MediaPlayer1 Pause   # Handoff primitive
busctl --system call org.bluez /org/bluez/hci0/dev_XX org.bluez.Device1 Disconnect           # fallback primitive
#   Codec check: iPhone -> expect SBC (0x00); Android with aptX -> vendor codec 0xff
#   Volume: move phone volume; watch `busctl --system monitor org.bluez` for Volume and `wpctl status` node volume

# 7. Coexistence and resource load (Wi-Fi only, Ethernet unplugged, as in production today)
ps -o rss,pcpu,cmd -C bluetoothd,pipewire,wireplumber      # idle vs streaming (SBC and aptX-HD)
# while streaming: run iperf3 to another LAN host over wlan0 for 60 s, then load the web UI and artwork;
# listen for dropouts, and check `journalctl --user -u pipewire` for underruns. Repeat with AirPlay playing.

# 8. Persistence
sudo reboot; then repeat step 3. The phone should reconnect (trusted) and audio should play without re-pairing.
```

---

## Sources

- Raspberry Pi: [sbc-models.adoc](https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/sbcs/sbc-models.adoc); [firmware overlays README](https://github.com/raspberrypi/firmware/blob/master/boot/overlays/README)
- Infineon: [CYW43438 datasheet](https://www.infineon.com/dgdl/Infineon-YW43438_Single-Chip_IEEE_802_11_b_g_n_MAC_Baseband_Radio_with_Integrated_Bluetooth_5-DataSheet-v16_00-EN.pdf?fileId=8ac78c8c882315570188262f3ff11a8a); [CYW43438 product page](https://www.infineon.com/part/CYW43438)
- BlueZ 5.82: [src/main.conf](https://github.com/bluez/bluez/blob/5.82/src/main.conf), [src/main.c](https://github.com/bluez/bluez/blob/5.82/src/main.c), [src/adapter.c](https://github.com/bluez/bluez/blob/5.82/src/adapter.c), [src/bluetooth.conf](https://github.com/bluez/bluez/blob/5.82/src/bluetooth.conf), [profiles/audio/transport.c](https://github.com/bluez/bluez/blob/5.82/profiles/audio/transport.c), [profiles/audio/player.c](https://github.com/bluez/bluez/blob/5.82/profiles/audio/player.c), [doc/org.bluez.Adapter.rst](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.Adapter.rst), [doc/org.bluez.Agent.rst](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.Agent.rst), [doc/org.bluez.MediaTransport.rst](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.MediaTransport.rst), [doc/org.bluez.MediaPlayer.rst](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.MediaPlayer.rst), [doc/org.bluez.obex.Image.rst](https://github.com/bluez/bluez/blob/5.82/doc/org.bluez.obex.Image.rst), [tools/mpris-proxy.c](https://github.com/bluez/bluez/blob/5.82/tools/mpris-proxy.c)
- PipeWire 1.4.2: [pipewire-props.7.md](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/doc/dox/config/pipewire-props.7.md), [bluez5-dbus.c](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/bluez5-dbus.c), [bluez5/meson.build](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/meson.build), codec files linked in §2.3
- WirePlumber 0.5.8: [bluetooth.rst](https://gitlab.freedesktop.org/pipewire/wireplumber/-/blob/0.5.8/docs/rst/daemon/configuration/bluetooth.rst); installed `/usr/share/wireplumber/wireplumber.conf` and `scripts/monitors/bluez.lua` on the Pi
- Debian: [libspa-0.2-bluetooth arm64 filelist (trixie)](https://packages.debian.org/trixie/arm64/libspa-0.2-bluetooth/filelist); `apt-cache show/policy` on the Pi for the `+rpt5` build
