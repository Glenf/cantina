#!/usr/bin/env bash
# Seam test for deploy.sh (--setup, --release and plain) and setup.sh --bluetooth. Runs on the Mac with
# stubbed ssh, rsync, curl, sleep and build.sh (and sudo, apt-get, systemctl and rfkill for setup.sh):
#   bash deploy/rpi/tests/deploy-setup.test.sh
set -euo pipefail

SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "${WORK}"' EXIT

fail() { echo "FAIL: $*" >&2; exit 1; }

# Fake Pi state lives in ${WORK}/pi: "down" makes ssh fail, "marker" is /run/cantina-reboot-required.
mkdir -p "${WORK}/bin" "${WORK}/pi"
cat > "${WORK}/bin/ssh" <<'EOF'
#!/usr/bin/env bash
echo "ssh $*" >> "${STUB_LOG}"
[[ -e "${STUB_PI}/down" ]] && exit 255
cmd="${*: -1}"
case "${cmd}" in
  "uname -m") cat "${STUB_PI}/arch" 2>/dev/null || echo armv7l ;;
  *"setup.sh --base"*) [[ -e "${STUB_PI}/reboot-needed" ]] && touch "${STUB_PI}/marker"; true ;;
  "test -e /run/cantina-reboot-required") [[ -e "${STUB_PI}/marker-check-fails" ]] && exit 255; [[ -e "${STUB_PI}/marker" ]] ;;
  "sudo reboot") rm -f "${STUB_PI}/marker" "${STUB_PI}/reboot-needed"; exit 255 ;;
  *"is-active"*) [[ -e "${STUB_PI}/service-late" ]] && { rm "${STUB_PI}/service-late"; exit 1; }; [[ ! -e "${STUB_PI}/service-down" ]] ;;
  *) true ;;
esac
EOF
cat > "${WORK}/bin/rsync" <<'EOF'
#!/bin/sh
echo "rsync $*" >> "${STUB_LOG}"
echo "RSYNC_RSH=${RSYNC_RSH}" >> "${STUB_LOG}"
# A release binary is gone after the run, so record its mode and content here.
for arg in "$@"; do
  case "${arg}" in
    /tmp/cantina-ssh.*) [ -n "$(find "${arg}" -perm 0755)" ] && echo "sent 0755 $(cat "${arg}")" >> "${STUB_LOG}" ;;
  esac
done
exit 0
EOF
# Serves ${STUB_RELEASES}/<path below releases/>; like curl -f, a missing file is exit 22. Never the network.
cat > "${WORK}/bin/curl" <<'EOF'
#!/usr/bin/env bash
echo "curl $*" >> "${STUB_LOG}"
url="${*: -1}"
out=""
while [[ $# -gt 0 ]]; do
  [[ "$1" == -o ]] && out="$2"
  shift
done
file="${STUB_RELEASES}/${url#https://github.com/Glenf/cantina/releases/}"
[[ -f "${file}" ]] || exit 22
cat "${file}" > "${out}"
EOF
printf '#!/bin/sh\nexit 0\n' > "${WORK}/bin/sleep"
chmod +x "${WORK}/bin/"*
export PATH="${WORK}/bin:${PATH}" STUB_LOG="${WORK}/log" STUB_PI="${WORK}/pi" STUB_RELEASES="${WORK}/releases"

# A copy of deploy/rpi with a fake build.sh, so site.env lands in the copy.
reset() {
  rm -rf "${WORK}/rpi" "${WORK}/pi/"* "${STUB_LOG}"
  mkdir -p "${WORK}/rpi"
  cp "${SRC}/deploy.sh" "${WORK}/rpi/"
  cat > "${WORK}/rpi/build.sh" <<'EOF'
#!/bin/sh
echo "called build.sh" >> "${STUB_LOG}"
[ -e "${STUB_PI}/build-fails" ] && exit 1
case " $* " in *" --print-bin-path "*) echo /tmp/cantina-server ;; *) echo "build $*" >> "${STUB_LOG}" ;; esac
EOF
  chmod +x "${WORK}/rpi/build.sh"
  : > "${STUB_LOG}"
}
site() { printf '%s\n' "$@" > "${WORK}/rpi/site.env"; }
deploy() { "${WORK}/rpi/deploy.sh" "$@" > "${WORK}/out" 2>&1; }
touched_pi() { grep -qE '^rsync|setup\.sh|reboot|systemctl' "${STUB_LOG}"; }
log_has() { grep -qF -- "$1" "${STUB_LOG}" || fail "log lacks '$1':$(printf '\n'; cat "${STUB_LOG}")"; }
log_lacks() { ! grep -qF -- "$1" "${STUB_LOG}" || fail "log has '$1'"; }

