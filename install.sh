#!/bin/sh
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
# Installs Cortex on Linux or macOS with Docker alone, no sudo:
#   ./install.sh              # this machine: http://cortex.localhost:8790
# It writes .env when there is none (your ids and git identity), creates ~/Vaults and starts the container. After
# that, an agent is connected from the hub's "Connect an agent" form, and ./cortex.sh is the command line.
# Windows: install.ps1.
set -eu
cd "$(dirname "$0")"
[ $# = 0 ] || { echo "install.sh takes no options; for the local network see .env.example"; exit 1; }
command -v docker >/dev/null || { echo "missing: docker"; exit 1; }
docker compose version >/dev/null 2>&1 || { echo "missing: docker compose v2"; exit 1; }

if [ ! -f .env ]; then
  name=$(git config --global user.name 2>/dev/null | tr -d '\r\n' || true); email=$(git config --global user.email 2>/dev/null | tr -d '\r\n' || true)
  [ -n "$name" ] && [ -n "$email" ] || echo "warning: git has no global user.name / user.email: the hub will not commit what it learns until you set CORTEX_GIT_NAME and CORTEX_GIT_EMAIL in .env"
  # values go in through the environment, not into a sed expression: a name with & or / (Ann & Bob, Ann/Bob) is just text
  U=$(id -u) G=$(id -g) OWNER=${name:-the owner} GNAME=$name GMAIL=$email awk '
    /^CORTEX_UID=/ { print "CORTEX_UID=" ENVIRON["U"]; next }
    /^CORTEX_GID=/ { print "CORTEX_GID=" ENVIRON["G"]; next }
    /^CORTEX_OWNER=/ { print "CORTEX_OWNER=" ENVIRON["OWNER"]; next }
    /^CORTEX_GIT_NAME=/ { print "CORTEX_GIT_NAME=" ENVIRON["GNAME"]; next }
    /^CORTEX_GIT_EMAIL=/ { print "CORTEX_GIT_EMAIL=" ENVIRON["GMAIL"]; next }
    { print }' .env.example > .env.new
  mv .env.new .env   # whole or not at all: a half-written .env would be taken for a finished one on the next run
  echo "wrote .env"
fi
val() { sed -n "s/^$1=//p" .env | tail -1; }
vaults=$(val CORTEX_VAULTS); vaults=${vaults:-$HOME/Vaults}
case "$vaults" in
  */*) mkdir -p "$vaults" ;;   # a folder: made before docker would make it as root
esac   # a bare name (CORTEX_VAULTS=cortex-vaults) is a Docker volume: no folder here
# the sync's token file is mounted into the container: when it is missing Docker makes a root-owned folder in its place
pt=$(val CORTEX_PUSH_TOKEN_HOST); pt=${pt:-$HOME/.cortex-secrets/push.token}
if [ -d "$pt" ]; then echo "$pt is a folder (Docker made it): remove it and run again"; exit 1; fi
[ -e "$pt" ] || { mkdir -p "$(dirname "$pt")" && : > "$pt"; }
docker compose up -d --build
i=0; until docker compose logs hub 2>/dev/null | grep -q 'cortex-mcp: serving'; do
  i=$((i + 1)); [ $i -lt 300 ] || { echo "the hub did not start in 5 minutes: docker compose logs hub"; exit 1; }
  [ $i -ne 45 ] || echo "still starting: the hub first upgrades the vaults' engine and migrates their data (a large vault can take minutes); waiting up to 5 minutes"
  sleep 1
done

domain=$(val CORTEX_DOMAIN); port=$(val CORTEX_PORT)
url="http://${domain:-cortex.localhost}:${port:-8790}"
echo "Ready: $url - 'Connect an agent' gives the line your agent's MCP client needs. Command line: ./cortex.sh list"
