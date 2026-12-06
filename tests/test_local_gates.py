"""`tools/local_gates.py` must read the workflows CI reads, or say it cannot.

Three things are held here. The path -> filter -> job mapping, on synthetic
diffs, against the live workflows. The step classification, on synthetic steps.
And the DRIFT GUARD: every PR-triggered workflow must be readable in full —
every job's `if:`, every filter output, every step classified — because a tool
that quietly stops reading a workflow is the hand-kept gate list again (#1356).
The guard is proved able to fail on mutated copies of the real `ci.yml`.
"""

from __future__ import annotations

import copy

import pytest
from _tools import load_tool

lg = load_tool("local_gates")

BASE = "origin/main"


@pytest.fixture(scope="module")
def workflows() -> dict[str, dict]:
    return lg.load_workflows()


def _selected(workflows: dict[str, dict], paths: list[str]) -> set[str]:
    plans = lg.build_plan(workflows, paths, BASE, host="Linux")
    return {j.label for p in plans for j in p.jobs if j.selected and not j.is_filter}


def _ctx(**kw):
    return lg.Context(base=BASE, base_ref="main", **kw)


def _classify(step: dict, **kw):
    return lg.classify_step(
        step,
        1,
        kw.pop("ctx", None) or _ctx(),
        job_env={},
        env_unavailable=kw.pop("env_unavailable", {}),
        default_cwd=None,
        default_shell=None,
    )


# --- path -> filter -> job ------------------------------------------------------

ALWAYS = {"changelog.yml/changelog", "ci.yml/repo-gates", "wiki-lint.yml/wiki-lint"}
HEAVY = {"ci.yml/rust", "ci.yml/test", "ci.yml/python", "ci.yml/build-ext"}


def test_docs_only_path_wakes_only_the_unfiltered_jobs(workflows) -> None:
    assert _selected(workflows, ["ags-wiki/start-here.md"]) == ALWAYS


def test_rust_crate_path_wakes_the_engine_jobs(workflows) -> None:
    got = _selected(workflows, ["rust-packages/laterite-ags4-validator/src/lib.rs"])
    assert got >= ALWAYS | HEAVY
    assert {
        "ci.yml/corpus-drift",
        "ci.yml/compliance",
        "ci.yml/wheel-smoke",
        "parity.yml/parity",
        "parity.yml/demo-state-map",
    } <= got
    # docs is not on the validator, and e2e's own `paths:` do not list it.
    assert "ci.yml/docs" not in got
    assert not {j for j in got if j.startswith("e2e.yml/")}


def test_web_path_wakes_lint_and_e2e_not_the_engine(workflows) -> None:
    got = _selected(workflows, ["web/src/App.tsx"])
    assert {"ci.yml/ts-lint", "e2e.yml/unit", "e2e.yml/e2e"} <= got
    assert not HEAVY & got


def test_e2e_negated_path_excludes_the_docs_site(workflows) -> None:
    """e2e.yml's native `paths:` read `!` last-match-wins, not dorny's OR."""
    got = _selected(workflows, ["web/docs-site/docs/index.md"])
    assert not {j for j in got if j.startswith("e2e.yml/")}
    assert "ci.yml/docs" in got


def test_workflow_path_wakes_every_ci_job(workflows) -> None:
    got = _selected(workflows, [".github/workflows/ci.yml"])
    every = {f"ci.yml/{k}" for k in workflows["ci.yml"]["jobs"] if k != "changes"}
    assert every <= got


def test_pr_only_guarded_jobs_never_run_on_a_pr(workflows) -> None:
    got = _selected(workflows, [".github/workflows/parity.yml"])
    assert "parity.yml/upstream-pin" not in got  # `github.event_name != 'pull_request'`


