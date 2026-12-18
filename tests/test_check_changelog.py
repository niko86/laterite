"""Which manifest table moved, not which file changed.

`check_changelog.py` decides whether a PR touched a shipped surface. It used to
decide by PATH alone, which fired on dev-tooling bumps that change nothing a
consumer receives — `globals` in laterite-node (#233), `ruff`/`ty`/`marimo` in the
root pyproject (#236). Both were waved through with `no-changelog`, and that
label only works while applying it stays a deliberate act.

The risk in fixing it is the opposite one: a classifier that is too generous
silently stops asking for entries. So the cases below are weighted toward the
directions that must NOT relax — an unknown section, an unparseable manifest, a
one-sided file — because those are the ones that fail quietly if wrong.

The gate's own history is the argument for testing it: it exists because
#178-#182 merged with an empty `[Unreleased]` and nothing looked.
"""

from __future__ import annotations

import json
import sys
from typing import TYPE_CHECKING

import pytest
from _tools import load_tool

if TYPE_CHECKING:
    from pathlib import Path

cc = load_tool("check_changelog")


# --- routing ------------------------------------------------------------------


@pytest.mark.parametrize(
    ("path", "kind"),
    [
        ("pyproject.toml", "pyproject.toml"),
        ("packages/laterite/pyproject.toml", "pyproject.toml"),
        ("rust-packages/Cargo.toml", "Cargo.toml"),
        ("rust-packages/laterite-ags4-core/Cargo.toml", "Cargo.toml"),
        ("rust-packages/laterite-node/package.json", "package.json"),
        ("rust-packages/laterite-ags4-core/src/lib.rs", None),
        ("packages/laterite/python/laterite/__init__.py", None),
    ],
)
def test_manifest_kind(path: str, kind: str | None) -> None:
    assert cc.manifest_kind(path) == kind


@pytest.mark.parametrize(
    ("path", "follows"),
    [
        ("rust-packages/laterite-node/package-lock.json", True),
        ("uv.lock", True),
        ("web/pnpm-lock.yaml", True),
        # NOT a follower — see below.
        ("rust-packages/Cargo.lock", False),
        ("rust-packages/Cargo.toml", False),
        ("rust-packages/laterite-node/package.json", False),
    ],
)
def test_lock_follows_manifest(path: str, *, follows: bool) -> None:
    assert cc.lock_follows_manifest(path) is follows


def test_cargo_lock_ships_on_its_own() -> None:
    """#237 changed `rust-packages/Cargo.lock` and NOTHING else — the manifest
    range already admitted the new versions — while bumping napi 3.11 -> 3.12,
    which is compiled into the published addon.

    Treating every lock as a follower (as the issue originally proposed) would
    have passed that PR with no entry and no label. `Cargo.lock` decides what is
    COMPILED into the artefacts this repo ships; npm and uv consumers resolve
    their own tree from the published ranges, so those locks are ours alone.
    """
    assert cc.is_shipped_lockfile("rust-packages/Cargo.lock") is True
    assert cc.lock_follows_manifest("rust-packages/Cargo.lock") is False
    assert cc.shipped("rust-packages/Cargo.lock") is True

    for ours in ("rust-packages/laterite-node/package-lock.json", "uv.lock"):
        assert cc.is_shipped_lockfile(ours) is False


# --- `tool.*` must not share a verdict ----------------------------------------


def test_tool_subtables_are_distinguished() -> None:
    """`[tool.ruff]` and `[tool.maturin]` are both under `tool`; collapsing them
    would let a wheel-build change ride in on a linter bump."""
    before = {"tool": {"ruff": {"line-length": 88}, "maturin": {"features": ["a"]}}}
    after = {"tool": {"ruff": {"line-length": 100}, "maturin": {"features": ["a"]}}}
    assert cc.changed_sections(before, after) == {"tool.ruff"}

    after2 = {"tool": {"ruff": {"line-length": 88}, "maturin": {"features": ["b"]}}}
    assert cc.changed_sections(before, after2) == {"tool.maturin"}


# --- pyproject ----------------------------------------------------------------

_PY_BASE = """\
[project]
name = "laterite"
dependencies = ["polars>=1", "duckdb>=1"]

[dependency-groups]
dev = ["ruff==0.1.0", "ty==0.0.65"]

[tool.ruff]
line-length = 88
"""


