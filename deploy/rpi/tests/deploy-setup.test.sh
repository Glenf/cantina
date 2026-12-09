#!/usr/bin/env bash
# Seam test for deploy.sh (--setup and plain) and setup.sh --bluetooth. Runs on the Mac with stubbed
# ssh, rsync, sleep and build.sh (and sudo, apt-get, systemctl and rfkill for setup.sh):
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
  "uname -m") echo armv7l ;;
  *"setup.sh --base"*) [[ -e "${STUB_PI}/reboot-needed" ]] && touch "${STUB_PI}/marker"; true ;;
  "test -e /run/cantina-reboot-required") [[ -e "${STUB_PI}/marker-check-fails" ]] && exit 255; [[ -e "${STUB_PI}/marker" ]] ;;
  "sudo reboot") rm -f "${STUB_PI}/marker" "${STUB_PI}/reboot-needed"; exit 255 ;;
  *"is-active"*) [[ -e "${STUB_PI}/service-late" ]] && { rm "${STUB_PI}/service-late"; exit 1; }; [[ ! -e "${STUB_PI}/service-down" ]] ;;
  *) true ;;
esac
EOF
# shellcheck disable=SC2016 # expanded by the stub at run time
printf '#!/bin/sh\necho "rsync $*" >> "${STUB_LOG}"\necho "RSYNC_RSH=${RSYNC_RSH}" >> "${STUB_LOG}"\n' > "${WORK}/bin/rsync"
printf '#!/bin/sh\nexit 0\n' > "${WORK}/bin/sleep"
chmod +x "${WORK}/bin/"*
export PATH="${WORK}/bin:${PATH}" STUB_LOG="${WORK}/log" STUB_PI="${WORK}/pi"

# A copy of deploy/rpi with a fake build.sh, so site.env lands in the copy.
reset() {
  rm -rf "${WORK}/rpi" "${WORK}/pi/"* "${STUB_LOG}"
  mkdir -p "${WORK}/rpi"
  cp "${SRC}/deploy.sh" "${WORK}/rpi/"
  cat > "${WORK}/rpi/build.sh" <<'EOF'
#!/bin/sh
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
