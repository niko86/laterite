"""The register of differences (`surface-differences.json`, #1440) and its gates.

Surfaces agree by default, and a row records each accepted difference. Every
gate that reads the register fails both ways: on a difference with no row, and
on a row whose difference is gone. These tests plant each drift and see red.
The comparator's half (`xcheck`) is planted in its own unit tests; this file
holds the census half, the register's own schema and budget, and the docs
page the register renders.
"""

from __future__ import annotations

import copy
import json

import pytest
from _tools import REPO, load_tool

census = load_tool("gen_census")
gen = load_tool("gen_surface_differences")

REGISTER = REPO / "surface-differences.json"


@pytest.fixture
def register() -> dict:
    return json.loads(REGISTER.read_text(encoding="utf-8"))


def _surfaces(npx_verbs: list[str]) -> dict:
    """The authority's recorded census tables, and an npx copy of them that
    has exactly the verbs given among `read` and `merge`."""
    ssot = json.loads(census.SSOT.read_text(encoding="utf-8"))
    base = copy.deepcopy(ssot["surfaces"][census.AUTHORITY])
    npx = copy.deepcopy(base)
    npx["verbs"] = [
        v for v in base["verbs"] if v not in {"read", "merge"} or v in npx_verbs
    ]
    for verb in {"read", "merge"} - set(npx_verbs):
        npx["args"].pop(verb, None)
    return {census.AUTHORITY: base, "cli-npx": npx}


def _census_row(key: str) -> dict:
    return {
        "id": f"npx-no-{key}",
        "held_by": "census",
        "case": f"cli-verbs:{key}",
        "outcomes": {
            "cli-npx": f"`lat {key}` exists in cli-native and is absent from cli-npx"
        },
        "verdict": "known-bug",
        "issue": 1,
        "reason": "planted",
    }


# --- the census reads its declared divergences from the register -------------


def test_a_census_divergence_with_no_row_is_undeclared() -> None:
    undeclared, stale = census.census_drift(_surfaces(["read"]), [])
    assert [(d["table"], d["surface"], d["key"]) for d in undeclared] == [
        ("cli-verbs", "cli-npx", "merge")
    ]
    assert stale == []


def test_a_census_row_whose_difference_is_gone_is_stale() -> None:
    undeclared, stale = census.census_drift(
        _surfaces(["read", "merge"]), [_census_row("merge")]
    )
    assert undeclared == []
    assert stale == [("cli-verbs", "cli-npx", "merge")]


def test_a_census_row_holds_its_difference() -> None:
    assert census.census_drift(_surfaces(["read"]), [_census_row("merge")]) == ([], [])


def test_rows_held_by_another_gate_are_not_census_declarations() -> None:
    row = dict(_census_row("merge"), held_by="xcheck")
    undeclared, _ = census.census_drift(_surfaces(["read"]), [row])
    assert len(undeclared) == 1


def test_the_census_ssot_no_longer_keeps_its_own_divergences() -> None:
    """One place for differences: a second list would be the allow-list's
    old split, with two gates each reading half."""
    ssot = json.loads(census.SSOT.read_text(encoding="utf-8"))
    assert "divergences" not in ssot


# --- the register's own rules, and the page it renders -----------------------


def _problems(register: dict) -> list[str]:
    return gen.problems(register, gen.case_ids())


def test_the_register_is_sound(register: dict) -> None:
    assert _problems(register) == []


def test_page_on_disk_is_the_render(register: dict) -> None:
    assert gen.PAGE.read_text(encoding="utf-8") == gen.render(register)


def test_a_user_facing_row_reaches_the_page_and_leaves_with_its_row(
    register: dict,
) -> None:
    page = gen.render(register)
    live = [r for r in register["rows"] if r.get("user_facing")]
    assert live, "no user-facing rows: the page would render empty"
    for r in live:
        assert f"### {r['user_facing']['title']}\n" in page
    # The difference is fixed and its row deleted: the page drops it, so the
    # page on disk is now stale and `--check` fails.
    gone = copy.deepcopy(register)
    gone["rows"].remove(next(r for r in gone["rows"] if r.get("user_facing")))
    assert gen.render(gone) != page