def test_dependency_group_bump_is_dev_only() -> None:
    """#236: marimo/hypothesis/ruff/ty all live in `[dependency-groups]`."""
    after = _PY_BASE.replace("ruff==0.1.0", "ruff==0.2.0")
    assert cc.dev_only_change("pyproject.toml", _PY_BASE, after) is True


def test_project_dependencies_change_is_shipped() -> None:
    """The dep-shape split is a user-visible contract (ags-wiki/tools/laterite.md)."""
    after = _PY_BASE.replace('"polars>=1"', '"polars>=2"')
    assert cc.dev_only_change("pyproject.toml", _PY_BASE, after) is False


def test_requires_python_change_is_shipped() -> None:
    after = _PY_BASE.replace(
        "[dependency-groups]", 'requires-python = ">=3.13"\n\n[dependency-groups]'
    )
    assert cc.dev_only_change("pyproject.toml", _PY_BASE, after) is False


def test_a_mixed_change_is_shipped() -> None:
    """One shipped section among dev ones must not be masked by the majority."""
    after = _PY_BASE.replace("ruff==0.1.0", "ruff==0.2.0").replace(
        '"polars>=1"', '"polars>=2"'
    )
    assert cc.dev_only_change("pyproject.toml", _PY_BASE, after) is False


def test_an_unrecognised_tool_table_is_shipped() -> None:
    """Unknown must never buy silence — `[tool.maturin]` decides how the wheel
    is built, and nothing in the allowlist covers it."""
    after = _PY_BASE + '\n[tool.maturin]\nfeatures = ["pyo3/abi3"]\n'
    assert cc.dev_only_change("pyproject.toml", _PY_BASE, after) is False


def test_no_change_at_all_is_not_dev_only() -> None:
    """An identical manifest has moved no dev section; it must not report as one
    (the caller would otherwise list an untouched file as 'set aside')."""
    assert cc.dev_only_change("pyproject.toml", _PY_BASE, _PY_BASE) is False


# --- Cargo.toml ---------------------------------------------------------------

_CARGO = """\
[package]
name = "laterite-ags4-core"
version = "0.9.0"

[dependencies]
memchr = "2.7"

[dev-dependencies]
proptest = "1.5"
"""


def test_cargo_dev_dependencies_are_dev_only() -> None:
    after = _CARGO.replace('proptest = "1.5"', 'proptest = "1.6"')
    assert cc.dev_only_change("Cargo.toml", _CARGO, after) is True


def test_cargo_dependencies_are_shipped() -> None:
    after = _CARGO.replace('memchr = "2.7"', 'memchr = "2.8"')
    assert cc.dev_only_change("Cargo.toml", _CARGO, after) is False


def test_workspace_dependencies_are_shipped() -> None:
    """`[workspace.dependencies]` is where the real versions live, and it sits
    under `workspace` — so a bump there stays shipped while a crate's own
    `[dev-dependencies]` does not. (#237 moved only the lock, not this table;
    `test_cargo_lock_ships_on_its_own` is the one that covers that case.)"""
    before = '[workspace.dependencies]\nnapi = "3.11"\n'
    after = '[workspace.dependencies]\nnapi = "3.12"\n'
    assert cc.dev_only_change("Cargo.toml", before, after) is False


# --- package.json -------------------------------------------------------------

_PKG = """\
{
  "name": "laterite",
  "version": "0.10.1",
  "dependencies": { "apache-arrow": "^21" },
  "devDependencies": { "globals": "14.0.0", "eslint": "^10" }
}
"""


def test_dev_dependencies_bump_is_dev_only() -> None:
    """#233: `globals` 14 -> 17 is an eslint devDependency; the package's only
    runtime dependency is apache-arrow."""
    after = _PKG.replace('"globals": "14.0.0"', '"globals": "17.8.0"')
    assert cc.dev_only_change("package.json", _PKG, after) is True


def test_runtime_dependencies_bump_is_shipped() -> None:
    after = _PKG.replace('"apache-arrow": "^21"', '"apache-arrow": "^22"')
    assert cc.dev_only_change("package.json", _PKG, after) is False