# 1. No TTY and no site.env: fail, name the missing keys, never touch the Pi.
reset
if deploy --setup < /dev/null; then fail "ran without site.env or a terminal"; fi
grep -q 'PI_HOST RECEIVERS DEVICE_NAME' "${WORK}/out" || fail "missing keys not listed: $(cat "${WORK}/out")"
[[ ! -s "${STUB_LOG}" ]] || fail "contacted the Pi: $(cat "${STUB_LOG}")"

# 2. In a terminal: prompt (re-asking an invalid name), write site.env 0600, run the steps in order.
reset
# macOS script(1) forwards stdin EOF as ^D ahead of queued input; keep stdin open (real sleep, not the stub).
# util-linux script(1) takes the command as one -c string; BSD script(1) takes argv.
if script --version > /dev/null 2>&1; then
  pty=(script -qec "$(printf '%q --setup' "${WORK}/rpi/deploy.sh")" /dev/null)
else
  pty=(script -q /dev/null "${WORK}/rpi/deploy.sh" --setup)
fi
{ printf 'pi@den.local\nairplay\nBad"Name\nDen Speaker\n'; /bin/sleep 3; } | "${pty[@]}" > "${WORK}/out" 2>&1 \
  || fail "wizard run failed: $(cat "${WORK}/out")"
[[ -n "$(find "${WORK}/rpi/site.env" -perm 0600)" ]] || fail "site.env mode is not 600"
[[ "$(cat "${WORK}/rpi/site.env")" == $'PI_HOST=pi@den.local\nRECEIVERS=airplay\nDEVICE_NAME=Den Speaker' ]] \
  || fail "site.env: $(cat "${WORK}/rpi/site.env")"
order="$(grep -noE '^build|^rsync .*cantina-deploy|setup\.sh --base|^rsync .*cantina-server|setup\.sh --airplay --cantina' "${STUB_LOG}" | cut -d: -f2- | tr '\n' '|')"
[[ "${order}" == "build|rsync -avz --delete -- ${WORK}/rpi/ pi@den.local:~/cantina-deploy|setup.sh --base|rsync -avz --delay-updates -- /tmp/cantina-server pi@den.local:/opt/cantina/bin/cantina-server|setup.sh --airplay --cantina|" ]] \
  || fail "step order: ${order}"
log_has "shairport-sync.service"
log_lacks "sudo reboot"
grep -q 'http://den.local/' "${WORK}/out" || fail "UI address not printed"

# 3. Complete site.env, no terminal: no prompts; reboot when the marker appears, then continue.
reset
site PI_HOST=cantina@cantina.local RECEIVERS=airplay DEVICE_NAME=Cantina
touch "${WORK}/pi/reboot-needed"
deploy --setup < /dev/null || fail "non-interactive run failed: $(cat "${WORK}/out")"
! grep -q '\]: ' "${WORK}/out" || fail "prompted without a terminal"
log_has "sudo reboot"
[[ "$(grep -A1 'sudo reboot' "${STUB_LOG}" | tail -1)" == *"-O exit"* ]] || fail "shared connection not closed after the reboot"
log_has "setup.sh --airplay --cantina"
log_has "shairport-sync.service"

# 4. Each bad input stops the run before the Pi is touched.
for case in name receivers build down; do
  reset
  site PI_HOST=cantina@cantina.local RECEIVERS=airplay DEVICE_NAME=Cantina
  case "${case}" in
    name) site PI_HOST=cantina@cantina.local RECEIVERS=airplay 'DEVICE_NAME=a|b' ;;
    receivers) site PI_HOST=cantina@cantina.local RECEIVERS=sonos DEVICE_NAME=Cantina ;;
    build) touch "${WORK}/pi/build-fails" ;;
    down) touch "${WORK}/pi/down" ;;
  esac
  if deploy --setup < /dev/null; then fail "${case}: run succeeded"; fi
  ! touched_pi || fail "${case}: touched the Pi: $(cat "${STUB_LOG}")"