def test_a_row_without_a_user_facing_block_stays_off_the_page(register: dict) -> None:
    hidden = [r for r in register["rows"] if not r.get("user_facing")]
    assert hidden, "the xcheck row of the Excel round trip is internal"
    page = gen.render(register)
    assert all(r["reason"] not in page for r in hidden)


@pytest.mark.parametrize(
    ("plant", "said"),
    [
        ({"verdict": "wontfix"}, "`verdict`"),
        ({"held_by": "vibes"}, "`held_by`"),
        ({"verdict": "known-bug"}, "names its issue"),
        ({"case": "no.such.case"}, "not an xcheck case"),
        ({"case": None}, "names the case"),
        ({"outcomes": {}}, "outcome"),
        ({"reason": " "}, "`reason`"),
        (
            {"user_facing": {"section": "Elsewhere", "title": "t", "body": "b"}},
            "section",
        ),
        ({"user_facing": "yes"}, "`user_facing` is not an object"),
    ],
)
def test_a_planted_row_fault_is_refused(register: dict, plant: dict, said: str) -> None:
    bad = copy.deepcopy(register)
    row = next(r for r in bad["rows"] if r["held_by"] == "xcheck")
    row.update(plant)
    found = _problems(bad)
    assert any(said in p for p in found), found


def test_a_row_held_by_no_gate_names_no_case(register: dict) -> None:
    bad = copy.deepcopy(register)
    row = next(r for r in bad["rows"] if r["held_by"] == "xcheck")
    row["held_by"] = "none"
    assert any("names no case" in p for p in _problems(bad))


@pytest.mark.parametrize(
    ("register", "said"),
    [
        ({"known_bug_budget": 0}, "no `rows` list"),
        ({"rows": {"id": "x"}}, "no `rows` list"),
        ([], "not an object"),
        ({"rows": ["a row"]}, "row #0: is not an object"),
        (
            {
                "rows": [
                    {
                        "id": "x",
                        "held_by": "none",
                        "outcomes": {"node": "n"},
                        "verdict": "by-design",
                        "reason": "r",
                        "user_facing": ["At the shell"],
                    }
                ]
            },
            "`user_facing` is not an object",
        ),
    ],
)
def test_a_malformed_register_is_reported_unsound_not_a_traceback(
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    register: object,
    said: str,
) -> None:
    monkeypatch.setattr(gen, "load", lambda: register)
    assert gen.main(["--check"]) == 1
    err = capsys.readouterr().err
    assert "the register is unsound" in err
    assert said in err, err


def test_a_duplicate_id_is_refused(register: dict) -> None:
    bad = copy.deepcopy(register)
    bad["rows"].append(copy.deepcopy(bad["rows"][0]))
    assert any("used twice" in p for p in _problems(bad))


def test_the_known_bug_budget_is_a_ratchet(register: dict) -> None:
    over = copy.deepcopy(register)
    row = copy.deepcopy(next(r for r in over["rows"] if r["held_by"] == "xcheck"))
    row.update(id="planted-bug", verdict="known-bug", issue=1)
    over["rows"].append(row)
    # The budget the register holds, one short of the rows with the planted one.
    over["known_bug_budget"] = register["known_bug_budget"]
    assert any("known_bug_budget" in p for p in _problems(over))
    over["known_bug_budget"] = register["known_bug_budget"] + 1
    assert not any("known_bug_budget" in p for p in _problems(over))


def test_every_run_says_what_it_did_not_render_or_hold(register: dict) -> None:
    line = gen.report(register)
    assert "not on the page" in line
    assert "reproduced by no gate yet" in line


def test_inbound_anchors_survive_the_generator(register: dict) -> None:
    """The page was hand-written before the register, and other pages link
    its headings by anchor. Each linked heading must still be rendered."""
    page = gen.render(register)
    for heading in (
        "## At the shell",
        "### Several SQL statements in one `sql()` call",
    ):
        assert f"{heading}\n" in page
