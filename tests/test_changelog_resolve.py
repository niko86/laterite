"""`gen_changelog.py --resolve` keeps both sides' new [Unreleased] entries.

Every PR appends to the same lists in changelog.json, so a rebase onto a main
that moved conflicts there every time, and the fix was the same by hand each
time: keep both entries, regenerate CHANGELOG.md (#1471 and #1473, in one
evening). Anything else differing between the sides is a person's call.
"""

from __future__ import annotations

import pytest
from _tools import load_tool

gc = load_tool("gen_changelog")

A = {"text": "**A.** Already on main before either side (#1)."}
B = {"text": "**B.** Merged to main while the branch was open (#2)."}
C = {"text": "**C.** The branch being rebased (#3)."}


def _changelog(fixed: list[dict], summary: str = "", version: str = "0.20.0") -> dict:
    unreleased: dict[str, object] = {c: [] for c in gc.CATEGORIES}
    unreleased["fixed"] = fixed
    unreleased["summary"] = summary
    return {
        "repo": "niko86/laterite",
        "unreleased": unreleased,
        "releases": [{"version": version, "date": "2026-12-17"}],
    }


def test_both_sides_new_entries_are_kept_main_first():
    merged = gc.merge_unreleased(
        _changelog([A]), _changelog([A, B]), _changelog([A, C])
    )
    assert merged["unreleased"]["fixed"] == [A, B, C]


def test_an_entry_both_sides_added_is_kept_once():
    merged = gc.merge_unreleased(
        _changelog([A]), _changelog([A, B]), _changelog([A, B, C])
    )
    assert merged["unreleased"]["fixed"] == [A, B, C]


def test_a_side_that_edited_an_entry_is_left_to_a_person():
    edited = {"text": "**A.** Reworded on the branch (#1)."}
    with pytest.raises(gc.Unresolvable, match="theirs dropped or edited a fixed entry"):
        gc.merge_unreleased(_changelog([A]), _changelog([A, B]), _changelog([edited]))


def test_a_release_roll_on_main_comes_through_with_both_new_entries():
    """#1473's rebase: the branch was cut before main rolled 0.20.0."""
    base = _changelog([A], version="0.19.1")
    ours = _changelog([B], version="0.20.0")
    ours["releases"][0]["fixed"] = [A]
    theirs = _changelog([A, C], version="0.19.1")
    merged = gc.merge_unreleased(base, ours, theirs)
    assert merged["unreleased"]["fixed"] == [B, C]
    assert merged["releases"] == ours["releases"]
    assert list(merged) == list(ours)


def test_releases_both_sides_changed_are_left_to_a_person():
    with pytest.raises(gc.Unresolvable, match="both sides changed `releases`"):
        gc.merge_unreleased(
            _changelog([A]),
            _changelog([A], version="0.21.0"),
            _changelog([A], version="0.20.1"),
        )


def test_a_summary_one_side_wrote_is_kept_and_two_are_refused():
    base = _changelog([A])
    one = gc.merge_unreleased(base, _changelog([A]), _changelog([A], summary="S"))
    assert one["unreleased"]["summary"] == "S"
    with pytest.raises(gc.Unresolvable, match="summary"):
        gc.merge_unreleased(
            base, _changelog([A], summary="S"), _changelog([A], summary="T")
        )