@pytest.mark.parametrize("key", ["overrides", "optionalDependencies", "scripts"])
def test_other_top_level_keys_are_shipped(key: str) -> None:
    """`overrides` and `optionalDependencies` both change the installed tree."""
    after = _PKG.replace(
        '"name": "laterite",', f'"name": "laterite",\n  "{key}": {{}},'
    )
    assert cc.dev_only_change("package.json", _PKG, after) is False


def test_version_bump_is_shipped() -> None:
    after = _PKG.replace('"0.10.1"', '"0.10.2"')
    assert cc.dev_only_change("package.json", _PKG, after) is False


# --- failing closed -----------------------------------------------------------


@pytest.mark.parametrize(
    ("before", "after"),
    [
        (None, _PY_BASE),  # added
        (_PY_BASE, None),  # deleted
        (None, None),
    ],
)
def test_a_one_sided_manifest_is_shipped(before: str | None, after: str | None) -> None:
    """The gate cannot compare what isn't there, so it must not claim to have."""
    assert cc.dev_only_change("pyproject.toml", before, after) is False


@pytest.mark.parametrize(
    ("kind", "before", "after"),
    [
        ("pyproject.toml", _PY_BASE, "[project\nbroken = "),
        ("pyproject.toml", "not : valid = toml [[", _PY_BASE),
        ("package.json", _PKG, "{ not json"),
        ("Cargo.toml", _CARGO, "[[[["),
    ],
)
def test_an_unparseable_manifest_is_shipped(kind: str, before: str, after: str) -> None:
    """A manifest the gate cannot read is a manifest it has not checked — the
    same principle it already applies to an unreachable base ref."""
    assert cc.dev_only_change(kind, before, after) is False


# --- the shipped() path layer still holds -------------------------------------


@pytest.mark.parametrize(
    "path",
    [
        "rust-packages/laterite-ags4-core/src/lib.rs",
        "packages/laterite/python/laterite/__init__.py",
        "web/src/App.tsx",
        "pyproject.toml",
    ],
)
def test_shipped_paths(path: str) -> None:
    assert cc.shipped(path) is True


@pytest.mark.parametrize(
    "path",
    [
        "tools/check_changelog.py",
        ".github/workflows/ci.yml",
        "ags-wiki/start-here.md",
        "rust-packages/laterite-ags4-core/tests/roundtrip.rs",
        "rust-packages/laterite-node/README.md",
        "web/docs-site/index.md",
    ],
)
def test_unshipped_paths(path: str) -> None:
    assert cc.shipped(path) is False


# --- the bot waiver: a version move on something already declared -------------
#
# Dependabot can neither write an entry nor apply `no-changelog`, so before this
# every weekly PR touching `[project] dependencies` sat red waiting for a human.
# The tests below are weighted the same way as the ones above: toward the
# directions that must NOT relax, because a waiver that over-fires is a gate that
# quietly stopped covering the thing it was built for.


@pytest.mark.parametrize(
    ("before", "after", "name"),
    [
        ("polars>=1.43.1", "polars>=1.43.2", "polars"),
        ("pandas<3", "pandas<4", "pandas"),
        ("laterite[compat]", "laterite[compat,pyarrow]", "laterite"),
        # Cargo and npm put the name in the KEY, so the value names nothing.
        ("1.0", "1.1", ""),
        ("^9.39.5", "^10.0.1", ""),
        (">=1.43.1", ">=1.43.2", ""),
    ],
)
def test_requirement_name(before: str, after: str, name: str) -> None:
    assert cc.requirement_name(before) == name
    assert cc.requirement_name(after) == name


def test_a_floor_bump_is_bumps_only() -> None:
    after = _PY_BASE.replace('"polars>=1"', '"polars>=2"')
    assert cc.bumps_only("pyproject.toml", _PY_BASE, after) == [
        "project.dependencies.0: polars>=1 -> polars>=2"
    ]


def test_a_dev_group_bump_is_bumps_only_too() -> None:
    """The waiver does not care which table moved — `dev_only_change` already
    settles that question, and a PR mixing both (which #296 was) must not be
    disqualified just because one of its bumps was a dev one."""
    after = _PY_BASE.replace("ruff==0.1.0", "ruff==0.2.0")
    assert cc.bumps_only("pyproject.toml", _PY_BASE, after) == [
        "dependency-groups.dev.0: ruff==0.1.0 -> ruff==0.2.0"
    ]


