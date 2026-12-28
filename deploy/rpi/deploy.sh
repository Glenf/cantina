#!/usr/bin/env bash
set -euo pipefail

# Deploy Cantina to a Raspberry Pi (auto-detects armv7 vs aarch64): cross-compile it on macOS, or
# with --release download a published binary, which needs no build tools.
# Runs under macOS /bin/bash 3.2: no bash 4 features.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SITE_ENV="${SCRIPT_DIR}/site.env"

DEFAULT_HOST="cantina@cantina.local"
DEFAULT_RECEIVERS="airplay"
DEFAULT_NAME="Cantina"
RELEASES_URL="https://github.com/Glenf/cantina/releases"
VERSION_PATTERN='^(latest|v[0-9]+\.[0-9]+\.[0-9]+)$'
VERSION_TYPO_PATTERN='^v?[0-9]+(\.[0-9]+){0,2}([-+].*)?$' # would otherwise be read as the host; an IP has four parts
REBOOT_MARKER=/run/cantina-reboot-required
SSH_WAIT_SECONDS=600
REBOOT_WAIT_SECONDS=180
SERVICE_WAIT_SECONDS=30

HOST_ARG=""
TARGET_OVERRIDE=""
GLIBC_OVERRIDE=""
SYNC_DEPLOY_ONLY=false
SKIP_FRONTEND=false
SETUP=false
RELEASE=""

usage() {
  cat <<EOF
Usage: $(basename "$0") [OPTIONS] [user@host]

Build the SvelteKit 3 SPA + cross-compiled Rust binary on macOS and deploy to Raspberry Pi,
or deploy a published release with --release.
Host: the argument, else PI_HOST in deploy/rpi/site.env, else ${DEFAULT_HOST}.

Options:
  --setup               Set up the Pi end to end: ask for missing site.env values (in a terminal),
                        build, sync scripts, run setup.sh, reboot if needed, deploy, check services
  --release [vX.Y.Z]    Download a GitHub Release binary (default: the latest) instead of building;
                        works with --setup, not with --glibc or --skip-frontend
  --target armv7|arm64  Override remote architecture auto-detection
  --glibc <version>     Override glibc floor version passed to build.sh
  --sync-scripts        Only sync deploy/rpi/ scripts & templates to ~/cantina-deploy on the Pi
  --skip-frontend       Skip 'pnpm --dir frontend build' (reuse existing frontend/build)
  -h, --help            Show this help
EOF
}

require_option_value() {
  local flag="$1"
  if [[ $# -lt 2 || -z "$2" || "$2" == -* ]]; then
    echo "ERROR: Option '${flag}' requires a value." >&2
    usage >&2
    exit 1
  fi
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --setup)
      SETUP=true
      shift
      ;;
    --release)
      RELEASE="latest"
      if [[ "${2:-}" =~ ${VERSION_PATTERN} ]]; then
        RELEASE="$2"
        shift
      elif [[ "${2:-}" =~ ${VERSION_TYPO_PATTERN} ]]; then
        echo "ERROR: Invalid release '$2' (expected vX.Y.Z or latest)" >&2
        exit 1
      fi
      shift
      ;;
    --target)
      require_option_value "$@"
      TARGET_OVERRIDE="$2"
      shift 2
      ;;
    --glibc)
      require_option_value "$@"
      GLIBC_OVERRIDE="$2"
      shift 2
      ;;
    --sync-scripts)
      SYNC_DEPLOY_ONLY=true
      shift
      ;;
    --skip-frontend)
      SKIP_FRONTEND=true
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    -*)
      echo "ERROR: Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
    *)
      HOST_ARG="$1"
      shift
      ;;
  esac
done

if [[ -n "${RELEASE}" ]] && [[ -n "${GLIBC_OVERRIDE}" || "${SKIP_FRONTEND}" == "true" ]]; then
  echo "ERROR: --release installs a ready binary; --glibc and --skip-frontend only apply to a build." >&2
  exit 1
fi
case "${TARGET_OVERRIDE}" in
  ""|armv7|arm64) ;;
  *)
    echo "ERROR: Invalid --target '${TARGET_OVERRIDE}' (expected armv7 or arm64)" >&2
    exit 1
    ;;
esac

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

valid_host() { [[ "$1" =~ ^([A-Za-z0-9._-]+@)?[A-Za-z0-9.-]+$ ]]; }
# Same rule as cantina-apply-settings on the Pi.
NAME_PATTERN='^[A-Za-z0-9 ._-]{1,50}$'
valid_name() { [[ "$1" =~ ${NAME_PATTERN} ]]; }
valid_receivers() {
  local receiver
  [[ -n "$1" ]] || return 1
  for receiver in $1; do
    case "${receiver}" in
      airplay) ;;
      *) return 1 ;;
    esac
  done
}