def test_job_limit_pulls_in_its_needs(workflows) -> None:
    """`--job python` must bring `build-ext`, or it tests a stale wheel."""
    plans = lg.build_plan(workflows, [".github/workflows/ci.yml"], BASE, host="Linux")
    assert lg.limit_to_jobs(plans, ["python"]) == []
    kept = {
        j.label for p in plans for j in p.jobs if not j.excluded and not j.is_filter
    }
    assert kept == {"ci.yml/python", "ci.yml/build-ext"}
    assert lg.limit_to_jobs(plans, ["no-such-job"]) == ["no-such-job"]


# --- step classification ------------------------------------------------------


def test_plain_uv_run_is_runnable() -> None:
    s = _classify({"name": "lint", "run": "uv run --no-project ruff check ."})
    assert (s.kind, s.script.strip()) == ("run", "uv run --no-project ruff check .")


def test_secret_in_run_is_skipped() -> None:
    s = _classify({"run": "curl -H 'x: ${{ secrets.TOKEN }}' example.test"})
    assert s.kind == "skip"
    assert "secret" in s.reason


def test_uses_is_skipped_by_name_never_guessed() -> None:
    s = _classify({"uses": "actions/setup-node@abc123", "with": {"node-version": 24}})
    assert s.kind == "skip"
    assert not s.script
    s = _classify({"uses": "some/unknown-action@v1"})
    assert (s.kind, s.script) == ("skip", "")


def test_base_ref_becomes_the_base() -> None:
    s = _classify({"run": 'tool --base "origin/${{ github.base_ref }}"'})
    assert s.script == 'tool --base "origin/main"'
    ctx = lg.Context(base="HEAD~3", base_ref="HEAD~3")
    s = _classify(
        {"run": "tool --since origin/${{ github.base_ref || 'main' }}"}, ctx=ctx
    )
    assert s.script == "tool --since HEAD~3"


def test_outside_the_checkout_and_provisioning_are_skipped() -> None:
    assert _classify({"run": "rm -rf ../sibling"}).kind == "skip"
    s = _classify({"run": "uv python install 3.14\nuv sync --all-extras"})
    assert s.kind == "skip"
    assert "uv sync --all-extras" in s.reason  # the command, to run yourself
    # Provisioning mixed with a check runs whole.
    mixed = "rustup target add wasm32-unknown-unknown\ncargo build -p x"
    assert _classify({"run": mixed}).kind == "run"


def test_other_shells_and_false_conditions_are_skipped() -> None:
    assert _classify({"run": "Get-Item .", "shell": "pwsh"}).kind == "skip"
    s = _classify({"run": "echo", "if": "github.repository == 'someone/else'"})
    assert s.kind == "skip"


def test_env_var_a_runner_supplies_skips_the_step_that_reads_it() -> None:
    s = _classify(
        {"run": 'echo "$TOKEN"'}, env_unavailable={"TOKEN": "needs the secret"}
    )
    assert s.kind == "skip"
    assert "$TOKEN" in s.reason


def test_unknown_shapes_are_unreadable_not_skipped() -> None:
    assert _classify({"name": "neither"}).kind == "unreadable"
    assert _classify({"run": "echo ${{ mystery.thing }}"}).kind == "unreadable"
    assert _classify({"run": "echo", "if": "fancy()"}).kind == "unreadable"


# --- the evaluator, the matrix and the env file -------------------------------


@pytest.mark.parametrize(
    ("expr", "expected"),
    [
        ("github.base_ref || 'main'", "main"),
        ("'' || 'fallback'", "fallback"),
        ("github.event_name == 'PULL_REQUEST'", True),  # case-insensitive
        ("!cancelled() && (false || 'x' != 'y')", True),
        ("contains('abc', 'B')", True),
        ("format('{0}-{1}', 'a', 1)", "a-1"),
    ],
)
def test_evaluator(expr: str, expected: object) -> None:
    assert _ctx().evaluate(lg.parse_expression(expr)) == expected


