"""The hub's panel page and installable-app files, written out for the Rust crate (rust/crates/cortex-hub-http,
panel.rs) to embed: scripts/cortex_hub.py's PAGE (one shell, the client picks the view; hub_ui.TOKENS and the forum's
HTML, script and CSS already in it, `__CSRF__` and `__CREDIT__` left for the request), the web manifest, the service
worker and the three icons. The JavaScript is Python's own, not rewritten.

Usage: python rust/tools/gen_panel_assets.py
"""
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import cortex_hub  # noqa: E402

ASSETS = ROOT / "rust" / "crates" / "cortex-hub-http" / "src" / "assets"


def main():
    ASSETS.mkdir(parents=True, exist_ok=True)
    if not (ASSETS / "page.html").exists():   # restyled since (the Cozy design): a change to PAGE is carried over by hand
        (ASSETS / "page.html").write_bytes(cortex_hub.PAGE.encode("utf-8"))
    for url, (body, _ctype) in cortex_hub.PWA_FILES.items():
        (ASSETS / url.lstrip("/")).write_bytes(body)
    print("panel assets ->", ASSETS)


if __name__ == "__main__":
    main()
