"""`bump_crate.py` finishes by asking the release gates what is still owed.

The specimen is a patch bump that owed a minor: it was pushed without the
stamp gate being re-run, and CI needed three rounds to say what one local
command would have. The tool now asks coherence and stamps itself after every
bump and names the next command, so "remember to re-run the gates" is no
longer a step a contributor can skip.

Nothing here touches the registry, git or a manifest: the gates' readings are
injected, exactly as `test_engine_cut.py` and `test_release_stamps.py` do.
"""

from __future__ import annotations

import re
from dataclasses import replace
from pathlib import Path

from _tools import default_crate, load_tool, report_of

REPO = Path(__file__).resolve().parents[1]

# Order matters: `engine_cut` binds `release_status` by bare name (tests/_tools.py).
rs = load_tool("release_status")
ec = load_tool("engine_cut")
bc = load_tool("bump_crate")

DEFAULT = default_crate(rs)
EMIT, CORE, REF = "laterite-ags4-emit", "laterite-ags4-core", "laterite-ags4-reference"
STRANDED = f"{REF} ^0.15.0 left behind by floor 0.16.0"


def _gates(monkeypatch, capsys, *, coherence, crates, base_text="", part="patch"):
    monkeypatch.setattr(rs, "coherence_reading", lambda fetch, base: coherence)
    monkeypatch.setattr(rs, "check_coherence", lambda fetch, base: 0)
    monkeypatch.setattr(rs, "collect", lambda **kw: report_of(rs, *crates))
    code = bc.check_gates(rs, lambda crate, because: part, lambda crate: [], base_text)
    return code, capsys.readouterr().out


def _quiet(**kw):
    return rs.Coherence(**{"introduced": [], "standing": 0, "unreachable": 0, **kw})


def test_a_patch_that_owed_a_minor_exits_owed_and_names_the_command(
    monkeypatch, capsys
):
    under = replace(
        DEFAULT,
        crate=EMIT,
        version="0.20.5",
        published_live="0.20.4",
        registry_state="owed",
        part_required="minor",
        part_why="a dependency its API names moved incompatibly",
    )
    code, out = _gates(monkeypatch, capsys, coherence=_quiet(asked=1), crates=[under])
    assert code == bc.EXIT_OWED
    assert "STILL OWED" in out
    assert f"tools/release/bump_crate.py {EMIT} minor" in out


def test_a_stranded_crate_is_owed_at_the_part_the_cascade_would_pick(
    monkeypatch, capsys
):
    coherence = _quiet(introduced=[(CORE, STRANDED)], asked=1)
    code, out = _gates(
        monkeypatch, capsys, coherence=coherence, crates=[DEFAULT], part="minor"
    )
    assert code == bc.EXIT_OWED
    assert f"tools/release/bump_crate.py {CORE} minor" in out


def test_a_clean_tree_exits_zero_and_still_names_the_slow_gate(monkeypatch, capsys):
    code, out = _gates(monkeypatch, capsys, coherence=_quiet(asked=1), crates=[DEFAULT])
    assert code == 0
    assert "nothing further owed" in out
    # Never run here (it builds every tarball), so it has to be said.
    assert "check_package_contents.py --verify-buildable" in out


def test_an_unreachable_registry_concludes_nothing_and_does_not_fail(
    monkeypatch, capsys
):
    """Offline is not owed and not clean: exit 0, say so, name the commands."""
    dark = replace(DEFAULT, registry_state="unknown")
    code, out = _gates(
        monkeypatch, capsys, coherence=_quiet(unreachable=1, asked=0), crates=[dark]
    )
    assert code == 0
    assert "1 crate(s) got no answer from the registry" in out
    assert "NOTHING is concluded" in out
    assert "release_status.py --check-coherence --base origin/main" in out
    assert "release_status.py --check-stamps" in out


def test_an_unreadable_base_skips_coherence_out_loud(monkeypatch, capsys):
    """With no base every standing debt would read as this bump's doing."""
    stranded = _quiet(introduced=[(CORE, STRANDED)], asked=1)
    code, out = _gates(
        monkeypatch, capsys, coherence=stranded, crates=[DEFAULT], base_text=None
    )
    assert code == 0
    assert "origin/main could not be read" in out
    assert f"bump_crate.py {CORE}" not in out


def _main(monkeypatch, argv):
    calls = []
    monkeypatch.setattr(bc, "bump", lambda crate, part: calls.append((crate, part)))
    monkeypatch.setattr(bc, "_check", lambda: calls.append("gates") or bc.EXIT_OWED)
    monkeypatch.setattr(bc.sys, "argv", ["bump_crate.py", *argv])
    return bc.main(), calls


def test_a_bump_ends_with_the_gates_and_carries_their_exit_code(monkeypatch):
    assert _main(monkeypatch, [EMIT, "patch"]) == (
        bc.EXIT_OWED,
        [(EMIT, "patch"), "gates"],
    )


def test_no_check_applies_the_bump_and_asks_nothing(monkeypatch):
    for argv in (
        [EMIT, "patch", "--no-check"],
        [EMIT, "--new-version", "1.2.3", "--no-check"],
    ):
        code, calls = _main(monkeypatch, argv)
        assert code == 0
        assert "gates" not in calls and len(calls) == 1


def test_the_cascade_bumps_without_re_running_the_gates(monkeypatch):
    """Otherwise each cascade bump would re-derive the whole debt and exit
    non-zero over what the next round pays, and `check=True` would stop it."""
    seen = []
    monkeypatch.setattr(ec.subprocess, "run", lambda cmd, **kw: seen.append(cmd))
    ec._bump(CORE, "patch")
    assert seen[0][-3:] == [CORE, "patch", "--no-check"]


def test_every_scripted_bump_loop_passes_no_check():
    """The nightly and `cut-release.sh` bump a SET and then cascade; a gate
    re-run inside the loop fails it at the first bump that leaves one owed."""
    for rel in (".github/workflows/nightly.yml", "tools/release/cut-release.sh"):
        calls = re.findall(
            r"^\s*uv run .*bump_crate\.py .*$", (REPO / rel).read_text(), re.MULTILINE
        )
        assert calls, f"{rel}: no bump_crate.py call found — did the loop move?"
        assert all(c.rstrip().endswith("--no-check") for c in calls), (rel, calls)