def test_a_new_dependency_is_not_a_bump() -> None:
    """Adding a dependency changes what `pip install laterite` pulls. The key
    set moves, so it fails closed."""
    after = _PY_BASE.replace(
        'dependencies = ["polars>=1", "duckdb>=1"]',
        'dependencies = ["polars>=1", "duckdb>=1", "pyarrow>=25"]',
    )
    assert cc.bumps_only("pyproject.toml", _PY_BASE, after) is None


def test_a_dropped_dependency_is_not_a_bump() -> None:
    after = _PY_BASE.replace(
        'dependencies = ["polars>=1", "duckdb>=1"]', 'dependencies = ["polars>=1"]'
    )
    assert cc.bumps_only("pyproject.toml", _PY_BASE, after) is None


def test_a_swapped_requirement_is_not_a_bump() -> None:
    """Same key, same shape, different package — the name comparison is what
    stops a same-index substitution reading as a version move."""
    after = _PY_BASE.replace('"polars>=1"', '"pandas>=1"')
    assert cc.bumps_only("pyproject.toml", _PY_BASE, after) is None


def test_a_reordered_list_is_not_a_bump() -> None:
    """Indices are the keys, deliberately: a reorder we cannot explain should
    ask rather than shrug."""
    after = _PY_BASE.replace(
        'dependencies = ["polars>=1", "duckdb>=1"]',
        'dependencies = ["duckdb>=1", "polars>=1"]',
    )
    assert cc.bumps_only("pyproject.toml", _PY_BASE, after) is None


def test_a_non_string_move_is_not_a_bump() -> None:
    """`requires-python`, a `line-length`, a bool toggle — none of these is a
    dependency, and none should be waived on a bot's say-so."""
    after = _PY_BASE.replace("line-length = 88", "line-length = 100")
    assert cc.bumps_only("pyproject.toml", _PY_BASE, after) is None


@pytest.mark.parametrize(
    ("before", "after"),
    [(None, _PY_BASE), (_PY_BASE, None), (_PY_BASE, "not : valid = toml [[")],
)
def test_bumps_only_fails_closed(before: str | None, after: str | None) -> None:
    """Same principle as `dev_only_change`: a manifest the gate cannot read is a
    manifest it has not checked."""
    assert cc.bumps_only("pyproject.toml", before, after) is None


def test_cargo_lock_is_not_classifiable_so_it_can_never_be_waived() -> None:
    """The load-bearing exclusion, asserted at the layer that enforces it.

    `Cargo.lock` decides what is COMPILED into the wheel, the addon, `lat` and
    the wasm — #237 bumped napi 3.11 -> 3.12 in the lock alone. It is neither a
    following lockfile nor a known manifest kind, which is exactly what makes
    the waiver skip it: there is no `bumps_only` verdict to be had.
    """
    assert cc.lock_follows_manifest("rust-packages/Cargo.lock") is False
    assert cc.manifest_kind("rust-packages/Cargo.lock") is None
    assert cc.is_shipped_lockfile("rust-packages/Cargo.lock") is True


def test_a_source_file_is_not_classifiable_either() -> None:
    """#232: a `@napi-rs/cli` bump whose regenerated loader gained error chaining
    and a new env var. The manifest was dev-only; the loader was not."""
    assert cc.manifest_kind("rust-packages/laterite-node/index.js") is None
    assert cc.manifest_kind("packages/laterite/python/laterite/__init__.py") is None


def test_only_the_two_bot_actors_qualify() -> None:
    """The actor comes from the event payload, not the branch, so it cannot be
    forged — but the set is still worth pinning, since widening it is how a
    waiver like this stops being narrow."""
    assert set(cc._BOT_ACTORS) == {"dependabot[bot]", "app/dependabot"}
    assert "niko86" not in cc._BOT_ACTORS


