#!/bin/sh
# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
# The Rust hub behind the Python hub's command line: the image's CMD and compose.yaml's `command` (--address, --domain,
# --mcp, --local-http, --public-port, --lan-port ...) are read here and become `cortex-mcp serve` arguments, so one
# Coolify/compose setting set serves both images. Flags the Rust hub has no use for are accepted and ignored (listed
# in rust/docs/deploy-rehearsal.md). The Rust hub speaks plain HTTP on ONE listener, so:
#   - LAN names (CORTEX_LAN_NAMES / --lan-name) or a LAN address: it serves the LAN scope on --lan-port (9443), behind the
#     access key, with https links (a reverse proxy terminates TLS in front: the proxy's upstream is now http, not https);
#   - otherwise this machine's scope on 8443, bound on 0.0.0.0 (the container's own loopback is unreachable).
set -eu
root=/vaults data=/vaults/.cortex-hub domain="" public="" lan_port=9443 lan_public="" lan_addr="${CORTEX_LAN_ADDRESS:-}"
lan=0; [ -n "${CORTEX_LAN_NAMES:-}" ] && lan=1; [ -n "$lan_addr" ] && lan=1
extra=""
while [ $# -gt 0 ]; do
  a=$1; shift
  case $a in
    --*=*) k=${a%%=*}; v=${a#*=} ;;
    --root|--data|--domain|--public-port|--lan-port|--lan-public-port|--lan-name|--trusted-proxy|--lan-address|--lan-domain|--lan-host|--host-root|--redirect-port|--dns-port|--lan-redirect-port|--lan-dns-port|--address|--host|--port)
       k=$a; v=${1:-}; [ $# -gt 0 ] && shift ;;
    *) k=$a; v="" ;;
  esac
  case $k in
    --root) root=$v ;;
    --data) data=$v ;;
    --domain) domain=$v ;;
    --public-port) public=$v ;;
    --lan-port) lan_port=$v ;;
    --lan-public-port) lan_public=$v ;;
    --lan-address) lan_addr=$v; lan=1 ;;
    --lan-name) extra="$extra --lan-name $v"; lan=1 ;;
    --trusted-proxy) [ -n "$v" ] && extra="$extra --trusted-proxy $v" ;;
    --lan-domain) extra="$extra --lan-domain $v" ;;
    # accepted, nothing to do in a hub with no CA, no DNS, no second listener and no --host-root
    --mcp|--local-http|--address|--host|--port|--host-root|--redirect-port|--dns-port|--lan-host|--lan-redirect-port|--lan-dns-port) ;;
    *) echo "cortex-hub-entry: unknown option $a, passed on" >&2; extra="$extra $a" ;;
  esac
done
mkdir -p "$data"
[ -n "$domain" ] && extra="$extra --domain $domain"
[ -n "$public" ] && extra="$extra --public-port $public"
if [ "$lan" = 1 ]; then
  [ -n "$lan_addr" ] && extra="$extra --lan-address $lan_addr"
  [ -n "$lan_public" ] && extra="$extra --lan-public-port $lan_public"
  # shellcheck disable=SC2086
  exec cortex-mcp serve --vaults "$root" --data "$data" --engine /opt/cortex --host 0.0.0.0 --port "$lan_port" --lan --public-https $extra
fi
# shellcheck disable=SC2086
exec cortex-mcp serve --vaults "$root" --data "$data" --engine /opt/cortex --host 0.0.0.0 --port 8443 --container $extra