def test_matrix_takes_the_host_leg_and_names_the_rest() -> None:
    legs = lg.matrix_legs(
        {
            "matrix": {
                "os": ["ubuntu-latest", "macos-14", "windows-2022"],
                "py": ["3.12"],
            }
        }
    )
    chosen, others = lg.pick_leg(legs, "${{ matrix.os }}", "macOS")
    assert chosen == {"os": "macos-14", "py": "3.12"}
    assert len(others) == 2
    legs = lg.matrix_legs(
        {"matrix": {"a": [1, 2], "exclude": [{"a": 2}], "include": [{"a": 9}]}}
    )
    assert legs == [{"a": 1}, {"a": 9}]


def test_env_file_reader(tmp_path) -> None:
    f = tmp_path / "env"
    f.write_text("A=1\nB<<EOF\nline one\nline two\nEOF\nC=x=y\n", encoding="utf-8")
    assert lg._read_env_file(f) == {"A": "1", "B": "line one\nline two", "C": "x=y"}


# --- the drift guard ----------------------------------------------------------


def test_live_workflows_are_readable_in_full(workflows) -> None:
    """Every PR-triggered workflow: each job's `if:`, each filter output, each
    step. A workflow refactor the tool no longer reads fails here, not in a
    plan that silently came out short."""
    plans = lg.build_plan(workflows, [], BASE, host="Linux")
    assert {p.name for p in plans if p.considered} >= {
        "ci.yml",
        "changelog.yml",
        "wiki-lint.yml",
    }
    assert lg.audit(plans) == []
    ci = next(p for p in plans if p.name == "ci.yml")
    steps = [s for j in ci.jobs if not j.is_filter for s in j.steps]
    assert steps, "no ci.yml step was classified at all"
    assert {s.kind for s in steps} <= {"run", "skip"}


def _mutations() -> list[tuple[str, object]]:
    def bad_output_ref(wf: dict) -> None:
        wf["jobs"]["deny"]["if"] = "needs.changes.outputs.nosuch == 'true'"

    def miswired_output(wf: dict) -> None:
        wf["jobs"]["changes"]["outputs"]["code"] = "${{ steps.filter.outputs.cdoe }}"

    def stepless_step(wf: dict) -> None:
        wf["jobs"]["repo-gates"]["steps"].append({"name": "neither run nor uses"})

    def unmodelled_filter_option(wf: dict) -> None:
        step = next(
            s for s in wf["jobs"]["changes"]["steps"] if s.get("id") == "filter"
        )
        step["with"]["predicate-quantifier"] = "every"

    def unknown_context(wf: dict) -> None:
        wf["jobs"]["test"]["if"] = "mystery.value == 'x'"

    def unknown_function(wf: dict) -> None:
        wf["jobs"]["rust"]["steps"][3]["if"] = "somethingNew()"

    def undecidable_job_if(wf: dict) -> None:
        wf["jobs"]["docs"]["if"] = "github.event.pull_request.draft == false"

    return [
        (f.__name__, f)
        for f in (
            bad_output_ref,
            miswired_output,
            stepless_step,
            unmodelled_filter_option,
            unknown_context,
            unknown_function,
            undecidable_job_if,
        )
    ]


@pytest.mark.parametrize(("name", "mutate"), _mutations())
def test_drift_guard_goes_red_on_a_shape_it_cannot_read(
    workflows, name: str, mutate
) -> None:
    """The guard above, proved able to fail: each mutation is a real way a
    ci.yml refactor could leave the tool reading less than CI runs."""
    mutated = copy.deepcopy(workflows)
    mutate(mutated["ci.yml"])
    problems = lg.audit(lg.build_plan(mutated, [], BASE, host="Linux"))
    assert problems, f"{name}: the drift guard stayed green"
    assert all(p.startswith("ci.yml") for p in problems), problems


def test_every_run_says_what_it_skipped(capsys) -> None:
    """The repo rule: a gate that drops input says what it dropped, pass or fail."""
    assert lg.main(["--paths", "ags-wiki/start-here.md"]) == 0
    out = capsys.readouterr().out
    assert "skipped: " in out
    assert "actions/checkout" in out
    assert "not on pull_request, not considered" in out


