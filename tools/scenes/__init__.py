"""Shared host-tooling for scene plans (RN and Tauri).

The plan *format* is one vocabulary; the plan *body* is not shareable, because each lane drives
a different machine surface (RN: the native accessibility tree and `run-status`; Tauri: the
webview's `data-testid` surface). This package owns the format: the envelope, the step registry
per lane, one validator both lanes call, and the `handoff` marker vocabulary every producer
derives from (`handoffs.py`).
"""

from . import handoffs, plan_schema

__all__ = ["handoffs", "plan_schema"]