# Asks until the answer passes the check; an empty answer takes the default.
prompt_value() {
  local label="$1" default="$2" check="$3" answer
  while true; do
    if ! read -r -p "${label} [${default}]: " answer; then
      echo "Aborted: no answer for '${label}'." >&2
      exit 1
    fi
    answer="${answer:-${default}}"
    if "${check}" "${answer}"; then
      printf '%s' "${answer}"
      return 0
    fi
    echo "Invalid value: ${answer}" >&2
  done
}

PI_HOST="${HOST_ARG:-$(site_env_value PI_HOST)}"
RECEIVERS="$(site_env_value RECEIVERS)"
DEVICE_NAME="$(site_env_value DEVICE_NAME)"

if [[ "${SETUP}" == "true" ]]; then
  missing=""
  [[ -n "${PI_HOST}" ]] || missing="${missing} PI_HOST"
  [[ -n "${RECEIVERS}" ]] || missing="${missing} RECEIVERS"
  [[ -n "${DEVICE_NAME}" ]] || missing="${missing} DEVICE_NAME"
  if [[ -n "${missing}" ]]; then
    if [[ ! -t 0 ]]; then
      echo "ERROR: ${SITE_ENV} lacks:${missing}. Run in a terminal to be asked, or add them (see site.env.example)." >&2
      exit 1
    fi
    echo "==> Cantina setup: tokens and service URLs are entered later in the web UI."
    [[ -n "${PI_HOST}" ]] || PI_HOST="$(prompt_value "Pi host (user@host)" "${DEFAULT_HOST}" valid_host)"
    [[ -n "${RECEIVERS}" ]] || RECEIVERS="$(prompt_value "Receivers (airplay)" "${DEFAULT_RECEIVERS}" valid_receivers)"
    [[ -n "${DEVICE_NAME}" ]] || DEVICE_NAME="$(prompt_value "Device name (first setup only; later in the web UI)" "${DEFAULT_NAME}" valid_name)"
    (umask 077 && printf 'PI_HOST=%s\nRECEIVERS=%s\nDEVICE_NAME=%s\n' "${PI_HOST}" "${RECEIVERS}" "${DEVICE_NAME}" > "${SITE_ENV}")
    echo "Saved ${SITE_ENV}"
  fi
  if ! valid_receivers "${RECEIVERS}"; then
    echo "ERROR: RECEIVERS '${RECEIVERS}' in ${SITE_ENV}: use airplay." >&2
    exit 1
  fi
  if ! valid_name "${DEVICE_NAME}"; then
    echo "ERROR: DEVICE_NAME '${DEVICE_NAME}' in ${SITE_ENV}: use 1-50 letters, digits, spaces, '.', '_' or '-'." >&2
    exit 1
  fi
fi

PI_HOST="${PI_HOST:-${DEFAULT_HOST}}"
if ! valid_host "${PI_HOST}"; then
  echo "ERROR: Invalid host '${PI_HOST}' (expected [user@]hostname)" >&2
  exit 1
fi

# Every ssh and rsync below shares one connection, so the SSH agent signs once (and once more
# after the reboot) instead of per call; a locked or slow agent cannot fail a later step.
# ControlPersist outlasts the local build between the first ssh and the sync; the exit trap ends it.
# No ServerAlive: a long build on a busy Pi can stall replies, and keepalives would drop the session.
MUX_DIR="$(mktemp -d /tmp/cantina-ssh.XXXXXX)" # short path: socket paths max out near 104 bytes
# --release also downloads into MUX_DIR, so the exit trap removes that too.
SSH_MUX="-o ControlMaster=auto -o ControlPath=${MUX_DIR}/sock -o ControlPersist=15m"
close_mux() { command ssh -o "ControlPath=${MUX_DIR}/sock" -O exit -- "${PI_HOST}" 2>/dev/null || true; }
trap 'close_mux; rm -rf "${MUX_DIR}"' EXIT
# shellcheck disable=SC2086 # SSH_MUX is a list of single-word options
ssh() { command ssh ${SSH_MUX} "$@"; }
export RSYNC_RSH="ssh ${SSH_MUX}"

sync_scripts() {
  echo "==> Syncing deploy/rpi/ to ${PI_HOST}:~/cantina-deploy/"
  rsync -avz --delete -- "${SCRIPT_DIR}/" "${PI_HOST}:~/cantina-deploy/"
}

