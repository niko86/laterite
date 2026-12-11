"""Which xcheck legs a pull request runs (#1440), and why.

A leg runs when its own binding's paths change. Every leg runs when a shared
path changes: the engine crates, the Rust binary, the cases, the comparator,
the emitters, the register or the workflow, and any path under the package
trees that no binding claims. Pushes and the nightly run every leg. The plan
says why for each leg, so the comparator can print a skipped leg's reason.
"""

from __future__ import annotations

import json

import pytest
from _tools import load_tool

plan_tool = load_tool("leg_plan")

EVERY_LEG = {
    "rust-leaf",
    "rust-facade",
    "cli-native",
    "python",
    "python-compat",
    "cli-uvx",
    "node",
    "cli-npx",
    "wasm-engine",
}


def _runs(event: str, changed: list[str]) -> set[str]:
    plan = plan_tool.plan(event, changed)
    assert set(plan["legs"]) == EVERY_LEG, "the plan names every leg"
    return {leg for leg, p in plan["legs"].items() if p["run"]}


ALWAYS = {"rust-leaf", "rust-facade", "cli-native"}


def test_a_node_only_change_runs_the_node_legs() -> None:
    assert _runs(
        "pull_request", ["rust-packages/laterite-node/ts/cli.ts"]
    ) == ALWAYS | {
        "node",
        "cli-npx",
    }


def test_a_python_only_change_runs_the_python_legs() -> None:
    changed = [
        "packages/laterite/python/laterite/_cli.py",
        "rust-packages/laterite-py/src/lib.rs",
    ]
    assert _runs("pull_request", changed) == ALWAYS | {
        "python",
        "python-compat",
        "cli-uvx",
    }


def test_a_browser_engine_change_runs_the_wasm_leg() -> None:
    assert _runs("pull_request", ["rust-packages/laterite-ags4-wasm/src/read.rs"]) == (
        ALWAYS | {"wasm-engine"}
    )


@pytest.mark.parametrize(
    "path",
    [
        "rust-packages/laterite-ags4-core/src/ags4_codec.rs",  # an engine crate
        "rust-packages/laterite-cli/src/main.rs",  # the Rust binary
        "rust-packages/laterite-ags4-xcheck/cases/refusal.json",  # the cases
        "rust-packages/laterite-ags4-xcheck/src/bin/xcheck.rs",  # the comparator
        "tools/xcheck/emit_js.mjs",  # an emitter
        "surface-differences.json",  # the register
        ".github/workflows/ci.yml",  # the workflow
        "rust-packages/Cargo.lock",  # unmapped under rust-packages
        "packages/README.md",  # unmapped under packages
        "rust-packages/a-crate-added-tomorrow/src/lib.rs",
    ],
)
def test_a_shared_or_unmapped_path_runs_every_leg(path: str) -> None:
    assert _runs("pull_request", [path]) == EVERY_LEG


@pytest.mark.parametrize("event", ["push", "schedule", "workflow_dispatch"])
def test_a_run_that_is_not_a_pull_request_runs_every_leg(event: str) -> None:
    assert _runs(event, []) == EVERY_LEG


def test_a_skipped_leg_says_why_and_a_run_leg_names_its_path() -> None:
    plan = plan_tool.plan("pull_request", ["rust-packages/laterite-node/src/lib.rs"])
    assert "rust-packages/laterite-node/src/lib.rs" in plan["legs"]["node"]["why"]
    why = plan["legs"]["python"]["why"]
    assert "packages/laterite/" in why
    assert "rust-packages/laterite-py/" in why


def test_the_github_outputs_carry_each_binding_and_the_plan(tmp_path) -> None:
    out = tmp_path / "out"
    assert (
        plan_tool.main(
            [
                "--event",
                "pull_request",
                "--changed-json",
                json.dumps(["rust-packages/laterite-node/ts/cli.ts"]),
                "--github-output",
                str(out),
            ]
        )
        == 0
    )
    lines = dict(line.split("=", 1) for line in out.read_text().splitlines())
    assert lines["python"] == "false"
    assert lines["node"] == "true"
    assert lines["wasm"] == "false"
    assert json.loads(lines["plan"])["legs"]["cli-npx"]["run"] is True


def test_a_malformed_change_list_runs_every_leg() -> None:
    """The filter's output is the input. If it cannot be read, the safe side
    is every leg, said so, never no legs."""
    plan = plan_tool.plan_from_json("pull_request", "not json")
    assert {leg for leg, p in plan["legs"].items() if p["run"]} == EVERY_LEG
    assert "could not be read" in plan["legs"]["node"]["why"]