# --- a breaking entry and a `!` subject say the same thing (#1352) ------------
#
# Twice in one queue a breaking change was filed without `!` on its subject, or a
# `!` subject without the entry saying so, and both were caught by hand. These
# drive `main()` end to end over a faked git, so they exercise the same path CI
# does: the subject source (the PR title, or the branch's commit subjects), the
# entries counted, and the verdict.

_SHIPPED = "rust-packages/laterite-ags4-core/src/lib.rs"
_BASE_LOG: dict = {
    "unreleased": {
        "added": [{"text": "an earlier entry"}],
        "changed": [{"text": "**Breaking:** an earlier break", "breaking": True}],
    },
    "releases": [{"version": "0.17.0"}],
}


def _with(extra: dict | None = None, **blocks: list[dict]) -> dict:
    """The base log plus new entries per category, optionally overriding keys."""
    data = json.loads(json.dumps(_BASE_LOG))
    for cat, items in blocks.items():
        data["unreleased"].setdefault(cat, []).extend(items)
    data.update(extra or {})
    return data


_BREAKING = {"text": "**Breaking:** callers must pass the flag", "breaking": True}
_PLAIN = {"text": "**A new flag.** It does a thing."}


def _run(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
    head: dict,
    *argv: str,
    subjects: tuple[str, ...] = ("chore: unrelated",),
    changed: tuple[str, ...] = (_SHIPPED,),
) -> list[tuple[str, ...]]:
    """Run `main()` with git answered from memory. Returns the git calls made."""
    calls: list[tuple[str, ...]] = []

    def fake_git(*args: str) -> str:
        calls.append(args)
        answers = {
            "rev-parse": "b" * 40 + "\n",
            "merge-base": "m" * 40 + "\n",
            "diff": "".join(f"{p}\n" for p in changed),
            "log": "".join(f"{s}\n" for s in subjects),
            "show": json.dumps(_BASE_LOG),
        }
        return answers[args[0]]

    monkeypatch.setattr(cc, "_git", fake_git)
    path = tmp_path / "changelog.json"
    path.write_text(json.dumps(head))
    monkeypatch.setattr(cc, "JSON_PATH", path)
    monkeypatch.setattr(
        sys, "argv", ["check_changelog.py", "--base", "origin/main", *argv]
    )
    cc.main()
    return calls


def _fails(monkeypatch, tmp_path, head, *argv, **kw) -> int | str | None:
    with pytest.raises(SystemExit) as exc:
        _run(monkeypatch, tmp_path, head, *argv, **kw)
    return exc.value.code


@pytest.mark.parametrize(
    ("subject", "bang"),
    [
        ("fix!: a refusal exits 6", True),
        ("fix(rust)!: a refusal exits 6", True),
        ("feat(merge)!: on_type_clash is a ladder", True),
        ("fix: a refusal exits 6", False),
        ("fix(rust): a refusal exits 6", False),
        ("docs: why fix!: is breaking", False),  # a `!:` later in the text
        ("release: 0.17.0", False),
        ("", False),
    ],
)
def test_has_bang(subject: str, *, bang: bool) -> None:
    assert cc.has_bang(subject) is bang


def test_a_breaking_entry_with_a_bang_title_passes(
    monkeypatch, tmp_path, capsys
) -> None:
    title = "fix(rust)!: callers must pass the flag (#1)"
    _run(monkeypatch, tmp_path, _with(changed=[_BREAKING]), "--title", title)
    out = capsys.readouterr().out
    assert title in out
    assert "1 new breaking" in out


def test_a_breaking_entry_without_a_bang_fails_naming_both(
    monkeypatch, tmp_path, capsys
) -> None:
    title = "fix(rust): callers must pass the flag (#1)"
    code = _fails(monkeypatch, tmp_path, _with(changed=[_BREAKING]), "--title", title)
    err = capsys.readouterr().err
    assert code == 1
    assert title in err
    assert "callers must pass the flag" in err
    assert "!" in err


def test_a_bang_title_without_a_breaking_entry_fails(
    monkeypatch, tmp_path, capsys
) -> None:
    title = "feat!: a new flag (#1)"
    code = _fails(monkeypatch, tmp_path, _with(added=[_PLAIN]), "--title", title)
    err = capsys.readouterr().err
    assert code == 1
    assert title in err
    assert '"breaking": true' in err


