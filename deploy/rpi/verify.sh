#!/usr/bin/env bash
set -euo pipefail

# Real-hardware verification & receiver discovery script for Raspberry Pi.

USER_UID="$(id -u)"
USER_NAME="$(id -un)"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/${USER_UID}}"
export DBUS_SESSION_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-unix:path=${XDG_RUNTIME_DIR}/bus}"

section() {
  printf '\n==================== %s ====================\n' "$*"
}

section "System & Hardware"
uname -a
grep -E '^(PRETTY_NAME|VERSION_CODENAME)=' /etc/os-release || true
id
loginctl show-user "${USER_NAME}" -p Linger || true

section "System Services"
for svc in avahi-daemon nqptp; do
  printf '%-20s %s\n' "${svc}" "$(systemctl is-active "${svc}" 2>/dev/null || echo inactive)"
done

section "User Services (systemd --user)"
for svc in pipewire pipewire-pulse wireplumber shairport-sync cantina; do
  printf '%-20s %s\n' "${svc}" "$(systemctl --user is-active "${svc}" 2>/dev/null || echo inactive)"
done
echo "Failed user units:"
systemctl --user --failed --no-pager || true

section "PipeWire & Master Volume (wpctl)"
aplay -l 2>/dev/null || true
wpctl status || true
echo "Default sink volume:"
wpctl get-volume @DEFAULT_AUDIO_SINK@ || true

section "D-Bus & MPRIS (Session Bus)"
busctl --user list --no-pager | grep -iE 'shairport|mpris' || echo "(no matching session bus names active)"
playerctl -l 2>/dev/null || echo "(playerctl: no active MPRIS players)"
if [[ -d "${XDG_RUNTIME_DIR}/shairport-sync/coverart" ]]; then
  echo "AirPlay cover art cache:"
  ls -la "${XDG_RUNTIME_DIR}/shairport-sync/coverart"
fi

section "Cantina Ports (TCP 80/3000)"
ss -tulpn | grep -E ':(80|3000)\b' || echo "(no expected ports listening)"

section "mDNS Advertisement (2s snapshot)"
timeout 2 avahi-browse -rt _airplay._tcp 2>/dev/null || true

section "Memory & Swap (1 GB RAM Budget Check)"
free -h
echo "Top RSS processes:"
ps -eo comm,pid,rss --sort=-rss | head -n 15
