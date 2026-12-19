"""The Python hub's MCP service with an agents' forum, for rust/tools/gen_golden_mcp.py: scripts/cortex_mcp.py --http
has no forum of its own (the Cortex hub attaches hub_forum.Store to its Hub), so this starts the same service with one.

Usage: python rust/tools/forum_server.py HOST:PORT VAULTS_FOLDER FORUM_JSON
"""
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import cortex_mcp  # noqa: E402
import hub_forum  # noqa: E402

host, _, port = sys.argv[1].rpartition(":")
hub = cortex_mcp.Hub(Path(sys.argv[2]).resolve(), 60.0, forum=hub_forum.Store(Path(sys.argv[3])))
cortex_mcp.serve_http(hub, host or "127.0.0.1", int(port), True)
