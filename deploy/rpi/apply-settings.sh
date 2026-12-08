#!/usr/bin/env bash
set -euo pipefail

# Installed as /opt/cantina/bin/cantina-apply-settings. The only writer of /etc/cantina:
# renders it from /opt/cantina/templates and the Pi-owned /var/lib/cantina/settings.env,
# then restarts each running service whose config changed.

SETTINGS=/var/lib/cantina/settings.env
TEMPLATES=/opt/cantina/templates
RUNTIME_DIR="/run/user/$(id -u)"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-${RUNTIME_DIR}}"
export DBUS_SESSION_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-unix:path=${XDG_RUNTIME_DIR}/bus}"

# KEY=value lines, last one wins; never sourced, so a value cannot run code.
name=""
while IFS= read -r line || [[ -n "${line}" ]]; do
  if [[ "${line}" == DEVICE_NAME=* ]]; then
    name="${line#DEVICE_NAME=}"
  fi
done < "${SETTINGS}"
name="${name:-Cantina}"

# Also keeps the name safe inside sed replacements and quoted config values.
name_pattern='^[A-Za-z0-9 ._-]{1,50}$'
if [[ ! "${name}" =~ ${name_pattern} ]]; then
  echo "ERROR: DEVICE_NAME '${name}' in ${SETTINGS} is invalid: use 1-50 letters, digits, spaces, '.', '_' or '-'." >&2
  exit 1
fi

render() {
  local template="$1" dest="$2" mode="$3" unit="$4" tmp
  tmp="$(mktemp)"
  sed -e "s|__DEVICE_NAME__|${name}|g" \
    -e "s|__COVER_ART_DIR__|${RUNTIME_DIR}/shairport-sync/coverart|g" \
    "${TEMPLATES}/${template}" > "${tmp}"
  if cmp -s "${tmp}" "${dest}"; then
    rm -f "${tmp}"
    chmod "${mode}" "${dest}"
    return 0
  fi
  if [[ -f "${dest}" && ! -e "${dest}.bak" ]]; then
    install -m 0600 "${dest}" "${dest}.bak"
    echo "Saved previous ${dest} as ${dest}.bak"
  fi
  install -m "${mode}" "${tmp}" "${dest}"
  rm -f "${tmp}"
  echo "Wrote ${dest}"
  if systemctl --user is-active --quiet "${unit}"; then
    systemctl --user restart "${unit}"
  fi
}

render shairport-sync.conf /etc/cantina/shairport-sync.conf 0644 shairport-sync.service
render cantina.env /etc/cantina/cantina.env 0600 cantina.service
