"""The Python hub's MCP service with the owner's combinations (hub_bridges.Store), for rust/tools/gen_golden_comb.py:
scripts/cortex_mcp.py --http has no bridges of its own (the Cortex hub attaches hub_bridges.Store to its Hub), so this
starts the same service with one. The groups file is read as the hub does; cross-cortex telemetry is appended to
bridge_telemetry.jsonl beside it. With a fourth argument the hub also has an approvals store (a write to a peer needs it).

Usage: python rust/tools/bridges_server.py HOST:PORT VAULTS_FOLDER BRIDGES_JSON [APPROVALS_JSON]
"""
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import cortex_mcp  # noqa: E402
import hub_bridges  # noqa: E402

host, _, port = sys.argv[1].rpartition(":")
approvals = None
if len(sys.argv) > 4:
    import hub_approvals  # noqa: E402
    approvals = hub_approvals.Store(Path(sys.argv[4]))
hub = cortex_mcp.Hub(Path(sys.argv[2]).resolve(), 60.0, bridges=hub_bridges.Store(Path(sys.argv[3])), approvals=approvals)
cortex_mcp.serve_http(hub, host or "127.0.0.1", int(port), True)