def test_an_unreadable_workflow_fails_the_plan(monkeypatch, workflows, capsys) -> None:
    mutated = copy.deepcopy(workflows)
    mutated["ci.yml"]["jobs"]["test"]["if"] = "mystery.value"
    monkeypatch.setattr(lg, "load_workflows", lambda: mutated)
    assert lg.main(["--paths", "x"]) == lg.EXIT_UNREADABLE
    assert "UNREADABLE" in capsys.readouterr().err


# --- --run --------------------------------------------------------------------


def test_run_reports_real_exit_codes_and_continues(monkeypatch, tmp_path, capsys):
    """A failed step is reported with its own exit code, the rest still run,
    `$GITHUB_ENV` carries to later steps, and `failure()` is decided at run
    time. A synthetic workflow, so nothing of the repo's is executed."""
    monkeypatch.setattr(lg, "OUT", tmp_path / "out")
    workflow = {
        "on": {"pull_request": None},
        "jobs": {
            "j": {
                "runs-on": "ubuntu-latest",
                "steps": [
                    {"name": "set", "run": 'echo "X=1" >> "$GITHUB_ENV"'},
                    {"name": "read", "run": 'test "$X" = 1'},
                    {"name": "fails", "run": "exit 3"},
                    {"name": "after", "run": "true"},
                    {"name": "on failure", "if": "failure()", "run": "true"},
                    {"name": "on success", "if": "success()", "run": "true"},
                ],
            }
        },
    }
    plans = lg.build_plan({"w.yml": workflow}, ["x"], BASE, host="Linux")
    assert lg.audit(plans) == []
    changes = lg.Changes(base=BASE, committed=["x"], synthetic=True)
    assert lg.execute(plans, changes) == 1
    out = capsys.readouterr().out
    rows = [line.split() for line in out.split("summary:")[1].splitlines()]
    exits = [r[0] for r in rows if len(r) > 1 and r[1] == "w.yml/j"]
    assert exits == ["0", "0", "3", "0", "0", "skip"]
    assert "1 failed" in out


# --- --skip-job (#1426) ---------------------------------------------------------


def test_skip_job_leaves_the_job_out_and_names_it_in_the_plan(capsys) -> None:
    """A job left out by hand is named on every run, so a green summary cannot
    be read as covering it."""
    argv = ["--paths", "ags-wiki/start-here.md", "--skip-job", "repo-gates"]
    assert lg.main(argv) == 0
    out = capsys.readouterr().out
    assert "skipped by --skip-job: 1 job(s): ci.yml/repo-gates" in out
    assert "[ci.yml/repo-gates]" not in out


def test_skip_job_is_repeatable_and_composes_with_job(workflows) -> None:
    plans = lg.build_plan(workflows, [".github/workflows/ci.yml"], BASE, host="Linux")
    assert lg.limit_to_jobs(plans, ["python"]) == []
    assert lg.skip_jobs(plans, ["build-ext", "ci.yml/python"]) == []
    kept = {
        j.label for p in plans for j in p.jobs if not j.excluded and not j.is_filter
    }
    assert kept == set()
    assert {j.label for p in plans for j in p.jobs if j.skipped_by_name} == {
        "ci.yml/build-ext",
        "ci.yml/python",
    }
    assert lg.skip_jobs(plans, ["no-such-job"]) == ["no-such-job"]


def test_skip_job_naming_an_unknown_job_is_refused(capsys) -> None:
    assert lg.main(["--paths", "x", "--skip-job", "no-such-job"]) == 2
    assert "no job named ['no-such-job']" in capsys.readouterr().err


def test_a_skipped_job_the_diff_never_selected_is_still_named(capsys) -> None:
    argv = ["--paths", "ags-wiki/start-here.md", "--skip-job", "docs"]
    assert lg.main(argv) == 0
    assert "ci.yml/docs (not selected by this diff)" in capsys.readouterr().out


