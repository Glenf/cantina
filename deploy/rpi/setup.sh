#!/usr/bin/env bash
set -euo pipefail

# Cantina Raspberry Pi install base provisioning script
# Runs as the appliance user (e.g. `cantina`), using sudo only for privileged OS steps.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TEMPLATES_DIR="${SCRIPT_DIR}/templates"
SITE_ENV="${SCRIPT_DIR}/site.env"
SETTINGS_ENV=/var/lib/cantina/settings.env

if [[ "${EUID}" -eq 0 ]]; then
  echo "ERROR: Run this script as the appliance user (e.g. 'cantina'), not root." >&2
  exit 1
fi

USER_UID="$(id -u)"
USER_NAME="$(id -un)"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/${USER_UID}}"
export DBUS_SESSION_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-unix:path=${XDG_RUNTIME_DIR}/bus}"

RAW_ARCH="$(uname -m)"
case "${RAW_ARCH}" in
  armv7l|armv7*) ARCH="armv7" ;;
  aarch64|arm64) ARCH="arm64" ;;
  *)
    echo "ERROR: Unsupported architecture: ${RAW_ARCH} (expected armv7l or aarch64)" >&2
    exit 1
    ;;
esac

RUN_BASE=false
RUN_BLUETOOTH=false
RUN_AIRPLAY=false
RUN_CANTINA=false
RUN_ALL=false
NEEDS_REBOOT=false

usage() {
  cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Idempotent Raspberry Pi install base setup for Cantina (detected arch: ${ARCH} / ${RAW_ARCH}).

Stages:
  --base          OS tuning (config.txt, Wi-Fi powersave, volatile journald, zram, port 80),
                  lingering user setup, core packages, PipeWire + WirePlumber, and --bluetooth
  --bluetooth     Bluetooth A2DP sink provisioning only; the controller stays unpowered
  --airplay       Build & configure nqptp (system) + shairport-sync (user, AirPlay 2 + PipeWire + D-Bus/MPRIS)
  --cantina       Install cantina.service user unit
  --all           Run all stages in order (--base --airplay --cantina);
                  RECEIVERS in site.env (e.g. "airplay") limits the receiver stages

Any stage except --base also installs cantina-apply-settings, creates
${SETTINGS_ENV} from site.env on first run (the Pi owns it afterwards), and renders /etc/cantina.

Options:
  -h, --help      Show this help
EOF
}

if [[ $# -eq 0 ]]; then
  usage
  exit 0
fi

while [[ $# -gt 0 ]]; do
  case "$1" in
    --base) RUN_BASE=true ;;
    --bluetooth) RUN_BLUETOOTH=true ;;
    --airplay) RUN_AIRPLAY=true ;;
    --cantina) RUN_CANTINA=true ;;
    --all)
      RUN_BASE=true
      RUN_AIRPLAY=true
      RUN_CANTINA=true
      RUN_ALL=true
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "ERROR: Unknown option: $1" >&2
      usage
      exit 1
      ;;
  esac
  shift
done

log() {
  printf '\n==> %s\n' "$*"
}

# Last KEY=value for a key in site.env, or empty. Never sourced, so a value cannot run code.
site_env_value() {
  local key="$1" line value=""
  [[ -f "${SITE_ENV}" ]] || return 0
  while IFS= read -r line || [[ -n "${line}" ]]; do
    if [[ "${line}" == "${key}="* ]]; then
      value="${line#"${key}="}"
    fi
  done < "${SITE_ENV}"
  printf '%s' "${value}"
}

