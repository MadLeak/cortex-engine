#!/bin/sh
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
# Installs Cortex on Linux or macOS with Docker alone, no sudo:
#   ./install.sh              # this machine: http://cortex.localhost:8790
#   ./install.sh --lan        # also the local network, HTTPS by the hub's own CA (each device accepts it once)
#   ./install.sh --trusted    # https://cortex.local with no warning: sudo installers/setup_host.sh routes its DNS and
#                             # trusts the hub's CA on this machine (what this script did before; one password)
#   ./install.sh --remove     # sudo: takes the --trusted DNS route and CA off this machine
# It writes .env when there is none (your ids and git identity), creates ~/Vaults and starts the container. After
# that, an agent is connected from the hub's "Connect an agent" form, and ./cortex.sh is the command line.
# Windows: install.ps1.
set -eu
cd "$(dirname "$0")"
LAN=0; TRUSTED=0
for arg in "$@"; do
  case "$arg" in
    --lan) LAN=1 ;;
    --trusted) TRUSTED=1 ;;
    --remove) exec sudo "$(pwd)/installers/setup_host.sh" --remove ;;
    *) echo "unknown option: $arg (--lan, --trusted, --remove)"; exit 1 ;;
  esac
done
command -v docker >/dev/null || { echo "missing: docker"; exit 1; }
docker compose version >/dev/null 2>&1 || { echo "missing: docker compose v2"; exit 1; }

HAD_ENV=0; [ ! -f .env ] || HAD_ENV=1
if [ "$HAD_ENV" = 0 ]; then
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
  files=compose.yaml
  if [ "$LAN" = 1 ]; then
    host=$(hostname -s 2>/dev/null || hostname); host=$(printf %s "$host" | tr 'A-Z' 'a-z' | tr -c 'a-z0-9-\n' '-')
    if [ "$(uname)" = Darwin ]; then
      addr=$(ipconfig getifaddr "$(route -n get default 2>/dev/null | awk '/interface:/{print $2}')" 2>/dev/null || true)
    else
      addr=$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{for (i = 1; i < NF; i++) if ($i == "src") print $(i + 1)}')
    fi
    case "$addr" in 10.*|192.168.*|172.1[6-9].*|172.2[0-9].*|172.3[01].*) ;; *) echo "--lan: no private IPv4 address found"; rm -f .env; exit 1 ;; esac
    printf '\n# LAN listener, found by install.sh\nCORTEX_LAN_ADDRESS=%s\nCORTEX_LAN_HOST=%s\n' "$addr" "$host" >> .env
    files=$files:compose.lan.yaml
    echo "LAN: https://$addr/v/<agent>/ and https://<agent>.$host.cortex.home (the cortexes you mark LAN)"
  fi
  if [ "$TRUSTED" = 1 ]; then
    printf '\n# host-trusted mode, set up by install.sh --trusted\nCORTEX_DOMAIN=cortex.local\nCORTEX_PORT=443\nCORTEX_HTTP_PORT=80\nCORTEX_DNS_ADDRESS=127.0.0.153\n' >> .env
    files=$files:compose.trusted.yaml
  fi
  [ "$files" = compose.yaml ] || printf 'COMPOSE_FILE=%s\n' "$files" >> .env
  echo "wrote .env"
fi
if [ "$TRUSTED" = 1 ] && ! grep -q '^COMPOSE_FILE=.*compose\.trusted\.yaml' .env; then
  echo "--trusted: this .env has no compose.trusted.yaml in COMPOSE_FILE (see .env.example), or remove .env and run again"
  exit 1
fi
if [ "$LAN" = 1 ] && [ "$HAD_ENV" = 1 ] && ! grep -q '^COMPOSE_FILE=.*compose\.lan\.yaml' .env; then
  echo "--lan: this .env already existed and has no compose.lan.yaml in COMPOSE_FILE (see .env.example), or remove .env and run again"
  exit 1
fi

val() { sed -n "s/^$1=//p" .env | tail -1; }
vaults=$(val CORTEX_VAULTS); vaults=${vaults:-$HOME/Vaults}
case "$vaults" in
  */*) mkdir -p "$vaults" ;;   # a folder: made before docker would make it as root
  *) [ "$TRUSTED" = 0 ] || { echo "--trusted needs the vaults in a folder (CORTEX_VAULTS is a Docker volume): it installs the CA from there"; exit 1; } ;;
esac   # a bare name (CORTEX_VAULTS=cortex-vaults) is a Docker volume: no folder here
# the sync's token file is mounted into the container: when it is missing Docker makes a root-owned folder in its place
pt=$(val CORTEX_PUSH_TOKEN_HOST); pt=${pt:-$HOME/.cortex-secrets/push.token}
if [ -d "$pt" ]; then echo "$pt is a folder (Docker made it): remove it and run again"; exit 1; fi
[ -e "$pt" ] || { mkdir -p "$(dirname "$pt")" && : > "$pt"; }
docker compose up -d --build
i=0; until docker compose logs hub 2>/dev/null | grep -q 'MCP at'; do
  i=$((i + 1)); [ $i -lt 300 ] || { echo "the hub did not start in 5 minutes: docker compose logs hub"; exit 1; }
  [ $i -ne 45 ] || echo "still starting: the hub first upgrades the vaults' engine and migrates their data (a large vault can take minutes); waiting up to 5 minutes"
  sleep 1
done

if [ "$TRUSTED" = 1 ]; then
  ca="$vaults/.cortex-hub/tls/ca.crt"
  i=0; while [ ! -f "$ca" ] && [ $i -lt 30 ]; do sleep 1; i=$((i + 1)); done
  [ -f "$ca" ] || { echo "the hub made no CA: docker compose logs hub"; exit 1; }
  echo "Trusting the hub on this machine (your password, once):"
  sudo "$(pwd)/installers/setup_host.sh"
  url="https://$(val CORTEX_DOMAIN)"
else
  domain=$(val CORTEX_DOMAIN); port=$(val CORTEX_PORT)
  url="http://${domain:-cortex.localhost}:${port:-8790}"
fi
echo "Ready: $url - 'Connect an agent' gives the line your agent's MCP client needs. Command line: ./cortex.sh list"