done

# 5. A required service that is not active fails the run.
reset
site PI_HOST=cantina@cantina.local RECEIVERS=airplay DEVICE_NAME=Cantina
touch "${WORK}/pi/service-down"
if deploy --setup < /dev/null; then fail "passed with an inactive service"; fi

# 5b. A service that comes up a few seconds late (shairport-sync before nqptp) passes.
reset
site PI_HOST=cantina@cantina.local RECEIVERS=airplay DEVICE_NAME=Cantina
touch "${WORK}/pi/service-late"
deploy --setup < /dev/null || fail "failed on a late service: $(cat "${WORK}/out")"

# 6. A failed reboot check (ssh exit 255) stops the run instead of skipping the reboot.
reset
site PI_HOST=cantina@cantina.local RECEIVERS=airplay DEVICE_NAME=Cantina
touch "${WORK}/pi/reboot-needed" "${WORK}/pi/marker-check-fails"
if deploy --setup < /dev/null; then fail "passed when the reboot check could not connect"; fi
grep -q 'Cannot check' "${WORK}/out" || fail "no reboot-check error: $(cat "${WORK}/out")"
log_lacks "cantina-server"
log_lacks "sudo reboot"

# 7. Every ssh and rsync shares one connection, so the agent signs once.
reset
site PI_HOST=cantina@cantina.local RECEIVERS=airplay DEVICE_NAME=Cantina
deploy --setup < /dev/null || fail "setup run failed: $(cat "${WORK}/out")"
! grep -E '^ssh |^RSYNC_RSH=' "${STUB_LOG}" | grep -v 'ControlPath=/tmp/cantina-ssh\.' \
  || fail "a call without the shared connection"