if [[ "${SYNC_DEPLOY_ONLY}" == "true" ]]; then
  sync_scripts
  echo "Synced. Run on Pi: ssh ${PI_HOST} '~/cantina-deploy/setup.sh --base'"
  exit 0
fi

ssh_ok() { ssh -o BatchMode=yes -o ConnectTimeout=10 -- "${PI_HOST}" "$@" >/dev/null 2>&1; }

# Waits up to $1 seconds for "ssh_ok <command>" to succeed.
wait_for() {
  local seconds="$1" waited=0
  shift
  until ssh_ok "$@"; do
    if [[ "${waited}" -ge "${seconds}" ]]; then
      return 1
    fi
    sleep 5
    waited=$((waited + 5))
  done
}

# Runs setup.sh on the Pi; a terminal is passed through when there is one, for sudo or apt prompts.
remote_setup() {
  local tty_flag="-T"
  [[ -t 0 ]] && tty_flag="-t"
  ssh "${tty_flag}" -- "${PI_HOST}" "cantina-deploy/setup.sh $*"
}

if [[ "${SETUP}" == "true" ]] && ! ssh_ok true; then
  cat <<EOF
==> Cannot reach ${PI_HOST} over SSH with a key yet.
    Flash Raspberry Pi OS Lite with Raspberry Pi Imager and, in its OS customisation, set:
      - hostname and username matching ${PI_HOST}
      - SSH enabled with public-key authentication (your ~/.ssh/*.pub)
      - Wi-Fi or Ethernet, locale and timezone
EOF
  if [[ ! -t 0 ]]; then
    echo "ERROR: ${PI_HOST} is unreachable." >&2
    exit 1
  fi
  echo "    Waiting up to $((SSH_WAIT_SECONDS / 60)) minutes for ${PI_HOST} to boot (Ctrl-C to stop)..."
  if ! wait_for "${SSH_WAIT_SECONDS}" true; then
    echo "ERROR: ${PI_HOST} did not answer over SSH." >&2
    exit 1
  fi
fi

if [[ -n "${TARGET_OVERRIDE}" ]]; then
  REMOTE_ARCH="${TARGET_OVERRIDE}"
else
  echo "==> Detecting architecture on ${PI_HOST}..."
  REMOTE_RAW="$(ssh -- "${PI_HOST}" 'uname -m')"
  case "${REMOTE_RAW}" in
    armv7l|armv7*) REMOTE_ARCH="armv7" ;;
    aarch64|arm64) REMOTE_ARCH="arm64" ;;
    *)
      echo "ERROR: Unsupported remote architecture: ${REMOTE_RAW}" >&2
      exit 1
      ;;
  esac
fi

# Downloads one release asset into MUX_DIR. --proto covers redirects too, so they stay on HTTPS.
download_asset() {
  local url="${RELEASES_URL}/download/${RELEASE}/$1"
  [[ "${RELEASE}" != "latest" ]] || url="${RELEASES_URL}/latest/download/$1"
  echo "==> Downloading ${url}"
  if ! curl --proto '=https' -fsSL --connect-timeout 20 --speed-limit 1000 --speed-time 30 \
    -o "${MUX_DIR}/$1" "${url}"; then
    echo "ERROR: Download failed: ${url}. Nothing on ${PI_HOST} was changed." >&2
    exit 1
  fi
}

# macOS has shasum; a minimal Linux may only have sha256sum.
sha256() {
  if command -v shasum >/dev/null 2>&1; then shasum -a 256; else sha256sum; fi < "$1" | cut -d ' ' -f 1
}

# Sets BIN_LOCAL to a downloaded, checked binary. SHA256SUMS comes from the same release, so this
# catches a corrupt or mixed-up download, not a compromised release.
fetch_release() {
  local asset="cantina-server-${REMOTE_ARCH}" expected actual
  download_asset SHA256SUMS
  download_asset "${asset}"
  expected="$(awk -v name="${asset}" '$2 == name || $2 == "*" name { print $1 }' "${MUX_DIR}/SHA256SUMS")"
  if [[ -z "${expected}" ]]; then
    echo "ERROR: SHA256SUMS has no entry for ${asset}. Nothing on ${PI_HOST} was changed." >&2
    exit 1
  fi
  actual="$(sha256 "${MUX_DIR}/${asset}")"
  if [[ "${actual}" != "${expected}" ]]; then
    echo "ERROR: Checksum mismatch for ${asset}: expected ${expected}, got ${actual}. Nothing on ${PI_HOST} was changed." >&2
    exit 1
  fi
  BIN_LOCAL="${MUX_DIR}/${asset}"
  chmod 755 "${BIN_LOCAL}" # rsync -a keeps the mode, and curl does not set the executable bit
}

if [[ -n "${RELEASE}" ]]; then
  fetch_release
else
  build_args=(--target "${REMOTE_ARCH}")
  if [[ -n "${GLIBC_OVERRIDE}" ]]; then
    build_args+=(--glibc "${GLIBC_OVERRIDE}")
  fi
  if [[ "${SKIP_FRONTEND}" == "true" ]]; then
    build_args+=(--skip-frontend)
  fi

  BIN_LOCAL="$("${SCRIPT_DIR}/build.sh" --target "${REMOTE_ARCH}" --print-bin-path)"
  "${SCRIPT_DIR}/build.sh" "${build_args[@]}"
fi

if [[ "${SETUP}" == "true" ]]; then
  sync_scripts
  echo "==> Running base setup on ${PI_HOST}"
  remote_setup --base
  marker=0
  ssh_ok "test -e ${REBOOT_MARKER}" || marker=$?
  if [[ "${marker}" -ne 0 && "${marker}" -ne 1 ]]; then
    # ssh exits 255 when it cannot connect; only test's 1 means "no reboot needed".
    echo "ERROR: Cannot check ${PI_HOST} for a required reboot (ssh exit ${marker}); run --setup again." >&2
    exit 1
  fi
  if [[ "${marker}" -eq 0 ]]; then
    echo "==> Rebooting ${PI_HOST}"
    ssh -- "${PI_HOST}" "sudo reboot" || true
    close_mux # the reboot kills the shared connection; the next call opens a fresh one
    # The marker lives in /run, so its absence means the Pi has rebooted.
    if ! wait_for "${REBOOT_WAIT_SECONDS}" "test ! -e ${REBOOT_MARKER}"; then
      echo "ERROR: ${PI_HOST} did not come back within ${REBOOT_WAIT_SECONDS}s; run --setup again once it is up." >&2
      exit 1
    fi
  fi
fi

echo "==> Deploying ${BIN_LOCAL} -> ${PI_HOST}:/opt/cantina/bin/cantina-server"
rsync -avz --delay-updates -- "${BIN_LOCAL}" "${PI_HOST}:/opt/cantina/bin/cantina-server"

if [[ "${SETUP}" == "true" ]]; then
  stages=""
  user_units="pipewire.service wireplumber.service cantina.service"
  system_units=""
  for receiver in ${RECEIVERS}; do
    stages="${stages} --${receiver}"
    case "${receiver}" in
      airplay)
        user_units="${user_units} shairport-sync.service"
        system_units="nqptp.service"
        ;;
    esac
  done
  echo "==> Running receiver and Cantina setup on ${PI_HOST}"
  # shellcheck disable=SC2086 # stage flags are single words
  remote_setup ${stages} --cantina

  echo "==> Checking services on ${PI_HOST}"
  check_services="
    export XDG_RUNTIME_DIR=/run/user/\$(id -u)
    failed=''
    for unit in ${user_units}; do systemctl --user is-active --quiet \$unit || failed=\"\$failed \$unit\"; done
    for unit in ${system_units}; do systemctl is-active --quiet \$unit || failed=\"\$failed \$unit\"; done
    if [ -n \"\$failed\" ]; then echo \"Not active:\$failed\" >&2; exit 1; fi
  "
  # A fresh shairport-sync can exit once before nqptp is ready; systemd restarts it within seconds.
  if ! wait_for "${SERVICE_WAIT_SECONDS}" "${check_services}"; then
    ssh -- "${PI_HOST}" "${check_services}" || true
    echo "ERROR: Setup finished, but some services are not active (see above)." >&2
    exit 1
  fi

  echo "==> Done. Open http://${PI_HOST#*@}/"
  exit 0
fi

echo "==> Restarting cantina.service on ${PI_HOST}"
ssh -- "${PI_HOST}" '
  set -eu
  export XDG_RUNTIME_DIR="/run/user/$(id -u)"
  export DBUS_SESSION_BUS_ADDRESS="unix:path=${XDG_RUNTIME_DIR}/bus"
  if systemctl --user list-unit-files cantina.service >/dev/null 2>&1; then
    systemctl --user restart cantina.service
    systemctl --user --no-pager -l -n 10 status cantina.service
    systemctl --user is-active --quiet cantina.service
  else
    echo "NOTE: cantina.service is not installed yet; run ~/cantina-deploy/setup.sh --cantina on the Pi."
  fi
'
