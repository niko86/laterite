# Sourced by run_python_ags4_tests.sh and parity-coverage.sh: where python-ags4's
# source (the parity oracle's tests/) lives.
#
# `$REPO_ROOT/../ags-python-library` is the sibling of THIS checkout, which from
# a worktree under `.claude/worktrees/` is a directory that never holds it, so
# the parity gate reported no tests (#1426). Order: an explicit PY_AGS4_ROOT
# (taken as given, never second-guessed), then beside the main checkout (the
# parent of the git common dir), then beside this checkout. Prints the first
# that has a `tests/` dir, and which one it chose on stderr; prints nothing
# when none does.
py_ags4_root() {
    local repo_root="$1" common cand
    if [ -n "${PY_AGS4_ROOT:-}" ]; then
        if [ -d "$PY_AGS4_ROOT/tests" ]; then
            echo "python-ags4 source: \$PY_AGS4_ROOT ($PY_AGS4_ROOT)" >&2
            (cd "$PY_AGS4_ROOT" && pwd)
        fi
        return 0
    fi
    common="$(git -C "$repo_root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
    for cand in "${common:+$(dirname "$common")/../ags-python-library}" "$repo_root/../ags-python-library"; do
        if [ -n "$cand" ] && [ -d "$cand/tests" ]; then
            echo "python-ags4 source: $(cd "$cand" && pwd)" >&2
            (cd "$cand" && pwd)
            return 0
        fi
    done
}