mux="$(grep -om1 'ControlPath=[^ ]*' "${STUB_LOG}")"
[[ -n "${mux}" && ! -e "$(dirname "${mux#ControlPath=}")" ]] || fail "socket directory '${mux}' left behind"

# 8. Plain deploy: host from site.env, CLI host wins, no setup stages.
reset
site PI_HOST=pi@kitchen.local RECEIVERS=airplay DEVICE_NAME=Kitchen
deploy < /dev/null || fail "plain deploy failed: $(cat "${WORK}/out")"
log_has "pi@kitchen.local:/opt/cantina/bin/cantina-server"
log_lacks "setup.sh --base"
log_lacks "rsync -avz --delete"
: > "${STUB_LOG}"
deploy pi@other.local < /dev/null || fail "plain deploy with host failed"
log_has "pi@other.local:/opt/cantina/bin/cantina-server"

# 9. --release: a fake release directory, laid out like the GitHub download URLs.
release() {
  local dir="${STUB_RELEASES}/$1" arch
  mkdir -p "${dir}"
  for arch in armv7 arm64; do
    printf '%s %s' "$1" "${arch}" > "${dir}/cantina-server-${arch}"
  done
  (cd "${dir}" && { shasum -a 256 cantina-server-* 2>/dev/null || sha256sum cantina-server-*; } > SHA256SUMS)
}
releases_reset() {
  reset
  site PI_HOST=cantina@cantina.local RECEIVERS=airplay DEVICE_NAME=Cantina
  rm -rf "${STUB_RELEASES}"
  release latest/download
  release download/v1.2.3
}
RELEASES=https://github.com/Glenf/cantina/releases

# 9a. Latest, plain deploy, host after --release: the armv7 asset lands executable, nothing is built.
releases_reset
deploy --release pi@other.local < /dev/null || fail "--release failed: $(cat "${WORK}/out")"
log_has "${RELEASES}/latest/download/SHA256SUMS"
log_has "${RELEASES}/latest/download/cantina-server-armv7"
log_has "pi@other.local:/opt/cantina/bin/cantina-server"
log_has "sent 0755 latest/download armv7"
log_has "systemctl --user restart cantina.service"
log_lacks "called build.sh"
log_lacks "setup.sh --base"
! grep '^curl ' "${STUB_LOG}" | grep -vE -- '--proto =https -fsSL --connect-timeout [0-9]+ --speed-limit [0-9]+ --speed-time [0-9]+' \
  || fail "a curl call without the HTTPS, failure or timeout options"
sent="$(grep -om1 '/tmp/cantina-ssh\.[^ ]*/cantina-server-armv7' "${STUB_LOG}")"
[[ -n "${sent}" && ! -e "$(dirname "${sent}")" ]] || fail "download directory of '${sent}' left behind"
log_has "-O exit"

# 9b. Named version with --setup on arm64: download and check first, then the usual setup order.
releases_reset
echo aarch64 > "${WORK}/pi/arch"
deploy --setup --release v1.2.3 < /dev/null || fail "--setup --release failed: $(cat "${WORK}/out")"
order="$(grep -oE '^curl|releases/.*|^rsync .*cantina-deploy|setup\.sh --base|^sent .*|setup\.sh --airplay --cantina' "${STUB_LOG}" | tr '\n' '|')"
[[ "${order}" == "curl|releases/download/v1.2.3/SHA256SUMS|curl|releases/download/v1.2.3/cantina-server-arm64|rsync -avz --delete -- ${WORK}/rpi/ cantina@cantina.local:~/cantina-deploy|setup.sh --base|sent 0755 download/v1.2.3 arm64|setup.sh --airplay --cantina|" ]] \
  || fail "release step order: ${order}"
log_lacks "called build.sh"

# 9c. "latest" can be spelled out and is not the host; --target picks the asset.
releases_reset
deploy --release latest --target arm64 < /dev/null || fail "--release --target failed: $(cat "${WORK}/out")"
log_has "sent 0755 latest/download arm64"
log_has "cantina@cantina.local:/opt/cantina/bin/cantina-server"

# An IP address after --release is still the host.
releases_reset
deploy --release 192.168.1.20 < /dev/null || fail "--release with an IP host failed: $(cat "${WORK}/out")"
log_has "192.168.1.20:/opt/cantina/bin/cantina-server"

# 9d. A bad release stops the run with its own error before the Pi is touched, and leaves no files behind.
for mode in plain setup; do
  for case in mismatch no-entry no-binary no-sums; do
    releases_reset
    dir="${STUB_RELEASES}/latest/download"
    case "${case}" in
      mismatch) echo tampered >> "${dir}/cantina-server-armv7"; error='Checksum mismatch for cantina-server-armv7' ;;
      no-entry)
        # The right hash under a longer name must not count.
        sed 's/-armv7$/-armv7.old/' "${dir}/SHA256SUMS" > "${dir}/sums" && mv "${dir}/sums" "${dir}/SHA256SUMS"
        error='SHA256SUMS has no entry for cantina-server-armv7' ;;
      no-binary) rm "${dir}/cantina-server-armv7"; error='Download failed: .*/cantina-server-armv7' ;;
      no-sums) rm "${dir}/SHA256SUMS"; error='Download failed: .*/SHA256SUMS' ;;
    esac
    args=(--release)
    [[ "${mode}" == plain ]] || args=(--setup --release)
    if deploy "${args[@]}" < /dev/null; then fail "${mode} ${case}: run succeeded"; fi
    ! touched_pi || fail "${mode} ${case}: touched the Pi: $(cat "${STUB_LOG}")"
    grep -q "${error}" "${WORK}/out" || fail "${mode} ${case}: wrong error: $(cat "${WORK}/out")"
    log_lacks "called build.sh"
    tmp="$(grep -om1 '/tmp/cantina-ssh\.[^/ ]*' "${STUB_LOG}")"
    [[ -n "${tmp}" && ! -e "${tmp}" ]] || fail "${mode} ${case}: '${tmp}' left behind"
  done
done

# 9e. Build-only options, an unknown target and a mistyped version are errors before any connection.
for args in "--release --skip-frontend" "--glibc 2.36 --release v1.2.3" "--release --target all" "--release 1.2.3" "--release v1.2" "--release v1.2.3-rc1"; do
  releases_reset
  # shellcheck disable=SC2086 # a list of single-word options
  if deploy ${args} < /dev/null; then fail "'${args}' was accepted"; fi
  [[ ! -s "${STUB_LOG}" ]] || fail "'${args}' got past the option check: $(cat "${STUB_LOG}")"
done

# 7. setup.sh --bluetooth: a copy whose /etc/bluetooth points into ${WORK}; sudo runs its command
#    unprivileged, apt-get, systemctl and rfkill only log.
for stub in apt-get systemctl rfkill; do
  # shellcheck disable=SC2016 # expanded by the stub at run time
  printf '#!/bin/sh\necho "%s $*" >> "${STUB_LOG}"\n' "${stub}" > "${WORK}/bin/${stub}"
