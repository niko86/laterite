"""The feature-coverage gate: a declared feature the workspace tests leave off is red.

`tools/check_feature_coverage.py` reads the `cargo test (workspace)` step out of
ci.yml, resolves the features that step builds, and compares them with every
feature each tested crate declares. The `tui` tests of laterite-cli sat behind a
default-off feature that no test step turned on (#1415), as clippy had before
#1054. Every case is driven through the pure functions with doctored inputs:

  * the step's `--exclude` and `--features` are read from the workflow text, so
    the gate checks the command CI runs rather than a copy of it;
  * a declared feature that is neither resolved nor exempt fails the run;
  * an exemption that no longer applies fails too, so the list cannot rot;
  * every run, pass or fail, says what it did not check: the exempt features
    with their reasons, and the crates the step excludes.

Stdlib only, so it runs in the buildless subset beside the other tools tests.
"""

from __future__ import annotations

import pytest
from _tools import load_tool

STEP = """\
      - name: cargo test (workspace)
        working-directory: rust-packages
        run: |
          cargo test --workspace \\
            --exclude laterite-ags4-wasm \\
            --exclude laterite-py \\
            --features a/x,laterite-cli/tui

      - name: sccache stats
        run: cargo test --features never/read
"""


@pytest.fixture(scope="module")
def tool():
    return load_tool("check_feature_coverage")


def test_the_step_is_read_from_the_workflow(tool):
    excluded, features = tool.parse_step(STEP)
    assert excluded == ["laterite-ags4-wasm", "laterite-py"]
    assert features == ["a/x", "laterite-cli/tui"]


def test_a_workflow_without_the_step_is_refused(tool):
    with pytest.raises(SystemExit, match="cargo test \\(workspace\\)"):
        tool.parse_step("jobs: {}\n")


def test_cargo_tree_lines_union_per_workspace_crate(tool):
    lines = [
        "laterite-cli v0.18.0 (/repo/laterite-cli)|default,tui",
        "laterite-cli v0.18.0 (/repo/laterite-cli)|default (*)",
        "serde v1.0.0|derive,std",
        "a v0.1.0 (/repo/a)|",
    ]
    assert tool.parse_tree(lines) == {"laterite-cli": {"default", "tui"}, "a": set()}


def test_all_declared_features_resolved_passes_and_names_what_it_skipped(tool):
    ok, out = tool.report(
        declared={"a": {"x", "default"}, "b": set()},
        resolved={"a": {"x", "default"}, "b": set()},
        exempt={},
        excluded=["laterite-py"],
    )
    text = "\n".join(out)
    assert ok
    assert "2 crate(s), 1 feature(s) checked, 0 exempt" in text
    assert "not checked: laterite-py" in text


def test_a_feature_the_tests_leave_off_fails_and_says_where_to_add_it(tool):
    ok, out = tool.report(
        declared={"laterite-cli": {"tui"}},
        resolved={"laterite-cli": set()},
        exempt={},
        excluded=[],
    )
    text = "\n".join(out)
    assert not ok
    assert "laterite-cli/tui" in text
    assert "--features" in text


def test_an_exempt_feature_passes_and_its_reason_is_printed(tool):
    ok, out = tool.report(
        declared={"excel": {"wasm"}},
        resolved={"excel": set()},
        exempt={"excel/wasm": "inert on native"},
        excluded=[],
    )
    text = "\n".join(out)
    assert ok
    assert "excel/wasm: inert on native" in text


@pytest.mark.parametrize(
    ("declared", "resolved"),
    [
        ({"excel": {"wasm"}}, {"excel": {"wasm"}}),  # now covered
        ({"excel": set()}, {"excel": set()}),  # no longer declared
    ],
)
def test_an_exemption_that_no_longer_applies_fails(tool, declared, resolved):
    ok, out = tool.report(
        declared=declared,
        resolved=resolved,
        exempt={"excel/wasm": "inert on native"},
        excluded=[],
    )
    assert not ok
    assert any("excel/wasm" in line and "drop" in line for line in out)
