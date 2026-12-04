"""The design tokens: one source, inlined into every page, and every colour pair readable in both themes (decision 19).
Run: python3 -m unittest scripts/test_hub_ui.py"""
import re
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cortex_hub  # noqa: E402
import hub_oauth  # noqa: E402
import hub_ui  # noqa: E402

BACKGROUNDS = ("page", "surface", "raised", "plot", "well", "hover", "pressed", "selected", "btn2", "btn2-hover")
MARKS = ("l0", "l1", "l2", "l3", "l4", "l5", "tool", "critical", "good", "warning", "dream", "muted")


def theme(block: str, selector: str) -> dict:
    m = re.search(re.escape(selector) + r"\s*\{(.*?)\n\s*\}", block, re.S)
    return dict(re.findall(r"--([\w-]+):\s*(#[0-9A-Fa-f]{6})", m.group(1)))


def ratio(a: str, b: str) -> float:
    def lum(h):
        c = [int(h[i:i + 2], 16) / 255 for i in (1, 3, 5)]
        c = [x / 12.92 if x <= 0.03928 else ((x + 0.055) / 1.055) ** 2.4 for x in c]
        return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    hi, lo = sorted((lum(a), lum(b)), reverse=True)
    return (hi + 0.05) / (lo + 0.05)


class TokensTest(unittest.TestCase):
    def setUp(self):
        self.block = hub_ui.TOKENS
        light = theme(self.block, ":root")
        self.themes = {"light": light, "dark": {**light, **theme(self.block, ':root[data-theme="dark"]')}}

    def test_every_page_inlines_the_one_block(self):
        for name, page in (("hub", cortex_hub.PAGE), ("sign-in", cortex_hub.LOGIN), ("approval", hub_oauth.APPROVE)):
            with self.subTest(page=name):
                self.assertIn(self.block, page)
                self.assertNotIn("__TOKENS__", page)

    def test_the_system_dark_theme_matches_the_chosen_one(self):
        system = theme(self.block, ':root:not([data-theme="light"])')
        chosen = theme(self.block, ':root[data-theme="dark"]')
        self.assertEqual(system, chosen)

    def check(self, fg: str, bg: str, need: float):
        for name, t in self.themes.items():
            with self.subTest(theme=name, fg=fg, bg=bg):
                self.assertGreaterEqual(ratio(t[fg], t[bg]), need, f"{name}: {fg} {t[fg]} on {bg} {t[bg]}")

    def test_text_clears_aa_on_every_surface(self):
        for fg in ("ink", "ink2", "muted"):
            for bg in BACKGROUNDS:
                self.check(fg, bg, 4.5)
        for bg in ("primary", "primary-hover"):
            self.check("on-primary", bg, 4.5)
        for fg in ("critical", "good", "warning", "serious", "dream"):
            for bg in ("page", "surface", "raised"):
                self.check(fg, bg, 4.5)

    def test_orbit_marks_and_focus_clear_three_to_one(self):
        for fg in MARKS:
            self.check(fg, "plot", 3)
        for bg in ("page", "surface", "raised", "well"):
            self.check("focus", bg, 3)

    def test_no_page_keeps_a_fixed_colour_of_the_old_look(self):
        panel = hub_ui.PANEL.read_text(encoding="utf-8")
        for name, page in (("hub", cortex_hub.PAGE), ("sign-in", cortex_hub.LOGIN), ("approval", hub_oauth.APPROVE),
                           ("panel", panel)):
            with self.subTest(page=name):
                for old in ("#d03b3b", "#b07a00", "#0b0b0b", "GrayText", "Canvas"):
                    self.assertNotIn(old, page)


if __name__ == "__main__":
    unittest.main()


class PageScriptTest(unittest.TestCase):
    """The hub page is one script: a name declared twice, or an id used twice, breaks every view at once."""

    def scripts(self):
        return re.findall(r"<script(?![^>]*src)[^>]*>(.*?)</script>", cortex_hub.PAGE, re.S)

    def test_no_id_is_used_twice(self):
        ids = re.findall(r'\bid="([^"$]+)"', cortex_hub.PAGE)
        self.assertEqual(sorted({i for i in ids if ids.count(i) > 1}), [])

    def test_the_script_parses_where_node_is_installed(self):
        import shutil, subprocess, tempfile, os
        node = shutil.which("node")
        if not node:
            self.skipTest("node is not installed here")
        for js in self.scripts():
            with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False, encoding="utf-8") as f:
                f.write(js)
            try:
                r = subprocess.run([node, "--check", f.name], capture_output=True, text=True)
            finally:
                os.unlink(f.name)
            self.assertEqual(r.returncode, 0, r.stderr[:500])


class NoNativePopupTest(unittest.TestCase):
    """The owner's rule: every question goes through the platform's own modal, never confirm(), alert() or prompt()."""

    NATIVE = re.compile(r"(?<![.\w$])(?:window\.)?(confirm|alert|prompt)\s*\(")

    def sources(self):
        panel = Path(__file__).resolve().parents[1] / "template-vault" / "_brain" / "scripts" / "panel.html"
        return {"PAGE": cortex_hub.PAGE, "LOGIN": cortex_hub.LOGIN, "PASSKEY_LOGIN": cortex_hub.PASSKEY_LOGIN,
                "APPROVE": hub_oauth.APPROVE, "panel.html": panel.read_text(encoding="utf-8")}

    def test_no_page_opens_a_native_popup(self):
        for name, src in self.sources().items():
            self.assertEqual(self.NATIVE.findall(src), [], name)

    def test_the_hub_has_its_own_confirm_modal(self):
        page = cortex_hub.PAGE
        self.assertEqual(page.count('id="confirm-box"'), 1)
        self.assertIn("const confirmBox = ", page)
        self.assertIn('method="dialog"', page)


class ReviewBulkMarkupTest(unittest.TestCase):
    """The Review view's bulk switches (decision 25): the bar, the switch markup and the one route they post to."""

    def test_the_bar_and_its_controls_exist_once(self):
        page = cortex_hub.PAGE
        for i in ("rb-bar", "rb-count", "rb-submit", "rb-clear", "rb-all-approve", "rb-all-deny", "rb-results"):
            self.assertEqual(page.count(f'id="{i}"'), 1, i)
        self.assertIn("Submit decisions", page)
        self.assertIn("Clear marks", page)

    def test_each_request_gets_a_three_state_radio_group_with_labels(self):
        js = cortex_hub.PAGE
        self.assertIn("role: 'radiogroup'", js)
        for k in ("Approve", "Undecided", "Deny"):
            self.assertIn(f"'{k}'", js)
        self.assertIn("type: 'radio'", js)                       # native radios: arrow keys and Tab work as they should
        self.assertIn("/api/approvals/decide-batch", js)
        self.assertIn("localStorage", js)

    def test_the_new_top_level_names_are_prefixed_and_not_redeclared(self):
        js = "\n".join(re.findall(r"<script(?![^>]*src)[^>]*>(.*?)</script>", cortex_hub.PAGE, re.S))
        names = re.findall(r"(?:const|let|function)\s+(rb[A-Z]\w*)", js)
        self.assertTrue(names)
        for name in names:
            self.assertEqual(len(re.findall(rf"(?:const|let|function)\s+{name}\b", js)), 1, name)
