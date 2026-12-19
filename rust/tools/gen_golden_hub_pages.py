"""Golden fixture for the hub's owner pages (rust/crates/cortex-hub-http, pages.rs). Writes the page templates the Rust
crate embeds (the sign-in page, its passkey script and the agent approval page: scripts/cortex_hub.py and
scripts/hub_oauth.py with hub_ui.TOKENS already in them) and records what the PYTHON functions make of many inputs:
login_next, login_page, invite_page and the approval page. The Rust test (rust/crates/cortex-hub-http/tests/pages.rs)
renders the same inputs and compares the text.

Usage: python rust/tools/gen_golden_hub_pages.py
"""
import html
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import cortex_hub  # noqa: E402
import hub_oauth  # noqa: E402

ASSETS = ROOT / "rust" / "crates" / "cortex-hub-http" / "src" / "assets"
OUT = ROOT / "rust" / "fixtures" / "golden" / "hub_pages.json"


def approve_page(client, vault, target, fields):
    esc = lambda s: html.escape(str(s), quote=True)   # noqa: E731
    return (hub_oauth.APPROVE.replace("__CLIENT__", esc(client)).replace("__VAULT__", esc(vault))
            .replace("__TARGET__", esc(target)).replace("__FIELDS__", fields))


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ASSETS.mkdir(parents=True, exist_ok=True)
    for name, text in (("login.html", cortex_hub.LOGIN), ("passkey_login.html", cortex_hub.PASSKEY_LOGIN),
                       ("approve.html", hub_oauth.APPROVE), ("credit.html", cortex_hub.CREDIT)):
        if not (ASSETS / name).exists():   # restyled since (the Cozy design): a change to the page is carried over by hand
            (ASSETS / name).write_bytes(text.encode("utf-8"))
    nexts = ["", "/oauth/authorize", "/oauth/authorize?", "/oauth/authorize?a=1&b=two words&c=%E2%82%AC&d", "/oauth/authorizeX?a=1",
             "//evil.example/oauth/authorize", "https://evil.example/oauth/authorize", "/oauth/authorize?a=1\r\nSet-Cookie: pwned=1",
             "/oauth/authorize?client_id=x&redirect_uri=http%3A%2F%2Flocalhost%3A33418%2Fcallback&state=st-1",
             "/oauth/authorize?a=%ZZ&b=%C3(&=x&&c=1+2&c=3", "/login", "/oauth/authorize?ñ=ü", "/oauth/authorize?a=b=c", None]
    logins = [["", ""], ["/oauth/authorize?a=1", ""], ["", "Ana"], ["/oauth/authorize?a=\"<>&'", "<b>\"Ana\"</b> & 'co'"]]
    invites = [[None, "tok"], [{"name": "Ana", "by": "Owner", "reset": None}, "t&k\"<"],
               [{"name": "", "by": None, "reset": None}, "tok"], [{"name": "Bo", "by": "<Owner>", "reset": "uid"}, "tok2"],
               [{"name": "Cy"}, "tok3"]]
    approves = [["Claude Code", "Kale Cortex", "http://localhost:33418", '<input type="hidden" name="k" value="v">'],
                ["<script>alert(1)</script>", "A&B \"C\" 'D'", "https://agent.example", ""]]
    out = {"next": [[n, cortex_hub.login_next(n)] for n in nexts],
           "login": [[b, u, cortex_hub.login_page(b, u)] for b, u in logins],
           "invite": [[i, t, cortex_hub.invite_page(t, i)] for i, t in invites],
           "approve": [[*a, approve_page(*a)] for a in approves],
           "escape": [[s, html.escape(s, quote=True)] for s in ["", "plain", "<>&\"'", "ñ\u2028\x00"]]}
    OUT.write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    print("pages ->", OUT)


if __name__ == "__main__":
    main()