def test_neither_passes(monkeypatch, tmp_path, capsys) -> None:
    _run(monkeypatch, tmp_path, _with(added=[_PLAIN]), "--title", "feat: a flag")
    out = capsys.readouterr().out
    assert "feat: a flag" in out
    assert "0 new breaking" in out


def test_local_mode_reads_the_branch_commit_subjects(
    monkeypatch, tmp_path, capsys
) -> None:
    """No PR title outside CI, so the branch's own subjects stand in, and any
    one of them carrying `!` counts."""
    calls = _run(
        monkeypatch,
        tmp_path,
        _with(changed=[_BREAKING]),
        subjects=("test: cover it", "fix(core)!: callers must pass the flag"),
    )
    assert ("log", "--format=%s", f"{'m' * 40}..HEAD") in calls
    out = capsys.readouterr().out
    assert "2 commit subject(s)" in out
    assert "fix(core)!: callers must pass the flag" in out


def test_local_mode_without_a_bang_fails(monkeypatch, tmp_path, capsys) -> None:
    code = _fails(
        monkeypatch,
        tmp_path,
        _with(changed=[_BREAKING]),
        subjects=("test: cover it", "fix(core): callers must pass the flag"),
    )
    err = capsys.readouterr().err
    assert code == 1
    assert "fix(core): callers must pass the flag" in err
    assert "callers must pass the flag" in err


def test_an_empty_title_is_an_error_not_a_skip(monkeypatch, tmp_path) -> None:
    """CI passes the PR title; an empty one means the event had no PR (a manual
    dispatch) and the gate has nothing to compare, so it must not go green."""
    assert _fails(monkeypatch, tmp_path, _with(added=[_PLAIN]), "--title", "") == 2


def test_an_edited_breaking_entry_is_not_a_new_break(
    monkeypatch, tmp_path, capsys
) -> None:
    """Entries carry no ID, so an edit reads as one text gone and one arrived.
    Netting the two keeps a wording fix to an earlier break from demanding `!`
    of a PR that breaks nothing — and keeps it from satisfying one that does."""
    head = _with(added=[_PLAIN])
    head["unreleased"]["changed"][0]["text"] = (
        "**Breaking:** an earlier break, reworded"
    )
    _run(monkeypatch, tmp_path, head, "--title", "docs: reword an entry")
    out = capsys.readouterr().out
    assert "1 earlier breaking entry/entries edited or removed (net 0)" in out

    code = _fails(monkeypatch, tmp_path, head, "--title", "docs!: reword an entry")
    assert code == 1


def test_the_no_changelog_label_does_not_waive_a_bang(
    monkeypatch, tmp_path, capsys
) -> None:
    """The label says there is nothing to declare; a `!` says there is. A break
    with no entry is the #178-#182 failure this gate was built for."""
    code = _fails(
        monkeypatch, tmp_path, _BASE_LOG, "--allow-empty", "--title", "fix!: x"
    )
    assert code == 1
    # ...while a label with no `!` still passes exactly as before.
    _run(monkeypatch, tmp_path, _BASE_LOG, "--allow-empty", "--title", "fix: x")
    assert "SKIPPED by the `no-changelog` label" in capsys.readouterr().out


def test_a_bang_on_a_tooling_only_pr_still_needs_its_entry(
    monkeypatch, tmp_path
) -> None:
    """The entry gate stands down when nothing shipped; the cross-check does not,
    because a `!` subject is a claim about the change whatever it touched."""
    code = _fails(
        monkeypatch,
        tmp_path,
        _BASE_LOG,
        "--title",
        "chore!: x",
        changed=("tools/x.py",),
    )
    assert code == 1


def test_a_release_roll_skips_the_cross_check_and_says_so(
    monkeypatch, tmp_path, capsys
) -> None:
    """A roll moves every queued entry, breaking ones included, into the new
    version block; its `release:` subject is not a claim about them."""
    head = {
        "unreleased": {},
        "releases": [{"version": "0.18.0", **_BASE_LOG["unreleased"]}],
    }
    _run(monkeypatch, tmp_path, head, "--title", "release: 0.18.0")
    out = capsys.readouterr().out
    assert "breaking cross-check SKIPPED" in out
    assert "rolls a release" in out
