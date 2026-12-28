# Raspberry Pi install guide

Defaults: user `cantina`, hostname `cantina`, port `80`, 3.5 mm audio.  
Target hardware: **Raspberry Pi 2B (`armhf` / `armv7`)** and **Raspberry Pi 3B (`arm64` / `aarch64` or `armhf`)** — 1 GB RAM  
Provisioning bundle: [`deploy/rpi/`](../deploy/rpi/) (`setup.sh`, `deploy.sh`, `verify.sh`, `templates/`)

Most people only need the [one-command setup](#one-command-recommended) in section 7. The rest of this guide explains what it installs and why, for anyone who wants to set up the Pi by hand or debug it.

---

## 1. Base OS & Architecture Matrix

- **OS Image:** **Raspberry Pi OS Lite (Debian 13 "Trixie")**, freshly flashed with Raspberry Pi Imager.
  - Why Trixie Lite: current mainline Raspberry Pi OS release, modern PipeWire + WirePlumber (`0.5.x`), systemd 257+, `glibc 2.41`, 64-bit `time_t` (`t64`) on `armhf`, native `cloud-init` first-boot provisioning, and zero desktop overhead.
  - Avoid in-place `bookworm -> trixie` upgrades; always start from a clean image.
- **Cross-compile glibc floor:** Pin `cargo-zigbuild` to **glibc `.2.36`** (Debian 12 Bookworm floor) so binaries run cleanly on both Bookworm and Trixie without ABI issues.

| Board | SoC | Recommended OS Image | `uname -m` | Rust Cross-Compile Target | Receiver Binary Arch |
|---|---|---|---|---|---|
| **Raspberry Pi 2B v1.1** | BCM2836 (32-bit only) | Raspberry Pi OS Lite (**32-bit `armhf`**) | `armv7l` | `armv7-unknown-linux-gnueabihf.2.36` | `armv7` / `armhf` |
| **Raspberry Pi 2B v1.2** | BCM2837 (64-bit capable) | 32-bit `armhf` or 64-bit `arm64` | `armv7l` / `aarch64` | Matches OS | Matches OS |
| **Raspberry Pi 3B** | BCM2837 (64-bit) | Raspberry Pi OS Lite (**64-bit `arm64`**) | `aarch64` | `aarch64-unknown-linux-gnu.2.36` | `arm64` / `aarch64` |

> **Dev tip:** If you want to swap a single microSD card back and forth between a Pi 2B v1.1 and a Pi 3B during bring-up, flash **32-bit `armhf`**. For dedicated Pi 3B deployment, use **64-bit `arm64`**. All install paths and scripts auto-detect architecture from `uname -m`.

---

## 2. Process & Privilege Topology (Key Architecture Decision)

The biggest source of fragility on headless Raspberry Pi PipeWire setups is splitting audio daemons across multiple Linux users (root, `shairport-sync`, `pi`), which breaks PipeWire socket access, requires custom system D-Bus XML policies, and triggers `PrivateTmp` cover-art permission failures.

**Topology:** run **the entire audio & control plane under one lingering user (`cantina`, UID 1000, in the `audio` group)** via `systemd --user`, leaving only **two minimal system services** (`avahi-daemon` and `nqptp`) at PID 1.

```text
System systemd (root / privileged)
├── avahi-daemon.service          mDNS / DNS-SD (cantina.local, AirPlay)
├── nqptp.service                 AirPlay 2 PTP clock sync (UDP 319/320 -> /dev/shm)
└── systemd-timesyncd.service     Accurate clock for TLS & logs

Lingering user systemd (`cantina`, UID 1000, group `audio`, `loginctl enable-linger cantina`)
├── pipewire.service              Shared audio graph (XDG_RUNTIME_DIR/pipewire-0)
├── pipewire-pulse.service        PulseAudio compat socket
├── wireplumber.service           Default sink & master volume owner (`wpctl`)
│
├── shairport-sync.service        AirPlay 2 -> native PipeWire (`pw`), session D-Bus/MPRIS
│
└── cantina.service               Single Rust binary + embedded SvelteKit 3 SPA (0.0.0.0:80)
                                  ├── Volume: `wpctl` (inherits XDG_RUNTIME_DIR)
                                  └── AirPlay: session D-Bus (`zbus`) + tmpfs cover art
```

### Why this topology wins

| Concern | Single lingering `cantina` user (chosen) | Mixed root/system daemons (Rejected) |
|---|---|---|
| **PipeWire audio routing** | Native user session (`pipewire-0`, `pipewire-pulse`, `pipewire-alsa`) works out of the box for the receiver. | System daemons fail to reach user PipeWire sockets or require unsupported system-wide PipeWire hacks. |
| **D-Bus & MPRIS** | `shairport-sync` uses `dbus_service_bus = "session"` and `mpris_service_bus = "session"` — zero `/etc/dbus-1/system.d/` XML policies; same session bus as `cantina-server`. | Requires custom system-bus policy XML files and splits system-bus (`shairport-sync`) from session-bus daemons. |
| **AirPlay cover art** | Cached in `$XDG_RUNTIME_DIR/shairport-sync/coverart` (tmpfs, zero SD wear, directly readable by `cantina-server`). | `PrivateTmp=yes` or cross-user permissions cause `ENOENT`/`EACCES` on `file://` artwork URIs. |
| **Receiver visibility** | `loginctl enable-linger cantina` keeps user services alive across boot and SSH disconnect. | User sessions terminate on SSH logout, and the receivers vanish from senders' lists. |
| **Fast dev deploys from macOS** | `rsync`/`scp` overwrites `/opt/cantina/bin/cantina-server` directly as `cantina` — no `sudo` needed in deploy loop. | Requires `sudo` and permission fixups on every binary push. |

> **Note on D-Bus bus choice:** `shairport-sync`'s upstream default is `"system"`. Co-locating `shairport-sync` as a user service with `"session"` is strictly cleaner with PipeWire. Cantina's AirPlay adapter should still allow overriding via `CANTINA_DBUS_BUS=session|system` (default `session`).

---

## 3. Filesystem & Configuration Layout

| Path | Owner | Purpose |
|---|---|---|
| `/opt/cantina/bin/` | `cantina:cantina` | Deployed binaries: `cantina-server`, `cantina-apply-settings` |
| `/usr/local/bin/` | `root:root` | Source-built binaries: `shairport-sync`, `nqptp` |
| `/etc/cantina/` | `cantina:cantina` | Receiver & app configs: `shairport-sync.conf`, `cantina.env` |
| `/var/lib/cantina/` | `cantina:cantina` | Persistent state (`settings.env`, `settings-pin`) |
| `/home/cantina/.config/systemd/user/` | `cantina:cantina` | User units: `shairport-sync`, `cantina` |
| `/home/cantina/.config/wireplumber/wireplumber.conf.d/` | `cantina:cantina` | Headless WirePlumber override (`50-headless.conf`), Bluetooth A2DP sink (`51-bluetooth.conf`) |
| `/run/user/1000/shairport-sync/coverart` | `cantina:cantina` | RAM-backed (`tmpfs`) AirPlay cover art cache (zero SD card writes) |

---

## 4. Target Resource Budget (1 GB RAM)

Keeping plenty of headroom on Raspberry Pi 2B/3B (1,024 MB total RAM, zero swap thrashing):

| Component | Expected Active RSS |
|---|---|
| Base Raspberry Pi OS Lite + systemd + Avahi + `nqptp` | ~70–90 MB |
| PipeWire + WirePlumber + `pipewire-pulse` | ~25–40 MB |
| `shairport-sync` | ~15–25 MB |
| `cantina-server` (Rust + embedded static SPA) | ~15–25 MB |
| **Total expected steady-state RSS** | **~125–180 MB** (~80%+ free RAM) |

---

## 5. Step-by-Step Base Bring-Up

### Stage 0 — Flash & First Boot (Raspberry Pi Imager)

Flash **Raspberry Pi OS Lite (Trixie)** (`armhf` for Pi 2B v1.1, `arm64` for Pi 3B) using Raspberry Pi Imager's OS Customization (`cloud-init` on Trixie):

- **Hostname:** `cantina` (reachable at `cantina.local` over mDNS)
- **Username:** `cantina`
- **SSH:** Enabled, **public-key authentication only** (paste your macOS `~/.ssh/id_ed25519.pub`)
- **Network:** Ethernet preferred for initial bring-up, or Wi-Fi credentials configured in Imager
- **Locale & timezone:** Set local timezone + Wi-Fi country code

Boot the Pi and verify access:
```bash
ssh cantina@cantina.local
uname -m && cat /etc/os-release
```

### Stage 1 — Base OS Tuning (Audio Reliability, 1 GB RAM & SD Longevity)

1. **Firmware config (`/boot/firmware/config.txt`):**
   - Ensure onboard audio is enabled:
     ```ini
     dtparam=audio=on
     ```
   - Reclaim GPU RAM for headless operation (raise later if attaching a touchscreen):
     ```ini
     gpu_mem=16
     ```
   - Keep onboard Bluetooth: the Bluetooth Source uses it (see [Bluetooth provisioning](#bluetooth-provisioning)). Do not add `dtoverlay=disable-bt`, and do not use `miniuart-bt` (its lower baud rate is too slow for A2DP).
2. **Disable Wi-Fi power management (Pi 3B Wi-Fi):**
   Wi-Fi power-save causes AirPlay 2 dropouts and mDNS discovery disappearing. Create `/etc/NetworkManager/conf.d/wifi-powersave-off.conf`:
   ```ini
   [connection]
   wifi.powersave = 2
   ```
3. **Volatile `journald` logs (protect SD card):**
   Create `/etc/systemd/journald.conf.d/cantina.conf`:
   ```ini
   [Journal]
   Storage=volatile
   RuntimeMaxUse=32M
   ```
4. **Compressed RAM swap (`zram`) instead of SD swap:**
   ```bash
   sudo apt update && sudo apt upgrade -y
   sudo apt install -y --no-install-recommends systemd-zram-generator
   ```
   Create `/etc/systemd/zram-generator.conf`:
   ```ini
   [zram0]
   zram-size = 256
   compression-algorithm = zstd
   ```
   Disable legacy disk swap if present (`sudo systemctl disable --now dphys-swapfile 2>/dev/null || true`).
   > **Compile note:** During the one-time source build of `shairport-sync` on a 1 GB Pi, limit parallelism to `make -j2` so RAM stays comfortable.
5. **Unprivileged port 80 for `cantina-server`:**
   Create `/etc/sysctl.d/99-cantina.conf`:
   ```ini
   net.ipv4.ip_unprivileged_port_start=80
   ```
   Apply immediately: `sudo sysctl --system`.
6. **Appliance user groups, lingering & directories:**
   ```bash
   sudo usermod -aG audio cantina
   sudo loginctl enable-linger cantina
   sudo install -d -o cantina -g cantina /opt/cantina/bin /etc/cantina /var/lib/cantina
   sudo reboot
   ```

### Stage 2 — Core Packages & PipeWire Audio Bus

Install minimal runtime packages (explicit packages with `--no-install-recommends` to avoid pulling desktop bloat):

```bash
sudo apt install -y --no-install-recommends \
  avahi-daemon avahi-utils \
  dbus-user-session \
  pipewire pipewire-alsa pipewire-pulse wireplumber \
  alsa-utils libasound2-plugins \
  playerctl curl jq ca-certificates
```

Configure WirePlumber for headless operation (prevents logind graphical-seat stalls) at `~/.config/wireplumber/wireplumber.conf.d/50-headless.conf`:

```text
wireplumber.profiles = {
  main = {
    monitor.bluez.seat-monitoring = disabled
  }
}
```

Enable and start the PipeWire user stack:

```bash
systemctl --user daemon-reload
systemctl --user enable --now \
  pipewire.socket pipewire.service \
  pipewire-pulse.socket pipewire-pulse.service \
  wireplumber.service
```

Verify 3.5 mm audio output (`bcm2835 Headphones`) before installing any receivers:

```bash
aplay -l
wpctl status
wpctl get-volume @DEFAULT_AUDIO_SINK@
speaker-test -c 2 -t wav -l 1
```

`setup.sh --base` finds the onboard 3.5 mm (`bcm2835 Headphones`) sink by its card name and saves its node name as `default.configured.audio.sink` with `pw-metadata`, so it stays the Output when HDMI or a USB DAC is attached later; it also unmutes it and sets volume to 65%. Switch the Output by name the same way (`wpctl set-default <id>` is not reliable here: ids change and it fails silently on WirePlumber 0.5.8).

#### Bluetooth provisioning

`setup.sh --base` (or `setup.sh --bluetooth` alone, on an installed Pi) prepares the Pi to be an A2DP sink, but leaves the controller unpowered. Cantina powers it when Bluetooth is switched on in Settings.

- Installs `bluez`, `rfkill` and `libspa-0.2-bluetooth` (PipeWire's BlueZ plugin).
- Sets `AutoEnable=false` in `/etc/bluetooth/main.conf` (BlueZ reads no drop-ins; the original is kept as `main.conf.orig`), so the controller stays unpowered at boot.
- Runs `sudo rfkill unblock bluetooth` with `bluetooth.service` stopped, then starts it; systemd-rfkill saves and restores the unblock at every boot. A Pi OS image can ship with Bluetooth soft-blocked, and BlueZ cannot power a blocked controller (`org.bluez.Error.Blocked`). The stop matters: a running bluetoothd 5.82 powers the controller on any unblock, whatever `AutoEnable` says.
- Installs `~/.config/wireplumber/wireplumber.conf.d/51-bluetooth.conf`: A2DP sink role only (`bluez5.roles = [ a2dp_sink ]`) and hardware volume off (`bluez5.enable-hw-volume = false`), so the phone's slider does not attenuate the stream under the master Volume Level.
- Masks `mpris-proxy` for `cantina`, so a phone cannot see or control AirPlay over AVRCP.

Check: `bluetoothctl show` reports `Powered: no` after a reboot, and `bluetoothctl power on` succeeds.

### Stage 3 — Receiver Install Base

#### 3a. AirPlay 2: `nqptp` + `shairport-sync`

Debian's packaged `shairport-sync` typically omits AirPlay 2 and/or PipeWire flags, so build `nqptp` and `shairport-sync` from upstream source with AirPlay 2, native PipeWire (`--with-pipewire`), metadata, D-Bus, and MPRIS enabled.

**Build dependencies (Debian Trixie):**
```bash
sudo apt install -y --no-install-recommends \
  build-essential git autoconf automake libtool pkg-config xxd \
  systemd-dev libpipewire-0.3-dev \
  libpopt-dev libconfig-dev libasound2-dev libavahi-client-dev \
  libssl-dev libsoxr-dev libglib2.0-dev libplist-dev libplist-utils libsodium-dev \
  libavutil-dev libavcodec-dev libavformat-dev uuid-dev libgcrypt-dev
```

**Build & enable `nqptp` (system service — binds UDP 319/320):**
```bash
mkdir -p ~/src && cd ~/src
git clone https://github.com/mikebrady/nqptp.git
cd nqptp
autoreconf -fi
./configure --with-systemd-startup
make -j2
sudo make install
sudo systemctl enable --now nqptp
```

**Build `shairport-sync` (installed to `/usr/local/bin/shairport-sync`, run as user service):**
```bash
cd ~/src
git clone https://github.com/mikebrady/shairport-sync.git
cd shairport-sync
autoreconf -fi
./configure \
  --sysconfdir=/etc/cantina \
  --with-pipewire \
  --with-airplay-2 \
  --with-avahi \
  --with-ssl=openssl \
  --with-soxr \
  --with-metadata \
  --with-dbus-interface \
  --with-mpris-interface
make -j2
sudo make install
```

**Config (`/etc/cantina/shairport-sync.conf`):**
```c
general = {
    name = "Cantina";
    output_backend = "pipewire";
    ignore_volume_control = "yes";   // PipeWire owns master volume
    dbus_service_bus = "session";
    mpris_service_bus = "session";
};

metadata = {
    enabled = "yes";
    include_cover_art = "yes";
    cover_art_cache_directory = "/run/user/1000/shairport-sync/coverart";
};
```

**User unit (`~/.config/systemd/user/shairport-sync.service`):**
```ini
[Unit]
Description=Shairport Sync AirPlay 2 Receiver
After=network-online.target pipewire.service wireplumber.service
Wants=pipewire.service wireplumber.service

[Service]
Type=simple
ExecStartPre=/usr/bin/mkdir -p %t/shairport-sync/coverart
ExecStart=/usr/local/bin/shairport-sync -c /etc/cantina/shairport-sync.conf
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
```

### Stage 4 — Cantina Service & macOS Cross-Compile Deploy Loop

**Environment file (`/etc/cantina/cantina.env`):**
```bash
CANTINA_BIND=0.0.0.0:80
CANTINA_MOCK=false
RUST_LOG=cantina_server=info,tower_http=info
```

**Runtime settings (`/var/lib/cantina/settings.env`, Pi-owned, mode 0600):**
`setup.sh` creates it once, from `DEVICE_NAME` in `deploy/rpi/site.env` (default `Cantina`), and never overwrites it.
Everything in `/etc/cantina/` is generated from the templates and this file by `/opt/cantina/bin/cantina-apply-settings`,
so edit `settings.env`, not `/etc/cantina/`, then run that command. It restarts only the receivers whose config changed.
A file in `/etc/cantina/` that differed from the generated one is kept once as `<file>.bak`.
`CANTINA_*` lines in `settings.env` override `cantina.env`
after `systemctl --user restart cantina`.

```bash
DEVICE_NAME=Kitchen
```

**User unit (`~/.config/systemd/user/cantina.service`):**
```ini
[Unit]
Description=Cantina Audio Appliance Server
After=network-online.target pipewire.service wireplumber.service
Wants=pipewire.service wireplumber.service

[Service]
Type=simple
EnvironmentFile=/etc/cantina/cantina.env
EnvironmentFile=-/var/lib/cantina/settings.env
ExecStart=/opt/cantina/bin/cantina-server
Restart=on-failure
RestartSec=2

[Install]
WantedBy=default.target
```

Enable all receiver + Cantina user services:
```bash
systemctl --user daemon-reload
systemctl --user enable --now \
  shairport-sync.service \
  cantina.service
```

**macOS cross-compile & push loop (one-time host setup):**
```bash
brew install zig cargo-zigbuild cmake
rustup target add armv7-unknown-linux-gnueabihf aarch64-unknown-linux-gnu
```

**Build & deploy a fresh binary to the Pi:**
```bash
# 1. Build static SvelteKit 3 SPA (embedded into the Rust binary via rust-embed)
pnpm --dir frontend build

# 2. Cross-compile for target Pi (pick armv7 for Pi 2B armhf, or aarch64 for Pi 3B arm64)
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.36
# cargo zigbuild --release --target armv7-unknown-linux-gnueabihf.2.36

# 3. Push binary & restart (no sudo required)
rsync -avz target/aarch64-unknown-linux-gnu/release/cantina-server \
  cantina@cantina.local:/opt/cantina/bin/cantina-server
ssh cantina@cantina.local 'systemctl --user restart cantina.service'
```

---

## 6. Real-Hardware Verification & Discovery Checklist

Run these checks right after bringing up the base image. They prove the install base is healthy:

1. **Lingering & service health (reboot + SSH logout test):**
   ```bash
   loginctl show-user cantina -p Linger        # expect Linger=yes
   systemctl is-active avahi-daemon nqptp      # expect active active
   systemctl --user --failed                   # expect 0 loaded units
   ```
2. **PipeWire sink, volume & zero-`EBUSY` coexistence:**
   ```bash
   wpctl status
   wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 0.50
   wpctl get-volume @DEFAULT_AUDIO_SINK@       # expect Volume: 0.50
   ```
   Verify AirPlay starts playback with no ALSA `EBUSY`.
3. **mDNS visibility on LAN:**
   ```bash
   avahi-browse -rt _airplay._tcp
   ```
4. **AirPlay 2 D-Bus/MPRIS & cover art:**
   While casting from iOS/macOS to `Cantina`:
   ```bash
   busctl --user list | grep -i shairport
   playerctl -l
   busctl --user introspect org.gnome.ShairportSync /org/gnome/ShairportSync
   ls -la /run/user/1000/shairport-sync/coverart
   ```
   Confirm `org.gnome.ShairportSync.DropSession` cleanly terminates the active AirPlay session.
5. **Memory footprint on 1 GB RAM:**
   ```bash
   free -h
   ps -eo comm,rss --sort=-rss | head -n 15
   ```
   Confirm total steady-state RSS stays well under 300 MB with zero swap thrashing.

---

## 7. Automated Provisioning (`deploy/rpi/`)

For a single-Pi appliance, provisioning intentionally uses plain, idempotent bash scripts over SSH/rsync (no Ansible, Docker, or custom image builders) so every step is transparent, dependency-free, and fast to iterate on real hardware.

### One command (recommended)

Flash the Pi (Stage 0), then on a Mac or Linux machine with `ssh`, `rsync` and `curl`:

```bash
./deploy/rpi/deploy.sh --setup --release
```

Without `--release` it builds the binary instead, which needs macOS and the Stage 4 toolchain.

In a terminal it asks for anything missing from `deploy/rpi/site.env` (Pi host, receivers, device name; never tokens or URLs), saves the answers there (mode 0600, ignored by git; see `site.env.example`), and then:

1. checks the device name and downloads (or builds) the binary, so nothing on the Pi changes if either fails;
2. waits for SSH if the Pi is still booting, and syncs `deploy/rpi/` to `~/cantina-deploy`;
3. runs `setup.sh --base`, and reboots and waits if `/run/cantina-reboot-required` exists;
4. pushes the binary and runs `setup.sh` with the stages from `RECEIVERS` plus `--cantina`;
5. checks that PipeWire, WirePlumber, `cantina` and the selected receivers are active, and prints the UI address.

A run with a complete `site.env` asks nothing and works without a terminal. Plain `./deploy/rpi/deploy.sh` (no `--setup`) only rebuilds, pushes the binary and restarts `cantina`; it uses `PI_HOST` from `site.env` unless a host is given. After the first setup, the device name and other runtime settings belong to the Pi (`/var/lib/cantina/settings.env`, see Stage 4).

### Install a release (`--release`)

`--release` downloads `cantina-server-armv7` or `cantina-server-arm64` from [GitHub Releases](https://github.com/Glenf/cantina/releases) instead of building, with or without `--setup`:

```bash
./deploy/rpi/deploy.sh --release          # latest
./deploy/rpi/deploy.sh --release v1.2.3   # a specific version, also to roll back
```

It checks the binary against the release's `SHA256SUMS` before it changes anything on the Pi, and stops if the download fails or the checksum is missing or wrong. `SHA256SUMS` comes from the same release, so this catches a corrupt or mixed-up download, not a compromised release.

Only the binary comes from the release. `setup.sh` and the templates come from your checkout, so for an exact match check out the same tag before `--setup`. `--glibc` and `--skip-frontend` only affect a build, so they are errors with `--release`.

### Cut a release

1. Bump `version` in the workspace `Cargo.toml` (run `cargo check` so `Cargo.lock` follows) and merge to `main`.
2. Tag that commit on `main` and push the tag:

   ```bash
   git tag v1.2.3
   git push origin v1.2.3
   ```

The release workflow builds both binaries and publishes them with `SHA256SUMS`. It fails if the tag and `Cargo.toml` disagree.

### Step by step

Once the freshly flashed Pi 2B boots and responds at `cantina@cantina.local`:

```bash
# 1. Push the deploy/rpi/ bundle from macOS (no git clone needed on the Pi)
./deploy/rpi/deploy.sh --sync-scripts cantina@cantina.local

# 2. Run base OS tuning + PipeWire/WirePlumber setup, then reboot once
ssh cantina@cantina.local '~/cantina-deploy/setup.sh --base'
ssh cantina@cantina.local 'sudo reboot'

# 3. After reboot, install receivers & cantina.service (can run stage-by-stage or --all)
ssh cantina@cantina.local '~/cantina-deploy/setup.sh --cantina --airplay'

# 4. Cross-compile and deploy Cantina from macOS, or add --release to download it (auto-detects armv7 on Pi 2B / arm64 on Pi 3B)
./deploy/rpi/deploy.sh cantina@cantina.local

# 5. Run real-hardware verification checks
ssh cantina@cantina.local '~/cantina-deploy/verify.sh'
```

| Script | Runs on | Purpose |
|---|---|---|
| [`deploy/rpi/setup.sh`](../deploy/rpi/setup.sh) | Raspberry Pi (`cantina`) | Idempotent staged setup (`--base`, `--bluetooth`, `--airplay`, `--cantina`, `--all`) |
| [`deploy/rpi/deploy.sh`](../deploy/rpi/deploy.sh) | macOS dev host; macOS or Linux with `--release` | Builds SvelteKit SPA + cross-compiles `cantina-server` (`cargo-zigbuild`, auto-detecting arch) + `rsync` + restarts `cantina.service`; `--release` downloads the binary instead of building; `--setup` sets up the whole Pi from `site.env` |
| [`deploy/rpi/verify.sh`](../deploy/rpi/verify.sh) | Raspberry Pi (`cantina`) | Checks lingering, services, PipeWire/`wpctl`, session D-Bus/MPRIS, Cantina ports, mDNS, and 1 GB RAM budget |