if [[ "${RUN_ALL}" == "true" ]]; then
  read -ra receivers <<< "$(site_env_value RECEIVERS)"
  if [[ ${#receivers[@]} -gt 0 ]]; then
    RUN_AIRPLAY=false
    for receiver in "${receivers[@]}"; do
      case "${receiver}" in
        airplay) RUN_AIRPLAY=true ;;
        *)
          echo "ERROR: Unknown receiver '${receiver}' in RECEIVERS (${SITE_ENV}); use airplay." >&2
          exit 1
          ;;
      esac
    done
  fi
fi

ensure_config_txt_setting() {
  local file="$1"
  local key="$2"
  local value="$3"
  if grep -qE "^[[:space:]]*${key}=${value}([[:space:]]|$)" "${file}"; then
    return 0
  fi
  if grep -qE "^[[:space:]]*#?[[:space:]]*${key}=" "${file}"; then
    sudo sed -i -E "s|^[[:space:]]*#?[[:space:]]*${key}=.*|${key}=${value}|" "${file}"
  else
    printf '\n%s=%s\n' "${key}" "${value}" | sudo tee -a "${file}" >/dev/null
  fi
  NEEDS_REBOOT=true
}

stage_base() {
  log "Stage 1 & 2: Base OS tuning, lingering user & PipeWire audio bus (${ARCH})"

  sudo apt-get update
  sudo apt-get upgrade -y

  local boot_config="/boot/firmware/config.txt"
  if [[ ! -f "${boot_config}" && -f "/boot/config.txt" ]]; then
    boot_config="/boot/config.txt"
  fi
  if [[ -f "${boot_config}" ]]; then
    echo "Configuring ${boot_config} (dtparam=audio=on, gpu_mem=16)"
    # Key must include the dtparam name, or every dtparam= line gets rewritten.
    ensure_config_txt_setting "${boot_config}" "dtparam=audio" "on"
    ensure_config_txt_setting "${boot_config}" "gpu_mem" "16"
  else
    echo "WARN: Could not locate Raspberry Pi config.txt; skipping boot tuning." >&2
  fi

  if [[ -d /etc/NetworkManager ]]; then
    sudo install -d /etc/NetworkManager/conf.d
    sudo tee /etc/NetworkManager/conf.d/wifi-powersave-off.conf >/dev/null <<'EOF'
[connection]
wifi.powersave = 2
EOF
  fi

  sudo install -d /etc/systemd/journald.conf.d
  sudo tee /etc/systemd/journald.conf.d/cantina.conf >/dev/null <<'EOF'
[Journal]
Storage=volatile
RuntimeMaxUse=32M
EOF
  sudo systemctl restart systemd-journald || true

  sudo apt-get install -y --no-install-recommends systemd-zram-generator
  sudo tee /etc/systemd/zram-generator.conf >/dev/null <<'EOF'
[zram0]
zram-size = 256
compression-algorithm = zstd
EOF
  if systemctl list-unit-files dphys-swapfile.service >/dev/null 2>&1; then
    sudo systemctl disable --now dphys-swapfile.service 2>/dev/null || true
  fi

  sudo install -d /etc/sysctl.d
  sudo tee /etc/sysctl.d/99-cantina.conf >/dev/null <<'EOF'
net.ipv4.ip_unprivileged_port_start=80
EOF
  sudo sysctl --system >/dev/null

  if [[ " $(id -nG "${USER_NAME}") " != *" audio "* ]]; then
    sudo usermod -aG audio "${USER_NAME}"
    NEEDS_REBOOT=true
  fi
  sudo loginctl enable-linger "${USER_NAME}"

  sudo install -d -o "${USER_NAME}" -g "${USER_NAME}" \
    /opt/cantina/bin \
    /etc/cantina \
    /var/lib/cantina

  sudo apt-get install -y --no-install-recommends \
    avahi-daemon avahi-utils \
    dbus-user-session \
    pipewire pipewire-alsa pipewire-pulse wireplumber \
    alsa-utils libasound2-plugins \
    playerctl curl jq ca-certificates

  sudo systemctl enable --now avahi-daemon.service

  install -d "${HOME}/.config/wireplumber/wireplumber.conf.d"
  install -m 0644 \
    "${TEMPLATES_DIR}/wireplumber-50-headless.conf" \
    "${HOME}/.config/wireplumber/wireplumber.conf.d/50-headless.conf"

  provision_bluetooth

  if systemctl --user daemon-reload 2>/dev/null; then
    systemctl --user enable --now \
      pipewire.socket pipewire.service \
      pipewire-pulse.socket pipewire-pulse.service \
      wireplumber.service

    # Save the onboard 3.5mm jack (`bcm2835 Headphones`) as the configured Output, by sink name.
    # Ids change between boots and `wpctl set-default <id>` fails silently on WirePlumber 0.5.8,
    # so the name is written to PipeWire metadata instead; HDMI then cannot take over.
    sleep 1
    local jack_sink
    jack_sink="$(pw-dump 2>/dev/null | jq -r '[.[] | select(.info.props["media.class"]=="Audio/Sink" and .info.props["alsa.card_name"]=="bcm2835 Headphones")][0].info.props["node.name"] // empty')" || true
    if [[ -n "${jack_sink}" ]]; then
      echo "Saving 3.5mm jack (${jack_sink}) as the configured Output"
      pw-metadata -n default 0 default.configured.audio.sink "{\"name\":\"${jack_sink}\"}" Spa:String:JSON \
        || echo "WARN: could not save ${jack_sink} as the configured Output"
      wpctl set-mute @DEFAULT_AUDIO_SINK@ 0 || true
      wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 0.65 || true
    else
      echo "NOTE: no 3.5mm jack (bcm2835 Headphones) found; the default Output is left to WirePlumber."
    fi
  else
    echo "NOTE: User systemd bus not yet active; reboot to start PipeWire user services."
    NEEDS_REBOOT=true
  fi
}

# Makes the Bluetooth Source possible without turning it on: Cantina powers the controller.
provision_bluetooth() {
  log "Bluetooth: A2DP sink provisioning (controller left unpowered)"

  sudo apt-get install -y --no-install-recommends bluez rfkill libspa-0.2-bluetooth

  # BlueZ reads no drop-ins, so main.conf is edited (pristine copy kept as main.conf.orig).
  # AutoEnable=false keeps the controller unpowered at boot.
  local conf=/etc/bluetooth/main.conf
  if ! grep -qx 'AutoEnable=false' "${conf}"; then
    if ! grep -q '^#*[[:space:]]*AutoEnable[[:space:]]*=' "${conf}"; then
      echo "ERROR: ${conf} has no AutoEnable line to set; add 'AutoEnable=false' under [Policy]." >&2
      exit 1
    fi
    sudo sed -i.orig 's/^#*[[:space:]]*AutoEnable[[:space:]]*=.*/AutoEnable=false/' "${conf}"
  fi
  # A running bluetoothd (5.82) powers the controller on any rfkill unblock, whatever AutoEnable
  # says, so unblock while it is stopped; the start also loads main.conf. Cantina re-applies its
  # Bluetooth state after a bluetoothd restart. systemd-rfkill restores the unblock at every boot.
  sudo systemctl stop bluetooth.service
  sudo rfkill unblock bluetooth
  sudo systemctl start bluetooth.service

  install -d "${HOME}/.config/wireplumber/wireplumber.conf.d" "${HOME}/.config/systemd/user"
  install -m 0644 \
    "${TEMPLATES_DIR}/wireplumber-51-bluetooth.conf" \
    "${HOME}/.config/wireplumber/wireplumber.conf.d/51-bluetooth.conf"

  # Masked by hand (the symlink `systemctl --user mask` writes; needs no user bus): mpris-proxy
  # would let a phone see and control AirPlay over AVRCP, bypassing Cantina's Handoff.
  ln -sfn /dev/null "${HOME}/.config/systemd/user/mpris-proxy.service"
  if systemctl --user daemon-reload 2>/dev/null; then
    systemctl --user stop mpris-proxy.service 2>/dev/null || true
    systemctl --user try-restart wireplumber.service
  fi
}

stage_airplay() {
  log "Stage 3a: Building & configuring nqptp + shairport-sync (AirPlay 2 + PipeWire + D-Bus/MPRIS)"

  sudo apt-get update
  sudo apt-get install -y --no-install-recommends \
    build-essential git autoconf automake libtool pkg-config xxd \
    systemd-dev libpipewire-0.3-dev \
    libpopt-dev libconfig-dev libasound2-dev libavahi-client-dev \
    libssl-dev libsoxr-dev libglib2.0-dev libplist-dev libplist-utils libsodium-dev \
    libavutil-dev libavcodec-dev libavformat-dev uuid-dev libgcrypt-dev

  mkdir -p "${HOME}/src"

  if [[ -d "${HOME}/src/nqptp/.git" ]]; then
    git -C "${HOME}/src/nqptp" pull --ff-only
  else
    git clone https://github.com/mikebrady/nqptp.git "${HOME}/src/nqptp"
  fi
  (
    cd "${HOME}/src/nqptp"
    autoreconf -fi
    ./configure --with-systemd-startup
    make -j2
    sudo make install
  )
  sudo systemctl daemon-reload
  sudo systemctl enable nqptp.service
  sudo systemctl restart nqptp.service

  # Pinned: the AirPlay adapter is verified against this version's D-Bus/MPRIS behaviour.
  local shairport_ref="5.6.3"
  if [[ -d "${HOME}/src/shairport-sync/.git" ]]; then
    git -C "${HOME}/src/shairport-sync" fetch --tags
  else
    git clone https://github.com/mikebrady/shairport-sync.git "${HOME}/src/shairport-sync"
  fi
  git -C "${HOME}/src/shairport-sync" checkout --detach "${shairport_ref}"
  (
    cd "${HOME}/src/shairport-sync"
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
  )

  # Ensure no conflicting system-level shairport-sync daemon is enabled
  if systemctl list-unit-files shairport-sync.service >/dev/null 2>&1; then
    sudo systemctl disable --now shairport-sync.service 2>/dev/null || true
  fi

  install -d "${HOME}/.config/systemd/user"
  install -m 0644 \
    "${TEMPLATES_DIR}/systemd/shairport-sync.service" \
    "${HOME}/.config/systemd/user/shairport-sync.service"

  systemctl --user daemon-reload
  systemctl --user enable shairport-sync.service
  systemctl --user restart shairport-sync.service
}

install_settings() {
  log "Installing cantina-apply-settings and rendering /etc/cantina"

  sudo install -d -o "${USER_NAME}" -g "${USER_NAME}" /opt/cantina/templates
  install -m 0644 \
    "${TEMPLATES_DIR}/shairport-sync.conf" \
    "${TEMPLATES_DIR}/cantina.env" \
    /opt/cantina/templates/
  install -m 0755 "${SCRIPT_DIR}/apply-settings.sh" /opt/cantina/bin/cantina-apply-settings

  if [[ -f "${SETTINGS_ENV}" ]]; then
    echo "Keeping Pi-owned ${SETTINGS_ENV}; starting values in site.env are not reapplied."
    /opt/cantina/bin/cantina-apply-settings
    return
  fi

  local name
  name="$(site_env_value DEVICE_NAME)"
  (umask 077 && printf 'DEVICE_NAME=%s\n' "${name:-Cantina}" > "${SETTINGS_ENV}")
  # cantina-apply-settings checks the name. A file it refuses must not stay "Pi-owned", or every
  # re-run keeps it and fails again: remove it, so a fixed site.env is used next time.
  if ! /opt/cantina/bin/cantina-apply-settings; then
    rm -f "${SETTINGS_ENV}"
    echo "ERROR: fix DEVICE_NAME in site.env and run setup again." >&2
    exit 1
  fi
  echo "Created ${SETTINGS_ENV}"
}

stage_cantina() {
  log "Stage 4: Configuring Cantina server user service"

  install -d "${HOME}/.config/systemd/user"
  install -m 0644 \
    "${TEMPLATES_DIR}/systemd/cantina.service" \
    "${HOME}/.config/systemd/user/cantina.service"

  systemctl --user daemon-reload

  if [[ -x /opt/cantina/bin/cantina-server ]]; then
    systemctl --user enable cantina.service
    systemctl --user restart cantina.service
  else
    systemctl --user enable cantina.service
    echo "cantina.service enabled. Push your cross-compiled binary from macOS with:"
    echo "  ./deploy/rpi/deploy.sh ${USER_NAME}@$(hostname).local"
  fi
}

[[ "${RUN_BASE}" == "true" ]] && stage_base
[[ "${RUN_BLUETOOTH}" == "true" && "${RUN_BASE}" != "true" ]] && provision_bluetooth
if [[ "${RUN_AIRPLAY}" == "true" || "${RUN_CANTINA}" == "true" ]]; then
  install_settings
fi
[[ "${RUN_AIRPLAY}" == "true" ]] && stage_airplay
[[ "${RUN_CANTINA}" == "true" ]] && stage_cantina

log "Done"
if [[ "${NEEDS_REBOOT}" == "true" ]]; then
  echo "IMPORTANT: A reboot is recommended to apply boot config, audio group membership, and zram:"
  echo "  sudo reboot"
  # deploy.sh --setup checks this; /run is cleared by the reboot.
  sudo touch /run/cantina-reboot-required
fi