done
# shellcheck disable=SC2016 # expanded by the stub at run time
printf '#!/bin/sh\necho "sudo $*" >> "${STUB_LOG}"\nexec "$@"\n' > "${WORK}/bin/sudo"
# setup.sh refuses anything but a Pi's architecture; CI runs on x86_64.
# shellcheck disable=SC2016 # expanded by the stub at run time
printf '#!/bin/sh\n[ "$1" = -m ] && { echo aarch64; exit 0; }\nexec /usr/bin/uname "$@"\n' > "${WORK}/bin/uname"
chmod +x "${WORK}/bin/"*
CONF="${WORK}/etc/bluetooth/main.conf"
bt_setup() {
  rm -rf "${WORK:?}/rpi" "${WORK:?}/home"
  mkdir -p "${WORK}/rpi" "${WORK}/home"
  cp -R "${SRC}/templates" "${WORK}/rpi/"
  sed "s|/etc/bluetooth/|${WORK}/etc/bluetooth/|g" "${SRC}/setup.sh" > "${WORK}/rpi/setup.sh"
  : > "${STUB_LOG}"
  HOME="${WORK}/home" bash "${WORK}/rpi/setup.sh" --bluetooth > "${WORK}/out" 2>&1
}
# Order of two logged steps, by first line number.
before() {
  local a b
  a="$(grep -nF -- "$1" "${STUB_LOG}" | head -1 | cut -d: -f1)" || true
  b="$(grep -nF -- "$2" "${STUB_LOG}" | head -1 | cut -d: -f1)" || true
  [[ -n "${a}" && -n "${b}" && "${a}" -lt "${b}" ]] || fail "'$1' not before '$2':$(printf '\n'; cat "${STUB_LOG}")"
}

# 7a. Stock main.conf: AutoEnable=false is in effect before the unblock; package, fragment and mask land.
mkdir -p "${WORK}/etc/bluetooth"
printf '[Policy]\n# AutoEnable defines option to enable all controllers when they are found.\n#AutoEnable=true\n\n[AdvMon]\n' > "${CONF}"
bt_setup || fail "--bluetooth failed: $(cat "${WORK}/out")"
[[ "$(grep -x 'AutoEnable=.*' "${CONF}")" == AutoEnable=false ]] || fail "main.conf: $(cat "${CONF}")"
grep -q '^# AutoEnable defines' "${CONF}" || fail "comment line rewritten"
grep -qx '#AutoEnable=true' "${CONF}.orig" || fail "pristine main.conf not kept"
log_has "apt-get install -y --no-install-recommends bluez rfkill libspa-0.2-bluetooth"
# bluetoothd powers the controller on any unblock it sees, so it is stopped around the unblock.
before "sudo sed" "systemctl stop bluetooth.service"
before "systemctl stop bluetooth.service" "rfkill unblock bluetooth"
before "rfkill unblock bluetooth" "systemctl start bluetooth.service"
log_has "systemctl --user try-restart wireplumber.service"
cmp -s "${SRC}/templates/wireplumber-51-bluetooth.conf" \
  "${WORK}/home/.config/wireplumber/wireplumber.conf.d/51-bluetooth.conf" || fail "WirePlumber fragment not installed"
[[ "$(readlink "${WORK}/home/.config/systemd/user/mpris-proxy.service")" == /dev/null ]] || fail "mpris-proxy not masked"

# 7b. A re-run leaves main.conf and its pristine copy alone.
cp "${CONF}" "${WORK}/main.conf.after"
bt_setup || fail "--bluetooth re-run failed: $(cat "${WORK}/out")"
cmp -s "${CONF}" "${WORK}/main.conf.after" || fail "re-run changed main.conf"
log_lacks "sudo sed"
grep -qx '#AutoEnable=true' "${CONF}.orig" || fail "re-run overwrote the pristine main.conf"

# 7c. A main.conf with no AutoEnable line stops before the unblock.
printf '[Policy]\n' > "${CONF}"
if bt_setup; then fail "--bluetooth passed without an AutoEnable line"; fi
log_lacks "rfkill unblock"

echo PASS
