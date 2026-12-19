#!/bin/sh
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
# Gets the vaults place ready before the hub starts; compose.yaml runs it (service "vaults") on every `up`.
#   /vaults  where the vaults live now: the CORTEX_VAULTS folder, or the cortex-vaults Docker volume
#   /from    where they lived before (CORTEX_VAULTS_FROM; unset, the cortex-vaults volume), read only
# 1. When /vaults holds no vault yet (at most the hub's own .cortex-hub) and /from has something, it copies /from over:
#    changing CORTEX_VAULTS and running `docker compose up` moves the vaults. The old place is left as it was.
# 2. It gives /vaults to CORTEX_UID:CORTEX_GID, the user the hub runs as (a new volume or folder starts out as root's).
set -eu
owner="${CORTEX_UID:-1000}:${CORTEX_GID:-1000}"

to="${CORTEX_VAULTS_TO:-/vaults}"; from="${CORTEX_VAULTS_FROM_DIR:-/from}"   # the two places (overridable for tests)
mark="$to/.cortex-copy-unfinished"   # present while a copy runs: an interrupted copy is redone, never taken for a finished one

has_vaults() { [ -n "$(ls -A "$1" 2>/dev/null | grep -vx -e '.cortex-hub' -e '.cortex-copy-unfinished')" ]; }

# the two names for one place (CORTEX_VAULTS=cortex-vaults with no CORTEX_VAULTS_FROM: /from is that same volume) are
# never copied onto themselves: `cp` would fail and the hub, which waits for this service, would not start
if { [ -e "$mark" ] || ! has_vaults "$to"; } && [ -n "$(ls -A "$from" 2>/dev/null)" ] && ! [ "$from" -ef "$to" ]; then
  echo "vaults: the new place is empty or a copy did not finish; copying the vaults from the old place (CORTEX_VAULTS_FROM) ..."
  : > "$mark"
  cp -a "$from"/. "$to"/
  rm -f "$mark"
  chown -R "$owner" "$to"
  echo "vaults: copied. The old place was left as it was: remove it yourself once the hub shows your cortexes."
fi
chown "$owner" "$to"
echo "vaults: ready"
