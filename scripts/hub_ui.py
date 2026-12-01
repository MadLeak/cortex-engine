# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
"""Cortex's design tokens for the hub's pages, read from their one source: the block between
`/* cortex tokens: start` and `/* cortex tokens: end */` in template-vault/_brain/scripts/panel.html.

The panel carries the block as is, so a panel opened from disk needs nothing from the network; the hub inlines the same
block into every page it serves (the hub, sign-in and invitation, an agent's approval). Change a colour there, never here
(decision 19)."""
from __future__ import annotations

import re
from pathlib import Path

PANEL = Path(__file__).resolve().parents[1] / "template-vault" / "_brain" / "scripts" / "panel.html"
_BLOCK = re.compile(r"/\* cortex tokens: start.*?/\* cortex tokens: end \*/", re.S)


def tokens(panel: Path = PANEL) -> str:
    """The token block, comments included. RuntimeError when the panel has none: a page without it would lose its colours."""
    m = _BLOCK.search(panel.read_text(encoding="utf-8"))
    if not m:
        raise RuntimeError(f"no cortex tokens block in {panel}")
    return m.group(0)


TOKENS = tokens()