def test_a_run_repeats_what_it_left_out_at_the_foot(monkeypatch, tmp_path, capsys):
    monkeypatch.setattr(lg, "OUT", tmp_path / "out")
    workflow = {
        "on": {"pull_request": None},
        "jobs": {
            "a": {"runs-on": "ubuntu-latest", "steps": [{"name": "s", "run": "true"}]},
            "b": {
                "runs-on": "ubuntu-latest",
                "steps": [{"name": "s", "run": "exit 9"}],
            },
        },
    }
    plans = lg.build_plan({"w.yml": workflow}, ["x"], BASE, host="Linux")
    assert lg.skip_jobs(plans, ["b"]) == []
    changes = lg.Changes(base=BASE, committed=["x"], synthetic=True)
    assert lg.execute(plans, changes) == 0  # `b` never ran, so its exit 9 never counted
    assert "left out by --skip-job: w.yml/b" in capsys.readouterr().out


# --- the docs toolchain pre-check (#1426) ---------------------------------------


def _docs_workflow() -> dict:
    return {
        "on": {"pull_request": None},
        "jobs": {
            "docs": {
                "runs-on": "ubuntu-latest",
                "steps": [
                    {"name": "provision", "run": "uv sync --group docs"},
                    {"name": "build", "run": "uv run --no-sync mkdocs build --strict"},
                ],
            }
        },
    }


def test_missing_docs_toolchain_names_the_install_command(monkeypatch) -> None:
    monkeypatch.setattr(lg, "docs_toolchain_present", lambda: False)
    plans = lg.build_plan({"w.yml": _docs_workflow()}, ["x"], BASE, host="Linux")
    install, held = lg.docs_toolchain_gap(plans)
    assert install == "uv sync --group docs"
    assert [s.name for _, s in held] == ["build"]


def test_a_plan_says_the_docs_toolchain_is_missing(monkeypatch, capsys) -> None:
    monkeypatch.setattr(lg, "docs_toolchain_present", lambda: False)
    lg.main(["--paths", "packages/laterite/python/laterite/_cli.py", "--job", "docs"])
    out = capsys.readouterr().out
    assert "DOCS TOOLCHAIN MISSING" in out
    assert "uv sync --group docs" in out


def test_a_present_docs_toolchain_says_nothing(monkeypatch) -> None:
    monkeypatch.setattr(lg, "docs_toolchain_present", lambda: True)
    plans = lg.build_plan({"w.yml": _docs_workflow()}, ["x"], BASE, host="Linux")
    assert lg.docs_toolchain_gap(plans) == ("", [])


def test_a_run_holds_the_mkdocs_steps_instead_of_failing_on_spawn(
    monkeypatch, tmp_path, capsys
) -> None:
    monkeypatch.setattr(lg, "OUT", tmp_path / "out")
    monkeypatch.setattr(lg, "docs_toolchain_present", lambda: False)
    plans = lg.build_plan({"w.yml": _docs_workflow()}, ["x"], BASE, host="Linux")
    install, held = lg.docs_toolchain_gap(plans)
    changes = lg.Changes(base=BASE, committed=["x"], synthetic=True)
    code = lg.execute(plans, changes, hold={id(s): install for _, s in held})
    out = capsys.readouterr().out
    assert code == 1  # a gate that never ran is not a pass
    assert "NOT RUN: toolchain missing; run `uv sync --group docs` first" in out
    assert "Failed to spawn" not in out
    assert "NOT A PASS: 1 step(s)" in out


def test_a_skipped_docs_job_needs_no_toolchain(monkeypatch, capsys) -> None:
    monkeypatch.setattr(lg, "docs_toolchain_present", lambda: False)
    argv = [
        "--paths",
        "packages/laterite/python/laterite/_cli.py",
        "--skip-job",
        "docs",
    ]
    lg.main(argv)
    assert "DOCS TOOLCHAIN MISSING" not in capsys.readouterr().out
