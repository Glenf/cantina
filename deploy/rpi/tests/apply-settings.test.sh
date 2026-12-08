#!/usr/bin/env bash
# Seam test for cantina-apply-settings. Runs as root in a throwaway container, using the real paths:
#   docker run --rm -v "$PWD/deploy/rpi:/src:ro" debian:trixie-slim bash /src/tests/apply-settings.test.sh
set -euo pipefail

[[ -f /.dockerenv ]] || { echo "Run this inside a throwaway container (see header)." >&2; exit 1; }

install -d /opt/cantina/bin /opt/cantina/templates /etc/cantina /var/lib/cantina
install -m 0755 /src/apply-settings.sh /opt/cantina/bin/cantina-apply-settings
install -m 0644 /src/templates/{shairport-sync.conf,cantina.env} /opt/cantina/templates/

# systemctl stub: every unit counts as active; restarts are logged.
cat > /usr/local/bin/systemctl <<'EOF'
#!/bin/sh
[ "$2" = restart ] && echo "$3" >> /tmp/restarts
exit 0
EOF
chmod +x /usr/local/bin/systemctl

apply() { : > /tmp/restarts; /opt/cantina/bin/cantina-apply-settings >/dev/null; }
fail() { echo "FAIL: $*" >&2; exit 1; }
SHAIRPORT=/etc/cantina/shairport-sync.conf

# Default name when settings.env has no DEVICE_NAME; a hand-edited config is saved as .bak once.
echo '# hand edit' > "${SHAIRPORT}"
: > /var/lib/cantina/settings.env
apply
grep -q 'name = "Cantina";' "${SHAIRPORT}" || fail "default name not rendered"
grep -q 'hand edit' "${SHAIRPORT}.bak" || fail "hand edit not saved to .bak"
grep -q "/run/user/0/shairport-sync/coverart" "${SHAIRPORT}" || fail "cover art dir not rendered"
[[ "$(stat -c %a /etc/cantina/cantina.env)" == 600 ]] || fail "cantina.env mode is not 600"
! grep -rq '__' /etc/cantina --exclude='*.bak' || fail "placeholder left unrendered"

# Unchanged settings restart nothing.
apply
[[ ! -s /tmp/restarts ]] || fail "restarted without a change: $(cat /tmp/restarts)"

# A rename (last key wins, spaces allowed) restarts only the AirPlay receiver; .bak is kept as the first copy.
printf 'DEVICE_NAME=Kitchen\nCANTINA_OTHER=x\nDEVICE_NAME=Living Room\n' > /var/lib/cantina/settings.env
apply
grep -q 'name = "Living Room";' "${SHAIRPORT}" || fail "shairport name not updated"
[[ "$(sort /tmp/restarts | tr '\n' ' ')" == "shairport-sync.service " ]] || fail "wrong restarts: $(cat /tmp/restarts)"
grep -q 'hand edit' "${SHAIRPORT}.bak" || fail ".bak overwritten"

# An invalid name fails loudly and changes nothing.
for bad in 'Bad"Name' 'a|b' "$(printf 'x%.0s' {1..51})"; do
  printf 'DEVICE_NAME=%s\n' "${bad}" > /var/lib/cantina/settings.env
  before="$(md5sum /etc/cantina/*)"
  if /opt/cantina/bin/cantina-apply-settings >/dev/null 2>&1; then fail "accepted invalid name: ${bad}"; fi
  [[ "$(md5sum /etc/cantina/*)" == "${before}" ]] || fail "files changed on invalid name: ${bad}"
done

echo PASS
