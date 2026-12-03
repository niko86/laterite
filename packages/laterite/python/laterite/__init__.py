"""laterite — a Rust-backed AGS4 reader / writer / validator.

The engine is the clean-room ``laterite_ags4_validator`` Rust crate exposed via PyO3
(``laterite._laterite_native``), with a Python-owned in-memory **DuckDB**
engine on top: a parsed AGS4 file becomes born-typed DuckDB tables, and
``ags[code]`` / ``ags.sql(...)`` read them back as **polars** (default) or
**pandas** frames — both pyarrow-free.

For a literal ``python_ags4`` swap-in use ``from laterite import compat as
AGS4``. For the CLI use ``lat`` (byte-faithful to the Rust binary).
"""

from __future__ import annotations

import builtins
import dataclasses
import math
import os
import re
import warnings as _warnings
from collections.abc import Mapping
from pathlib import Path
from typing import TYPE_CHECKING, Any, Literal, Self, overload

import polars as pl

from . import _laterite_native as _native

# The 174 AGS4 typed-graph classes (`PROJ`, `LOCA`, …) live in the sibling
# `laterite.groups` submodule, keeping the four-letter codes out of this
# top-level namespace (which carries the read / validate / build API). Loaded
# here (under a private alias — several functions below take a `groups=` param)
# so `laterite.groups` resolves after a bare `import laterite`, like `registry`.
from . import groups as _groups  # noqa: F401
from ._errors import (
    Ags4Error,
    BadDictError,
    # Shadows the builtin in this module, which is what every bare
    # `FileNotFoundError` below means; the builtin is `builtins.FileNotFoundError`.
    # Public as `laterite.FileNotFoundError` but kept out of `__all__`, so that
    # `from laterite import *` cannot shadow the builtin in the caller's module.
    FileNotFoundError,
    MergeConflictError,
    MergeConflictKind,
    NotAgs4Error,
    StaleCertError,
    UnsupportedEditionError,
    WorldCheckRequiresSourceError,
    _NotACertError,
    _UnreadableCertError,
    raise_for,
)
from ._frames import ArrowStream, frame_from_arrow, materialize
from .registry import GROUPS as _GROUPS
from .registry import child_groups as _child_groups

if TYPE_CHECKING:
    from collections.abc import Callable, Container, Iterable

    import duckdb

#: The AGS Format Rule labels whose findings [`fix`][laterite.fix] can repair — the
#: valid values for ``fix(only=…, exclude=…)``. Kept in lock-step with the engine's
#: fixable set by ``test_fix_selection`` (which gates it against
#: [`fixable_rules`][laterite.fixable_rules], itself gated against the Rust
#: ``FIXABLE_RULE_LABELS``).
FixableRule = Literal["1", "2a", "4", "5", "6", "7", "8", "10a", "11a", "11b", "16"]

__all__ = [
    "Ags4Error",
    "Ags4File",
    "AgsQuery",
    "Backend",
    "BadDictError",
    "BuildMode",
    "BuildResult",
    "BuildSaved",
    "Edition",
    "FixResult",
    "FixableRule",
    "MergeConflictError",
    "MergeConflictKind",
    "MergeResult",
    "NotAgs4Error",
    "Report",
    "StaleCertError",
    "TranStamp",
    "UMode",
    "UnsupportedEditionError",
    "WorldCheckRequiresSourceError",
    "XnMode",
    "build_ags4",
    "build_ags4_unchecked",
    "dict_for",
    "diff",
    "editions",
    "engine_fingerprint",
    "engine_version",
    "fix",
    "fixable_rules",
    "from_excel",
    "list_rules",
    "merge",
    "read",
    "source",
    "to_duckdb",
    "to_excel",
    "validate",
]

# Frame backends `read(..., backend=)` / `ags[code]` can return. Both are
# pyarrow-free — polars via the Arrow capsule, pandas via DuckDB's NumPy
# `.df()`. Arrow tables are deliberately NOT offered here; reach for
# `ags.connection` (with your own pyarrow) if you want them.
_BACKENDS = ("polars", "pandas")

# XN read modes for `read(..., xn=)`. AGS XN ("numeric, may carry a non-numeric
# qualifier like NP / <5 / >100") is parsed byte-faithfully as a string by
# default; "numeric" gives a Float64 read-side view (qualifiers → null). A fuller
# bidirectional/typed XN treatment is future work (see issue tracker).
_XN_MODES = ("string", "numeric")

# U read modes for `read(..., u=)`. AGS U ("value with a variable format") is
# always a number, but its written form is the statement of its accuracy:
# `12.50` and `12.5` are different readings that one Float64 cannot tell apart.
# So the default keeps the text, for the same byte-faithful reason XN does, and
# "numeric" is the caller saying the value matters more than its precision.
_U_MODES = ("string", "numeric")

# How many not-found values an `.at()` warning names before it counts the rest:
# which ids are wrong is the point of the message, and a list of thousands is
# not a message.
_AT_NAMES_SHOWN = 10

# How DuckDB words a statement naming a table it does not hold. The engine's
# text is the only place that name is given: the exception carries no field.
_MISSING_TABLE = re.compile(r"Catalog Error: Table with name (.+) does not exist!")


def _any_of(tests: list[str]) -> str:
    """``tests`` OR-ed. Nested as a balanced tree, not a chain, so a long value
    list stays inside the engine's limit on how deep an expression may go."""
    if len(tests) < 2:
        return tests[0] if tests else "FALSE"
    half = len(tests) // 2
    return f"({_any_of(tests[:half])} OR {_any_of(tests[half:])})"


def _finite_double_select(cols: list[str]) -> str:
    """``* REPLACE (...)`` casting each of ``cols`` to DOUBLE, or ``*`` when
    there are none. A float cast reads ``nan`` and ``inf`` as numbers and rounds
    an over-large literal to infinity; neither XN nor U calls those a number, so
    they give null, as any other cell that is not a number does.
    ``isfinite(NULL)`` is NULL, so the CASE falls through for those too."""
    if not cols:
        return "*"
    replace = ", ".join(
        f'CASE WHEN isfinite(TRY_CAST("{c}" AS DOUBLE)) '
        f'THEN TRY_CAST("{c}" AS DOUBLE) END AS "{c}"'
        for c in cols
    )
    return f"* REPLACE ({replace})"


# Text that reads as a plain decimal number, with or without an exponent, and
# text that is digits alone. The engine's own cast accepts more (`inf`, `nan`,
# digit separators) and rounds a fraction given for a whole number; a match
# has to be an equality, so a number is read from text only inside these.
# laterite-node's `ts/subset.ts` holds the same two, and a test holds them equal.
_NUMBER = re.compile(r"^ *[+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)? *$")
_WHOLE = re.compile(r"^ *[+-]?[0-9]+ *$")


def _comparand(sql_type: str, value: object, unit: str) -> tuple[str, Any] | None:
    """How ``value`` is compared with a key column of engine type ``sql_type``
    declaring ``unit``: what it is compared as, and the value in that form.
    ``None`` where it cannot be compared, and so matches no row.

    This is the one statement of what a value matches, and laterite-node's
    ``comparand`` is the same statement for Node; one table of cases is run
    through both. The value is converted here, once, to the column's own type,
    so the engine only ever compares like with like: nothing is rounded, and
    there is no conversion of the engine's to fail.

    - A text column compares text as text, and a number with each cell that
      reads as a number (``_NUMBER``): ``101`` finds ``"101"``.
    - A ``DOUBLE`` or ``BIGINT`` column compares a number, or text that reads
      as one, as a number: ``"7"`` finds ``7``. ``7.5`` is no whole number, so
      no ``BIGINT`` cell.
    - A ``BOOLEAN`` column compares a boolean.
    - A ``TIMESTAMP`` or ``TIME`` column (a ``DT`` heading) compares text read
      as a cell of that column is (``dt_micros_for_unit``, the one reading of
      a ``DT`` cell), as the microseconds the column holds:
      ``"2024-01-02T00:00"`` finds a cell written ``2024-01-02``, and
      ``"10:30:15"`` no cell written ``10:30``. Text that does not read as
      one, or any other value, is no date or time.
    - Anything that is not text, a number or a boolean is compared with
      nothing.
    - ``engine`` is a column type with no rule here, which no AGS4 column is
      read as, left to the engine's own comparison."""
    if not isinstance(value, (str, int, float)):
        return None
    truth = isinstance(value, bool)

    def double(number: Any) -> tuple[str, Any] | None:
        try:
            number = float(number)
        except OverflowError:  # a whole number past the largest double
            return None
        return ("double", number) if math.isfinite(number) else None

    def bigint(number: int) -> tuple[str, Any] | None:
        return ("bigint", number) if -(2**63) <= number < 2**63 else None

    if sql_type == "VARCHAR":
        if isinstance(value, str):
            return ("text", value)
        return None if truth else double(value)
    if sql_type == "DOUBLE":
        if truth or (isinstance(value, str) and not _NUMBER.fullmatch(value)):
            return None
        return double(value)
    if sql_type == "BIGINT":
        if truth:
            return None
        if isinstance(value, int):
            return bigint(value)
        # Digits alone are read exactly, however many; any other spelling goes
        # through a double, which is exact for every whole number it can spell.
        if isinstance(value, str):
            if _WHOLE.fullmatch(value):
                return bigint(int(value))
            if not _NUMBER.fullmatch(value):
                return None
        number = float(value)
        return bigint(int(number)) if number.is_integer() else None
    if sql_type == "BOOLEAN":
        return ("boolean", value) if truth else None
    if sql_type in ("TIMESTAMP", "TIME"):
        micros = (
            _native.dt_micros_for_unit(value, unit) if isinstance(value, str) else None
        )
        return None if micros is None else ("micros", micros)
    # No rule: the value goes to the engine as given, unless it is a whole
    # number wider than the engine can be given.
    if isinstance(value, int) and not truth and bigint(value) is None:
        return None
    return ("engine", value)


def _at_test(key: str, sql_type: str, values: list, unit: str) -> tuple[str, list]:
    """The SQL test an ``.at()`` narrows column ``key`` (of engine type
    ``sql_type``, declaring ``unit``) to ``values`` with, and its parameters:
    ``_comparand`` for each value, as the engine is to make it. A value with no
    comparand is left out, and a list of none is ``FALSE``.

    The filter runs this over the rows, and the not-found check asks the
    engine the same test of one value at a time, so the two cannot disagree
    about what a value matches (#1267)."""
    by: dict[str, list] = {}
    for value in values:
        compared = _comparand(sql_type, value, unit)
        if compared is not None:
            by.setdefault(compared[0], []).append(compared[1])
    tests: list[str] = []
    params: list = []
    for kind, same in by.items():

        def marks(mark: str, count: int = len(same)) -> str:
            return ", ".join([mark] * count)

        if kind in ("text", "boolean"):
            tests.append(f'"{key}" IN ({marks("?")})')
        elif kind == "bigint":
            tests.append(f'"{key}" IN ({marks("CAST(? AS BIGINT)")})')
        elif kind == "micros":
            tests.append(f'epoch_us("{key}") IN ({marks("CAST(? AS BIGINT)")})')
        elif kind == "double" and sql_type == "DOUBLE":
            tests.append(f'"{key}" IN ({marks("CAST(? AS DOUBLE)")})')
        elif kind == "double":
            # A text column: only a cell `_NUMBER` passes is read as a number.
            tests.append(
                f"(regexp_full_match(\"{key}\", '{_NUMBER.pattern}') AND "
                f'TRY_CAST("{key}" AS DOUBLE) IN ({marks("CAST(? AS DOUBLE)")}))'
            )
        else:
            # No rule of ours: the engine's own comparison, one value at a
            # time and guarded, so a value it cannot convert is no match, not
            # an error.
            tests.extend(f'TRY("{key}" IN (?))' for _ in same)
        params.extend(same)
    return _any_of(tests), params


#: Frame backend for `read(..., backend=)` — the dataframe library `ags[code]`
#: returns. Both are pyarrow-free. Gated against `_BACKENDS` in tests.
Backend = Literal["polars", "pandas"]

#: XN-column read mode for `read(..., xn=)`: byte-faithful `"string"` (default) or
#: a `"numeric"` Float64 view (qualifiers → null). Gated against `_XN_MODES`.
XnMode = Literal["string", "numeric"]

#: U-column read mode for `read(..., u=)`: `"string"` (default, the written form
#: and so the stated accuracy is kept) or a `"numeric"` Float64 view (a value that
#: does not parse → null). Gated against `_U_MODES`.
UMode = Literal["string", "numeric"]

#: How [`build_ags4`][laterite.build_ags4] handles findings on the emitted bytes:
#: `"autofix"` (default — apply safe fixes), `"report"` (emit unchanged + return
#: findings), `"strict"` (raise on any violation). Matches the engine's `EmitMode`.
#: [`merge`][laterite.merge] takes the same values as `mode=`, defaulting to
#: `"report"`.
#: Metadata synthesis is separate: `synthesise_metadata=` decides it in every mode.
BuildMode = Literal["autofix", "report", "strict"]

#: An AGS4 dictionary edition — the values accepted by every `dict_version=`
#: argument (omit / `None` auto-detects from `TRAN_AGS`). Gated against the
#: dictionary's own `editions` list, so a new bundled edition updates it.
Edition = Literal["4.0.3", "4.0.4", "4.1", "4.1.1", "4.2"]

#: How [`merge`][laterite.merge] settles a heading two deliveries typed differently:
#: `"error"` (default, refuse), `"promote"` (keep the greatest precision when every
#: clashing code is `nDP`, zero-padding the coarser values), `"coerce"` (promote,
#: and a column declared `X` joins the typed one), `"widen"` (`U` when every code is
#: a number type, `X` otherwise; no value rewritten) or `"round"` (the coarsest
#: `nDP` precision, rounded). Matches the engine's `TypeClashMode`.
TypeClashMode = Literal["error", "promote", "coerce", "widen", "round"]

#: What [`merge`][laterite.merge] does when no `tran=` stamp is supplied and the
#: sources carry `TRAN` rows of their own: `"reconcile"` (the default — fold `TRAN`
#: like any other group and warn; because `TRAN_ISNO` is a KEY heading, every
#: input's transmission survives, which is more rows than Rule 14 permits) or
#: `"error"` (refuse before any bytes are produced). Irrelevant when a stamp is
#: given. Matches the engine's `MissingTranMode`.
MissingTranMode = Literal["reconcile", "error"]

#: What [`build_ags4`][laterite.build_ags4] and [`merge`][laterite.merge] do with
#: the ``DICT`` rows they are given: ``"keep"`` (the default — write them as given)
#: or ``"prune"`` (drop each row that restates a group or heading in the edition's
#: standard dictionary, or defines one the output does not contain). Matches the
#: engine's `DictRows`.
DictRowsMode = Literal["keep", "prune"]


def _dict_rows_arg(dict_rows: str) -> str:
    """Refuse an unknown ``dict_rows`` as a ``ValueError`` before any work — the
    accepted set is the engine's ``DictRows::ALL``, read through the bridge."""
    allowed = list(_native.registry_dict_rows_modes())
    if dict_rows not in allowed:
        raise ValueError(
            f"unknown dict_rows {dict_rows!r}; expected one of {', '.join(allowed)}"
        )
    return dict_rows


#: The order [`build_ags4`][laterite.build_ags4] and [`merge`][laterite.merge]
#: write each group's rows in: ``"input"`` (the default — as given) or ``"key"``
#: (sorted by the group's KEY headings). Matches the engine's `RowOrder`.
RowOrderMode = Literal["input", "key"]


#: What [`merge`][laterite.merge] and [`fix`][laterite.fix] do with ABBR codes that
#: differ only by letter case under one heading (``"Undisturbed"`` /
#: ``"UNDISTURBED"``): ``"keep"`` (the default — leave every spelling as written) or
#: ``"standard"`` (rewrite a set to the edition's standard code when exactly one
#: matches it ignoring case). Merge reports each set as an ``abbr_code_case``
#: warning either way. Matches the engine's `CodeCaseMode`.
CodeCaseMode = Literal["keep", "standard"]

#: Which way [`fix`][laterite.fix] settles a ``DT`` column whose values do not
#: follow the UNIT it declares: ``"values"`` (the default — rewrite the values
#: into the declared format) or ``"unit"`` (rewrite the UNIT to declare the values
#: as they stand; needs ``risky=True``). Matches the engine's `DateMismatchMode`.
DateMismatchMode = Literal["values", "unit"]


def _row_order_arg(row_order: str) -> str:
    """Refuse an unknown ``row_order`` as a ``ValueError`` before any work — the
    accepted set is the engine's ``RowOrder::ALL``, read through the bridge."""
    allowed = list(_native.registry_row_order_modes())
    if row_order not in allowed:
        raise ValueError(
            f"unknown row_order {row_order!r}; expected one of {', '.join(allowed)}"
        )
    return row_order


def _looks_like_ags_text(s: str) -> bool:
    """Does this str look like AGS4 *content* rather than a path? A real AGS4
    file's first non-blank line is always a quoted GROUP record (Rule 3), and a
    path never contains a newline — either signal means text."""
    head = s.lstrip("﻿ \r\n\t")[:8]
    return head.startswith('"GROUP"') or "\n" in s[:512]


def _split_dict(
    dictionary: str | os.PathLike[str] | bytes | bytearray | memoryview | None,
) -> tuple[str | None, bytes | None]:
    """Normalise a ``dictionary=`` custom-dict override (laterite-dev#568) to the
    ``(dict_path, dict_bytes)`` pair the native call takes. A str/PathLike is a
    filesystem path; raw bytes are the in-memory spelling (the portable one — wasm
    has no FS). ``None`` in ⇒ ``(None, None)`` (no override)."""
    if dictionary is None:
        return None, None
    if isinstance(dictionary, (bytes, bytearray, memoryview)):
        return None, bytes(dictionary)
    return os.fspath(dictionary) if isinstance(
        dictionary, os.PathLike
    ) else dictionary, None


def _resolve_source(
    source: Any = None,
    *,
    path: str | os.PathLike[str] | None = None,
    text: str | None = None,
    data: bytes | bytearray | memoryview | None = None,
) -> tuple[str | None, str | None, bytes | None]:
    """Normalise any input — a path, a file-like, raw bytes, or AGS4 text — to the
    ``(path, text, data)`` triple the native parser takes (exactly one non-None).

    A single positional ``source`` is sniffed: a file-like (``.read()``) or bytes
    route to ``data``/``text``; a str/PathLike is a **path** if it exists on disk
    (the unambiguous case, checked first) else sniffs as AGS4 text. The explicit
    ``path=`` / ``text=`` / ``data=`` keywords bypass the sniff for an ambiguous
    input (e.g. a file literally named ``"GROUP",PROJ``)."""
    explicit = [
        k for k, v in (("path", path), ("text", text), ("data", data)) if v is not None
    ]
    if len(explicit) > 1:
        raise TypeError(
            f"pass only one of path= / text= / data= (got {', '.join(explicit)})"
        )
    if path is not None:
        return str(path), None, None
    if text is not None:
        return None, text, None
    if data is not None:
        return None, None, bytes(data)
    if source is None:
        raise TypeError(
            "provide a source (path / text / bytes / file-like) or path=/text=/data="
        )
    if hasattr(source, "read"):  # file-like (io.BytesIO / io.StringIO / open file)
        buf = source.read()
        return (None, buf, None) if isinstance(buf, str) else (None, None, bytes(buf))
    if isinstance(source, (bytes, bytearray, memoryview)):
        return None, None, bytes(source)
    s = os.fspath(source) if isinstance(source, os.PathLike) else source
    if isinstance(s, str):
        try:
            if Path(s).exists():  # a path that exists on disk is unambiguous
                return s, None, None
        except OSError:  # pragma: no cover (3.12+ pathlib swallows this itself)
            pass  # interior NUL / over-long → not a usable path; fall through
        except ValueError:  # pragma: no cover (3.12+ pathlib swallows this itself)
            pass  # path-check raised on a non-path string → treat as content below
        if _looks_like_ags_text(s):
            return None, s, None
        return s, None, None  # treat as a (missing) path — the parser raises NotFound
    raise TypeError(f"unsupported source type {type(source).__name__}")


def _read_input(path: str | os.PathLike[str]) -> bytes:
    """The bytes of an input path, read here rather than by the engine.

    A missing one raises laterite's [`FileNotFoundError`][laterite.FileNotFoundError],
    as a path the engine reads does, not the builtin ``read_bytes`` raises. The
    OS's ``errno`` / ``strerror`` / ``filename`` carry over, so its message
    does too."""
    try:
        return Path(path).read_bytes()
    except builtins.FileNotFoundError as e:
        raise FileNotFoundError(e.errno, e.strerror, e.filename) from None


def _source_bytes(source: Any) -> bytes:
    """Resolve any diff input — a path, AGS4 text, raw bytes, file-like, or an
    [`Ags4File`][laterite.Ags4File] — to the raw bytes the native ``diff_files`` parses."""
    if isinstance(source, Ags4File):
        return source.bytes
    p, txt, raw = _resolve_source(source)
    if raw is not None:
        return raw
    if txt is not None:
        return txt.encode("utf-8")
    assert p is not None  # raw/txt both None => the source resolved to a path
    return _read_input(p)


class Report:
    """The verdict the validate door hands back — *is this a conformant AGS4 file, and where does it break the rules?*

    A ``Report`` is what [`validate`][laterite.validate] returns once the AGS4.1 numbered-rules
    engine has run over a file. If an ``index=`` certificate was able to answer the
    question completely, the rule engine is skipped and [`certified`][laterite.Report.certified]
    is ``True`` — but the report is otherwise the same, and any world check (Rule 20's
    on-disk half) still ran for real. Either way it is an immutable read-out, not a live
    handle: it carries the answer, you don't act *through* it.

    Read the headline off [`is_valid`][laterite.Report.is_valid] — the verdict — with
    [`count`][laterite.Report.count] beside it saying how much the report *shows*. They are
    two questions, not one: a warning is reported without failing, so a valid file can carry
    findings ([`errors`][laterite.Report.errors] / [`warnings`][laterite.Report.warnings] /
    [`fyi`][laterite.Report.fyi] split the count by tier). [`exit_code`][laterite.Report.exit_code]
    mirrors what the ``lat`` binary would return. [`file`][laterite.Report.file] and [`dict_version`][laterite.Report.dict_version] say *what* was
    judged and *against which* AGS dictionary edition, and [`resolution`][laterite.Report.resolution]
    records *how* that edition was chosen — ``"exact"`` / ``"guessed"`` / ``"fallback"``
    / ``"forced"``. (It used to read ``"certified"`` when a cert had been used, which
    overloaded one field with two facts; [`certified`][laterite.Report.certified] carries
    that one now.)

    The detail comes three ways, all over the same findings, so you reach for the
    shape that fits your tool. [`findings`][laterite.Report.findings] is a flat **polars** frame, one row
    per finding (rule / line / group / desc / severity / target and the pinned
    location columns) — ideal for filtering and slicing the warning/fyi tiers in a
    dataframe. [`by_rule`][laterite.Report.by_rule] regroups those same findings under their spec rule
    (``{"AGS Format Rule N": [...]}``, sorted like the Rust BTreeMap, carrying the
    editor-oriented ``char_span``). [`to_json`][laterite.Report.to_json] and [`to_ndjson`][laterite.Report.to_ndjson] are the
    serialised forms, byte-identical to ``lat validate --json`` / ``--ndjson`` — for
    handing the verdict to another process unchanged.

    Attributes:
        file: The file label that was validated (path, ``"<bytes>"``, or ``"<text>"``).
        dict_version: The AGS dictionary edition the rules were resolved against.
        resolution: How that edition was resolved — ``"exact"`` / ``"guessed"`` / ``"fallback"`` / ``"forced"``.
        certified: ``True`` when an ``index=`` certificate answered the content half and the rule engine was skipped.
        count: Number of findings (across whichever tiers were asked for), including any ``max_findings_per_rule`` did not keep.
        errors: Findings at the error tier — the only tier that decides the verdict.
        warnings: Findings at the warning tier — fatal only under ``warnings_as_errors``.
        fyi: Findings at the fyi tier — never fatal.
        is_valid: The verdict, read from the engine — **not** ``count == 0``.
        exit_code: Process exit code mirroring the ``lat`` binary.
        findings: Flat polars frame, one row per finding (rule, line, group, desc, severity, target, heading, field_index, data_row).
        truncated: ``{rule: {"shown": n, "total": m}}`` for each rule ``max_findings_per_rule`` cut; empty when nothing was.
    """

    __slots__ = ("_r",)

    def __init__(self, r: dict) -> None:
        self._r = r

    @property
    def file(self) -> str:
        return self._r["file"]

    @property
    def dict_version(self) -> str:
        return self._r["dict_version"]

    @property
    def resolution(self) -> str:
        """How the edition was resolved — ``"exact"`` / ``"fallback"`` / ``"forced"``
        from the engine, or the sentinel ``"certified"`` when this verdict came from
        a fresh ``index=`` certificate (the rule engine was skipped)."""
        return self._r["resolution"]

    @property
    def count(self) -> int:
        """How many findings the run made, across whichever tiers were asked for.

        A total, not a length: under ``max_findings_per_rule`` it still counts the
        findings the report did not keep, so it can exceed the rows of
        [`findings`][laterite.Report.findings]. [`truncated`][laterite.Report.truncated]
        says by how much, rule by rule."""
        return self._r["count"]

    @property
    def truncated(self) -> dict[str, dict[str, int]]:
        """The rules ``max_findings_per_rule`` cut: ``{rule: {"shown": n, "total": m}}``.

        ``shown`` is how many of the rule's findings the report holds (the cap) and
        ``total`` how many it made. Empty when nothing was cut, which is always the
        case without a cap. The verdict and every count cover all ``total``
        findings, so a cut never changes [`is_valid`][laterite.Report.is_valid] or
        [`count`][laterite.Report.count]."""
        return {rule: dict(t) for rule, t in self._r.get("truncated", {}).items()}

    @property
    def certified(self) -> bool:
        """Did an ``index=`` certificate stand in for the rule engine?

        This is **not** "the file was not checked". A certificate can only ever remove the
        CONTENT half of a validation — the part that is a pure function of the file's
        bytes. Anything that reads the world outside those bytes (today: Rule 20's on-disk
        ``FILE/`` tree, via ``check_files=True``) is re-run every time, certificate or not,
        because a directory can change without the file changing.

        ``resolution`` used to carry a ``"certified"`` sentinel instead of this flag, which
        meant one field had to answer two questions — *which dictionary judged the file*
        and *did we skip the engine* — and could only answer one. Now it answers the first,
        and this answers the second.
        """
        return bool(self._r.get("certified", False))

    @property
    def revalidate_reason(self) -> str | None:
        """Why a proffered ``index=`` certificate did **not** stand in for the engine, as a
        stable token (``"content_changed"``, ``"dictionary_changed"``, ``"edition_differs"``,
        ``"encoding_differs"``, ``"tier_not_measured_warnings"``, …), or ``None``.

        ``None`` in the two ordinary cases: no certificate was offered, or one was offered
        and vouched (then [`certified`][laterite.Report.certified] is ``True``). A non-``None``
        value means a cert *was* offered but couldn't answer — the token says which guard
        fired, so you can see why you paid for a full validation instead of a fast one. This
        is the terse twin of the ``lat`` binary's human sentence for the same reasons."""
        return self._r.get("revalidate_reason")

    @property
    def is_valid(self) -> bool:
        """Did the file pass?

        Read from the engine's verdict, **not** derived from
        [`count`][laterite.Report.count]. The two answer different questions since
        the severity split: `count` is how much the report *shows*, and a
        warning is shown by default without failing. A file with one warning
        and no errors is `is_valid=True, count=1`.

        Ask for `warnings_as_errors=True` and the same file is `False`.
        """
        return bool(self._r["valid"])

    @property
    def errors(self) -> int:
        """Findings at the **error** tier. These always fail."""
        return int(self._r["errors"])

    @property
    def warnings(self) -> int:
        """Findings at the **warning** tier — present in the report only when
        ``warnings=True`` (the default), and fatal only under
        ``warnings_as_errors=True``."""
        return int(self._r["warnings"])

    @property
    def fyi(self) -> int:
        """Findings at the **fyi** tier — present only when ``fyi=True``, and
        never fatal."""
        return int(self._r["fyi"])

    @property
    def exit_code(self) -> int:
        """``0`` pass, ``1`` fail — always agrees with
        [`is_valid`][laterite.Report.is_valid]; the engine derives one from the
        other so they cannot contradict."""
        return self._r["exit_code"]

    @property
    def findings(self) -> pl.DataFrame:
        """Polars frame, one row per finding. Columns:

        - ``rule`` — ``"AGS Format Rule N"`` (or an ``"FYI …"`` key for FYI findings).
        - ``line`` — nullable ``Int64`` source line.
        - ``group`` / ``desc`` — the AGS group code and the human-readable message.
        - ``severity`` — ``"error"`` (default), ``"warning"`` or ``"fyi"``; lets a
          ``validate(warnings=True, fyi=True)`` run separate the tiers straight from
          the frame.
        - ``target`` — what the finding points at: ``"line"`` (default), ``"heading"``,
          ``"cell"`` or ``"group"``.
        - ``heading`` / ``field_index`` / ``data_row`` — the offending heading name,
          its 0-based column index, and the 0-based data-row index, when the finding
          pins them (else null).

        The within-line character span (``char_span``) is editor-oriented and lives on
        [`by_rule`][laterite.Report.by_rule] / [`to_json`][laterite.Report.to_json] / [`to_ndjson`][laterite.Report.to_ndjson], not this flat frame."""
        items = self._r["_found"].items()
        return pl.DataFrame(
            {
                "rule": pl.Series([f["rule"] for f in items], dtype=pl.String),
                "line": pl.Series([f["line"] for f in items], dtype=pl.Int64),
                "group": pl.Series([f["group"] for f in items], dtype=pl.String),
                "desc": pl.Series([f["desc"] for f in items], dtype=pl.String),
                # severity is omitted at the boundary when Error (the default), so
                # absent → "error"; warning/fyi findings carry it explicitly.
                "severity": pl.Series(
                    [f.get("severity", "error") for f in items], dtype=pl.String
                ),
                "target": pl.Series(
                    [f.get("target", "line") for f in items], dtype=pl.String
                ),
                "heading": pl.Series(
                    [f.get("heading") for f in items], dtype=pl.String
                ),
                "field_index": pl.Series(
                    [f.get("field_index") for f in items], dtype=pl.Int64
                ),
                "data_row": pl.Series(
                    [f.get("data_row") for f in items], dtype=pl.Int64
                ),
            }
        )

    def by_rule(self) -> dict[str, list[dict]]:
        """``{"AGS Format Rule N": [{line, group, desc, severity, ...}, ...]}`` — the
        spec-rule grouping (sorted, like the Rust BTreeMap). Each finding carries
        ``line`` / ``group`` / ``desc`` plus ``severity`` (always present — ``"error"``
        by default) and whatever location fields the finding pins (``target``,
        ``heading``, ``field_index``, ``data_row``, ``char_span``)."""
        out: dict[str, list[dict]] = {}
        for f in self._r["_found"].items():
            # Pass every field through verbatim except `rule` (it's the dict key);
            # normalise `severity` so callers can read it unconditionally.
            item = {k: v for k, v in f.items() if k != "rule"}
            item.setdefault("severity", "error")
            out.setdefault(f["rule"], []).append(item)
        return out

    def to_json(self) -> str:
        """``{file, findings:{"AGS Format Rule N":[{line,group,desc}]}}`` —
        byte-identical to ``lat validate --json``. Rendered on each call, not held
        by the report — keep the string if you need it twice. A capped run that cut
        a rule adds ``truncated: {rule: {shown, total}}`` after ``findings``."""
        return self._r["_found"].json()

    def to_ndjson(self) -> str:
        """One flat ``{rule,line,group,desc}`` per line — byte-identical to
        ``lat validate --ndjson``. Rendered on each call, like
        [`to_json`][laterite.Report.to_json]. A capped run that cut a rule ends with
        one ``{"truncated": {rule: {shown, total}}}`` record, which has no ``rule``
        key."""
        return self._r["_found"].ndjson()

    def __repr__(self) -> str:
        # The repr states what the run FOUND, so it counts findings rather than
        # reading the verdict — since the severity split a passing file can carry
        # warnings, and "valid" over a listed finding reads as a contradiction.
        # The verdict is `is_valid`, and it is asked for by name. The figure is
        # `count`, a total: under `max_findings_per_rule` it includes findings
        # the report did not keep, as the CLI's "N finding(s)" headline and the
        # Node `toString` do. `truncated` says how many were kept.
        v = "valid" if self.count == 0 else f"{self.count} finding(s)"
        return f"<Report {self.file!r} {v} dict={self.dict_version}>"


class Ags4File:
    """A parsed AGS4 file over a Python-owned in-memory **DuckDB** engine.

    Each group becomes a born-typed DuckDB table (a 2DP heading is Float64, an
    ID str, a non-conforming numeric cell is null). Access:

    - ``ags["LOCA"]`` → one group materialised to the handle's backend
      (**polars** by default, **pandas** if ``read(..., backend="pandas")``);
      both pyarrow-free, built straight from Arrow (the engine only steps in
      under ``xn="numeric"`` / ``u="numeric"``). Groups load into the engine on
      first query.
    - ``ags.sql("SELECT … WHERE …")`` → a **DuckDB relation** — cross-group
      joins + filter pushdown; finish with ``.df()`` / ``pl.DataFrame(rel)``.
    - ``ags.connection`` → the raw duckdb connection (every engine feature).

    UNIT/TYPE/HEADING are side metadata, not pseudo-rows (use ``compat`` for the
    python-ags4 HEADING-column shape). ``save`` round-trips byte-faithfully
    from the retained Rust parse, independent of which groups were touched."""

    __slots__ = (
        "_backend",
        "_bytes",
        "_cert",
        "_con",
        "_content_hash",
        "_encoding",
        "_fix_report",
        "_keys",
        "_last_dict_replace",
        "_last_dict_version",
        "_last_dictionary",
        "_p",
        "_parents",
        "_recover",
        "_registered",
        "_report",
        "_src",
        "_text",
        "_truncate",
        "_u",
        "_xn",
    )

    def __init__(
        self,
        parsed: dict,
        backend: Backend = "polars",
        *,
        xn: XnMode = "string",
        u: UMode = "string",
        keys: bool = False,
        content_hash: bool = False,
        _src: tuple[str | None, str | None, builtins.bytes | None] | None = None,
    ) -> None:
        # Guard the common `read(path)` vs `Ags4File(path)` mix-up: the ctor takes
        # the parsed mapping `parse_arrow` returns, not a path. Without this a bad
        # arg fails several calls later with a cryptic subscript error (#112).
        if (
            not isinstance(parsed, Mapping)
            or "groups" not in parsed
            or "group_order" not in parsed
        ):
            raise TypeError(
                "Ags4File() expects parsed primitives (a mapping with 'groups' and "
                f"'group_order'), not {type(parsed).__name__!r}. To load a file, use "
                "laterite.read(path)."
            )
        if backend not in _BACKENDS:
            raise ValueError(
                f"backend must be one of {_BACKENDS} (got {backend!r}); for Arrow "
                "tables use ags.connection with your own pyarrow."
            )
        if xn not in _XN_MODES:
            raise ValueError(f"xn must be one of {_XN_MODES} (got {xn!r})")
        if u not in _U_MODES:
            raise ValueError(f"u must be one of {_U_MODES} (got {u!r})")
        self._p = parsed
        self._backend: Backend = backend
        # XN-column read mode: "string" (byte-faithful, default) or "numeric"
        # (XN-typed columns cast to Float64 in the engine; non-numeric tokens →
        # null). Read-side only — write-back stays byte-faithful from the parse.
        self._xn: XnMode = xn
        # U-column read mode, on the same terms: "string" (default) keeps the
        # written form, "numeric" casts U-typed columns to Float64 in the engine
        # (a value that does not parse → null). Read-side only — write-back
        # still comes from the parse, so `12.50` is emitted as `12.50`.
        self._u: UMode = u
        # Whether the frame accessor (`ags[code]` / `.table()`) INCLUDES the two
        # content-addressed key columns `_id`/`_parent_id`. Default False → they're
        # stripped from frames (but the relational `.sql()` layer always carries
        # them). Read-side only; emit always strips. (#303)
        self._keys: bool = keys
        # Whether each group's relational table CARRIES a `_content_hash` column —
        # the typed, blank-insensitive fingerprint of a row's whole VALUE (as
        # against `_id`, which fingerprints its IDENTITY: two deliveries of the
        # same borehole with a corrected level share an `_id` and differ here).
        # Unlike `keys`, this is a BUILD flag, not a projection: hashing costs a
        # parse + SHA-256 per row, so a caller who never asks pays nothing and the
        # default batch — `.sql("SELECT *")` included — is byte-identical. (#448)
        self._content_hash: bool = content_hash
        self._con = None  # lazy DuckDB engine (first group access / sql / connection)
        self._registered: set[str] = set()  # groups loaded into _con
        # {group: the parent its `_parent_id` hashes into}, read once on the first
        # `.at(…, by="_id")` — the only caller that needs parentage.
        self._parents: dict[str, str] | None = None
        # The (path, text, data) this handle was read from — lets chainable
        # `.validate()` run the rule engine on the ORIGINAL source (matching line
        # numbers), not a re-emit. None for a synthesised handle (falls back to emit).
        self._src = _src
        # The encoding `read()` decoded this handle's bytes with, so chained
        # `.validate()`/`.fix()`/`.diff()` re-read the source faithfully (a cp1252
        # file stays cp1252) instead of silently assuming UTF-8. None = auto/UTF-8;
        # `read()` sets it after construction.
        self._encoding: str | None = None
        # Whether `read()` renamed the repeats of a heading (its
        # `recover_duplicate_headings`), so a group still refused under it is
        # refused in words that do not offer the recovery again. `read()` sets it.
        self._recover: bool = False
        # Whether `read()` was told to drop the extra fields of a DATA row wider
        # than its headings (its `truncate_excess_fields`); otherwise such a row
        # refuses its group and the writers. `read()` sets it.
        self._truncate: bool = False
        self._report: Report | None = None  # last `.validate()` outcome
        self._text: str | None = None  # memoised AGS4 re-emit (.text)
        self._bytes: bytes | None = None  # memoised UTF-8 of .text (.bytes)
        # A fresh `.ags.idx` certificate, set by `read(index=...)` only after it
        # matched this file's bytes — lets `.validate()` skip the rule engine.
        self._cert = None
        # The check profile of the most recent `.validate()` engine run — what
        # `.certify()` stamps into the cert so a later skip can match profiles.
        # The edition the caller last asked for (None = auto-resolve from TRAN_AGS).
        # Provenance for a following `.certify()`, so `validate(dict_version=X).certify()`
        # mints a cert for the edition you actually validated against. NOT a trust claim —
        # the mint re-validates; this only says which dictionary to re-validate with.
        self._last_dict_version: Edition | None = None
        # Same provenance for a `--dict` custom overlay (laterite-dev#568): the dictionary the last
        # `.validate()` overlaid and whether it replaced the base, so a following
        # `.certify()` mints against the same effective dictionary (and stamps its
        # {name, hash}) rather than flagging the file's bespoke groups as unknown.
        self._last_dictionary: str | Path | builtins.bytes | None = None
        self._last_dict_replace: bool = False
        # The FixResult from the `.fix()` that produced this handle (what was
        # applied + the residual findings); None unless this came from `.fix()`.
        self._fix_report: FixResult | None = None

    # --- metadata (no engine spin-up) ----------------------------------------

    @property
    def groups(self) -> list[str]:
        """The 4-letter group codes present, in source order — the read order of the
        original file, which [`text`][laterite.Ags4File.text] / [`save`][laterite.Ags4File.save] preserve."""
        return list(self._p["group_order"])

    @property
    def backend(self) -> str:
        """The frame type a materialising call (``ags["LOCA"]``, ``.frame()``) hands
        back — ``"polars"`` (default) or ``"pandas"``, as fixed at [`read`][laterite.read] time."""
        return self._backend

    @property
    def tran_ags(self) -> str | None:
        """The file's declared AGS edition — its ``TRAN_AGS`` stamp (e.g. ``"4.1"``),
        or ``None`` if the file declares no edition. This is what resolves the
        dictionary a bare [`validate`][laterite.validate] (no ``dict_version``) projects the rules from."""
        return self._p.get("tran_ags")

    def _g(self, code: str) -> dict:
        try:
            return self._p["groups"][code]
        except KeyError:
            raise KeyError(f"group {code!r} not in file") from None

    def headings(self, code: str) -> list[str]:
        """The ordered HEADING names of group ``code`` (raises ``KeyError`` if the group
        is not in the file). Pure metadata — no engine spin-up."""
        return list(self._g(code)["headings"])

    def units(self, code: str) -> list[str]:
        """The UNIT row of group ``code``, one entry per heading (raises ``KeyError``
        if the group is not in the file). Pure metadata — no engine spin-up."""
        return list(self._g(code)["units"])

    def types(self, code: str) -> list[str]:
        """The AGS data TYPE row of group ``code`` (ID, X, 2DP, PA, …), one entry per
        heading (raises ``KeyError`` if the group is not in the file). Pure metadata —
        no engine spin-up."""
        return list(self._g(code)["types"])

    def sql_types(self, code: str) -> list[str]:
        """The SQL type each heading of group ``code`` lands as in its table
        (``"DOUBLE"``, ``"BIGINT"``, ``"TIMESTAMP"``, ``"TIME"``, ``"VARCHAR"``, …),
        one entry per heading (raises ``KeyError`` if the group is not in the
        file). Read from the TYPE and UNIT rows, so a ``DT`` column with a
        time-of-day UNIT is ``"TIME"``. Pure metadata: no engine spin-up."""
        self._g(code)  # the KeyError for a group not in the file
        return self._p["_handle"].sql_types(code)

    def line_numbers(self, code: str) -> list[int]:
        """The source line number of each DATA row of group ``code`` — what validator
        findings point back at (raises ``KeyError`` if the group is not in the file).
        Pure metadata — no engine spin-up."""
        self._g(code)  # the KeyError for a group not in the file
        return self._p["_handle"].line_numbers(code)

    def __contains__(self, code: str) -> bool:
        return code in self._p["groups"]

    def _arrow_table(self, code: str, content_hash: bool, with_keys: bool) -> Any:
        """Group ``code``'s typed Arrow table: the one door every accessor reads a
        group's rows through, so it is where a group that cannot be a table is
        refused. A HEADING row naming one heading twice (AGS4 Rule 7) gives two
        columns one name: polars refused that in its own words, and the engine
        took it by renaming the second column to a name the file never wrote.
        The file still opens, and its other groups read."""
        refusal = self._refusal(code)
        if refusal is not None:
            raise refusal
        return self._p["_handle"].table_for(code, content_hash, with_keys)

    def _refusal(
        self, code: str, recover: bool | None = None, truncate: bool | None = None
    ) -> Ags4Error | None:
        """Why group ``code`` cannot be a table, or ``None`` where it can. Apart
        from ``_arrow_table`` so a caller loading every group can leave such a
        group out without building anything. ``recover`` is whether the repeats
        of a heading are renamed (default: as this handle was read); under it a
        group is refused only when the name it would give a repeat is taken.
        ``truncate`` is whether a DATA row's extra fields are dropped (default:
        as this handle was read); without it such a row refuses the group."""
        self._g(code)  # the KeyError for a group not in the file
        recover = self._recover if recover is None else recover
        heading = self._p["_handle"].repeated_heading(code, recover)
        if heading is None:
            return self._excess_refusal(code, truncate)
        if recover:
            # The usual sentence would offer the recovery already in use.
            return Ags4Error(
                f"group {code!r} cannot be read as a table even with "
                "recover_duplicate_headings=True: the name it gives a repeated "
                f"heading, {heading!r}, is already a heading of the group (AGS4 "
                "Rule 7). fix(risky=True) renames the repeat; the other groups in "
                "this file read as usual.",
                exit_code=6,
            )
        return Ags4Error(
            f"group {code!r} repeats the heading {heading!r} (AGS4 Rule 7), "
            "so it cannot be read as a table: two columns would share one "
            "name. fix(risky=True) renames the repeat; the other groups in "
            "this file read as usual.",
            # The class the engine's own read codec gives a duplicate
            # heading: the file is structurally unusable as read.
            exit_code=6,
        )

    def _excess_refusal(
        self, code: str, truncate: bool | None = None
    ) -> Ags4Error | None:
        """Why group ``code`` cannot be read faithfully, or ``None`` where it
        can: a DATA row with more fields than the group has headings, whose
        extra values belong to no heading. Every accessor reading the group's
        rows and every writer of it refuses it, in the sentence ``lat read``
        refuses it in, unless ``truncate`` (default: as this handle was read)."""
        if self._truncate if truncate is None else truncate:
            return None
        refusal = self._p["_handle"].excess_fields(code)
        # The class `lat read` gives the row: the file is unusable as read.
        return None if refusal is None else Ags4Error(refusal, exit_code=6)

    def _file_refusal(
        self,
        groups: list[str] | None = None,
        recover: bool | None = None,
        truncate: bool | None = None,
    ) -> Ags4Error | None:
        """The refusal of the first of ``groups`` that cannot be a table (every
        group of the file by default), for a caller that writes several groups
        at once (``to_excel``). A name the file does not hold is not one."""
        for code in self.groups if groups is None else groups:
            refusal = self._refusal(code, recover, truncate) if code in self else None
            if refusal is not None:
                return refusal
        return None

    def _parent_of(self, code: str) -> str | None:
        if self._parents is None:
            self._parents = self._p["_handle"].parents()
        return self._parents.get(code)

    # --- the Python-owned DuckDB engine --------------------------------------
    #
    # Spun up lazily on the first group access / sql() / .connection. Each group
    # loads ON DEMAND into a NATIVE DuckDB table (CTAS from the Rust-built Arrow)
    # — native storage, not a view over external Arrow, so joins/filters run in
    # DuckDB and don't push predicates into a pyarrow Arrow-scan (whose is_in
    # kernel trips on DuckDB's string_view strings).

    def _engine(self) -> duckdb.DuckDBPyConnection:
        if self._con is None:
            import duckdb

            self._con = duckdb.connect(":memory:")
            self._registered = set()
        return self._con

    def _register(self, code: str) -> None:
        con = self._engine()
        if code in self._registered:
            return
        self._create_table(con, code)
        self._registered.add(code)

    def _create_table(self, con: duckdb.DuckDBPyConnection, code: str) -> None:
        """CTAS group ``code`` into ``con`` as a native table from its keyed Arrow
        table, with the ``xn`` / ``u`` projections applied. The Arrow table lives
        only for this call, so a caller looping over groups holds one at a time."""
        table = self._arrow_table(code, self._content_hash, True)
        tmp = f"__arrow_{code}"
        con.register(tmp, table)  # the arro3 table's Arrow capsule (pyarrow-free)
        try:
            select = "*" if self._xn == "string" else self._xn_select(con, tmp, code)
            source = f'"{tmp}"'
            if self._u == "numeric":
                # Layered over the XN projection rather than merged into it: the
                # two options are independent, and a subquery lets each keep its
                # own `* REPLACE` whichever of them is on.
                source = f"(SELECT {select} FROM {source})"
                select = self._u_select(code)
            # Drained, not left pending: duckdb 2.0 refuses any further work on a
            # connection while an execute() result is unread (#1139). fetchall()
            # is the spelling both 1.x and 2.0 accept; 2.0's complete() isn't in 1.x.
            con.execute(
                f'CREATE TABLE "{code}" AS SELECT {select} FROM {source}'
            ).fetchall()
        finally:
            con.unregister(tmp)

    def _xn_select(self, con: duckdb.DuckDBPyConnection, tmp: str, code: str) -> str:
        """The projection for ``xn="numeric"``: ``* REPLACE (...)`` casting this
        group's XN-typed columns to DOUBLE — non-numeric AGS qualifiers (NP, <5,
        >100, …) become null, and so does ``nan`` or ``inf``. Two sources name a column, and
        either is enough: the file's own TYPE row declaring it ``XN`` (which
        reaches a heading the dictionary types differently and a group the
        dictionary has never heard of, as ``_u_select`` does), and the bundled
        dictionary typing a present heading ``XN`` whatever the file declares.
        A no-op (``*``) when neither names one."""
        fg = self._g(code)
        cols = [
            heading
            for heading, ags_type in zip(fg["headings"], fg["types"], strict=False)
            if ags_type.strip() == "XN"
        ]
        g = _GROUPS.get(code)
        xn_headings = (
            {h.name for h in g.headings if h.type == "XN"} if g is not None else set()
        )
        if xn_headings:
            # The dictionary path is kept beside the TYPE-row one, not replaced
            # by it: it is what casts a dictionary-XN heading the file declares
            # as something else, and whether that should go is not settled.
            present = {
                row[0]
                for row in con.execute(f'DESCRIBE SELECT * FROM "{tmp}"').fetchall()
            }
            cols += sorted(c for c in present & xn_headings if c not in cols)
        # `nan` and `inf` in an XN cell are text, like any other qualifier,
        # though a float cast reads them as numbers: null, as `_u_select` gives.
        return _finite_double_select(cols)

    def _u_select(self, code: str) -> str:
        """The projection for ``u="numeric"``: ``* REPLACE (...)`` casting this
        group's U-typed columns to DOUBLE — a value that does not parse, or
        parses to NaN or an infinity, becomes null. Driven by the file's own
        TYPE row, not the dictionary: that row is what made the column text in
        the first place (a file may declare ``U`` where the dictionary says ``2DP``), and it
        covers a group or heading the dictionary has never heard of. A no-op
        (``*``) for a group that declares no ``U`` column."""
        g = self._g(code)
        cols = [
            heading
            for heading, ags_type in zip(g["headings"], g["types"], strict=False)
            if ags_type.strip() == "U"
        ]
        # Rule 8 calls neither `nan`, `inf` nor an over-large literal a U value.
        return _finite_double_select(cols)

    def _register_all(self) -> None:
        for code in self._p["group_order"]:
            self._register(code)

    def _register_referenced(self, query: str) -> None:
        """Register the groups ``query`` names, so a one-table query on a big file
        copies one table into DuckDB rather than all of them (#1092).

        DuckDB's own table-name extraction does the reading, so CTEs, subqueries,
        quoting and case are its parser's business, not a regex's. It refuses some
        valid SQL (``JOIN … USING``, several statements, ``?`` parameters), and a
        catalog query such as ``SHOW TABLES`` names no group yet answers from what
        is registered. Either way every group is registered, as before, so no
        statement's result depends on this narrowing.

        Every group that can be a table, that is. One that cannot (see
        ``_arrow_table``) is left out either way, named or not: it must not
        stop a statement that never names it, and naming it is not yet reading
        it (``CREATE TABLE LOCA AS …`` makes a table of the caller's own under
        the free name). ``_sql`` answers a statement that does read it."""
        import duckdb

        try:
            names = {n.casefold() for n in self._engine().get_table_names(query)}
        except duckdb.Error:
            names = set()
        codes = [c for c in self._p["group_order"] if c.casefold() in names]
        for code in codes or self._p["group_order"]:
            if self._refusal(code) is None:
                self._register(code)

    def _sql(self, query: str, params: list | None = None) -> duckdb.DuckDBPyRelation:
        """``query`` on the engine, for a statement ``_register_referenced``
        has loaded the groups of. Where that left a group out and the statement
        names it after all, the engine reports a table it could not find. The
        caller is owed the reason it is not there, not the news that it is
        missing, so that one error becomes the refusal every other accessor
        gives. Any other error stays the engine's."""
        import duckdb

        try:
            return self._engine().sql(query, params=params)
        except duckdb.CatalogException as error:
            missing = _MISSING_TABLE.match(str(error))
            # Casefolded, as the engine matches a table name.
            name = missing[1].casefold() if missing else None
            for code in self._p["group_order"]:
                refusal = self._refusal(code) if code.casefold() == name else None
                if refusal is not None:
                    # Nothing of the engine's chained behind it, as elsewhere.
                    raise refusal from None
            raise

    def _materialize(self, rel: duckdb.DuckDBPyRelation) -> Any:
        # polars via the Arrow capsule (pl.DataFrame(rel)) and pandas via
        # DuckDB's NumPy .df() are BOTH pyarrow-free; rel.pl() and
        # polars->pandas would both pull pyarrow, so we never take those.
        if self._backend == "pandas":
            return rel.df()
        return frame_from_arrow(rel)

    def _frame_select(self, code: str) -> str:
        """Projection that DROPS the synthetic key columns for a FRAME. The
        relational table always carries ``_id``/``_parent_id`` (see ``_register``);
        the frame accessor hides them unless asked. A passthrough group (absent
        from the dictionary) never had them, so it's a plain ``*``.

        ``_content_hash`` is deliberately NOT stripped: unlike the ids it is only
        present when the caller explicitly asked for it at ``read()``, so hiding
        it again would make the flag a no-op."""
        return "* EXCLUDE (_id, _parent_id)" if _GROUPS.get(code) is not None else "*"

    def table(self, code: str, *, keys: bool | None = None) -> Any:
        """One group, materialised to the handle's backend (born-typed). By
        default the synthetic ``_id``/``_parent_id`` key columns are dropped; pass
        ``keys=True`` (or ``read(..., keys=True)`` for the handle default) to keep
        them. The relational ``.sql()`` layer carries them regardless.

        A group whose HEADING row names one heading twice cannot be a table, so
        this and every other accessor that reads its rows raise
        [`Ags4Error`][laterite.Ags4Error] naming the group and the heading;
        ``fix(risky=True)`` renames the repeat. The file's other groups read as
        usual.

        So is a group with a DATA row that has more fields than the group has
        headings (AGS4 Rules 4/5): the extra values belong to no heading. The
        [`Ags4Error`][laterite.Ags4Error] names the group and the line, as
        ``lat read`` does, and ``read(..., truncate_excess_fields=True)`` reads
        the row without them."""
        want = self._keys if keys is None else keys
        # Fast frame path: a frame in the default xn="string" / u="string" mode
        # needs no SQL engine. Build the typed Arrow — keyed only when the frame
        # shows the keys
        # (`with_keys=False` skips the dominant `group_row_ids` keying) — and go
        # straight Arrow → frame, skipping the per-group DuckDB CTAS, which would
        # otherwise hold a copy of every group fetched for the handle's life
        # (#1091). The shared SQL `_con` is deliberately NOT touched here, so a
        # later `.sql()` still registers correctly-keyed tables — no un-keyed
        # table can leak into a JOIN. xn="numeric" / u="numeric" (rare,
        # non-default) need the engine's TRY_CAST, so they fall through to the
        # engine path below.
        if self._xn == "string" and self._u == "string":
            table = self._arrow_table(code, self._content_hash, want)
            return materialize(frame_from_arrow(table), self._backend)
        self._register(code)
        select = "*" if want else self._frame_select(code)
        return self._materialize(self._engine().sql(f'SELECT {select} FROM "{code}"'))

    def __getitem__(self, code: str) -> Any:
        """One group, materialised to the handle's backend (born-typed) — the
        handle's ``keys=`` default governs whether ``_id``/``_parent_id`` show."""
        return self.table(code)

    def arrow(self, code: str, *, keys: bool | None = None) -> Any:
        """One group's born-typed **raw Arrow table** — capsule-bearing
        (``__arrow_c_stream__``), zero-copy, engine-free, exactly the shape
        ``build_ags4`` consumes — so a read → write round trip over the
        handle's own tables pays no frame materialisation (#860; the write
        half landed with #852). Typing comes from the file's TYPE row, like
        every other accessor; unlike ``.table()`` nothing is materialised to
        polars/pandas and the SQL engine is never touched. ``keys=`` is the
        same tri-state as ``.table()``'s: the handle default, overridable per
        call — with keys the table carries the synthetic ``_id``/``_parent_id``
        columns, without them the keying work is skipped entirely. Hand the
        result to anything speaking the Arrow PyCapsule interface (DuckDB,
        polars, pyarrow, ``build_ags4``)."""
        want = self._keys if keys is None else keys
        return self._arrow_table(code, self._content_hash, want)

    @property
    def connection(self) -> duckdb.DuckDBPyConnection:
        """The raw ``duckdb`` connection — every engine feature (parquet export,
        the relational API, Arrow via ``.arrow()``, …). Seeded with all of this
        file's groups under their clean names on first access."""
        self._register_all()
        return self._engine()

    def sql(self, query: str) -> duckdb.DuckDBPyRelation:
        """Run SQL over the file's groups by their clean names — e.g.
        ``ags.sql("SELECT * FROM LOCA JOIN SAMP USING (LOCA_ID) WHERE ...")`` —
        returning a **DuckDB relation**. The WHERE/SELECT push into the engine
        (filter a big file down before materialising); finish with ``.df()`` /
        ``pl.DataFrame(rel)`` or chain more SQL. Only the groups the statement
        names are loaded into the engine; one DuckDB cannot read that way
        (``JOIN … USING``, several statements, a catalog query) loads them all.
        SQL chained onto the returned relation that names a group the statement
        didn't needs a fresh ``ags.sql()`` (or ``ags.connection``, which loads
        every group).

        A group that cannot be a table (see [`table`][laterite.Ags4File.table])
        is never loaded: a statement reading it raises
        [`Ags4Error`][laterite.Ags4Error], and a statement naming only the
        other groups runs. Its name is free in the engine, so
        ``CREATE TABLE LOCA AS …`` makes a table of your own that later
        statements read."""
        self._register_referenced(query)
        return self._sql(query)

    def at(
        self,
        group: str,
        values: Iterable[object],
        *,
        by: Literal["_id"] | None = None,
        strict: bool = False,
    ) -> AgsQuery:
        """Filter to a parent entity's records — ``ags.at("LOCA", ["BH01", "BH02"])``
        returns an [`AgsQuery`][laterite.AgsQuery] whose ``sub[code]`` yields only the rows of each
        group whose ``{group}_ID`` (e.g. ``LOCA_ID``) is in ``values``, materialising
        only the matching rows (explore a huge file without a huge frame). Chain to
        narrow further (``.at("SAMP", […])``); ``sub.groups`` is the related groups and
        ``sub.frames()`` pulls them all at once. Groups carrying none of the keys pass
        through unfiltered. Raises ``ValueError`` when no group in the file carries
        ``{group}_ID`` (``GEOL`` has none) — so a loop over files checks
        ``group in ags`` first.

        ``by="_id"`` keys on row identity instead, for a group whose ``{group}_ID``
        is optional or absent: ``ags.at("SAMP", ids, by="_id")`` keeps the SAMP rows
        whose ``_id`` is in ``ids`` and the rows of SAMP's **direct** children whose
        ``_parent_id`` is. For a richer predicate, ``.query("SELECT …").filter("…")``.

        A value that no group carrying the key column has a row for selects
        nothing, so it warns (``UserWarning``) naming the values not found;
        ``strict=True`` raises ``ValueError`` instead. See
        [`AgsQuery.at`][laterite.AgsQuery.at]."""
        return AgsQuery(self)._add_at(group, values, by, strict)

    def query(self, sql: str) -> AgsQuery:
        """Start a lazy, chainable query over the file's groups by clean name — the
        fluent counterpart to [`sql`][laterite.Ags4File.sql]. Where ``sql()`` hands back a raw DuckDB
        relation (ending the chain), ``query()`` returns an [`AgsQuery`][laterite.AgsQuery] you keep
        building (``.filter()``, ``.select()``, ``.at()``) and cash out with a terminal
        (``.frame()`` / ``.to_polars()`` / ``.to_pandas()`` / ``.relation()``)."""
        return AgsQuery(self, base=sql)

    def pipe(self, fn: Callable[..., Any], /, *args: Any, **kwargs: Any) -> Any:
        """Apply ``fn(self, *args, **kwargs)`` and return its result — a functional
        escape hatch to slot a custom step into a chain
        (``read(p).pipe(my_transform).save(out)``) without leaving the fluent flow."""
        return fn(self, *args, **kwargs)

    def register(self, name: str, frame: Any) -> None:
        """Register YOUR frame (polars / pandas / pyarrow / arro3) into the
        engine as ``name``, so ``sql()`` can join it against the AGS groups."""
        native = frame.to_native() if hasattr(frame, "to_native") else frame
        # Force DuckDB's pyarrow-free Arrow-capsule path for capsule-exposing
        # frames (polars / pyarrow / arro3); a bare polars frame would route
        # through polars.to_arrow() and pull in pyarrow.
        if hasattr(native, "__arrow_c_stream__"):
            native = ArrowStream(native)
        self._engine().register(name, native)

    def close(self) -> None:
        """Close the in-memory DuckDB engine if one was created. Idempotent.
        NOTE: relations from ``sql()`` become invalid once closed — materialise
        (``.df()`` / ``pl.DataFrame(rel)``) before closing."""
        if self._con is not None:
            self._con.close()
            self._con = None
            self._registered.clear()

    def __enter__(self) -> Self:
        return self

    def __exit__(self, *exc: object) -> bool:
        # __exit__ == close() — the duckdb convention (NOT sqlite3's commit).
        self.close()
        return False

    # No __del__ close on purpose: a relation from sql() holds the connection
    # alive by refcount, so a one-liner `read(p).sql(q).df()` works even with the
    # handle unbound. The connection is released when the handle AND any
    # outstanding relations are gone (or explicitly via close() / `with`).

    @property
    def text(self) -> str:
        """Spec-correct AGS4 as text (CRLF, every field quoted, ``"``→``""``) for
        every group of the handle in file order (the ``groups`` [`read`][laterite.read]
        kept), under the file's own headings — byte-faithful to the source DATA values,
        re-emitted Rust-side from the retained parse (no per-cell rows cross the
        boundary on read). Memoised (the emit is O(size)).

        A DATA row with more fields than its group has headings cannot be
        written back whole, so this raises [`Ags4Error`][laterite.Ags4Error]
        naming the group and the line, unless [`read`][laterite.read] was given
        ``truncate_excess_fields=True``, which writes the row without its
        extra values."""
        for code in self.groups:
            refusal = self._excess_refusal(code)
            if refusal is not None:
                raise refusal
        return self._emitted()

    def _emitted(self) -> str:
        """The re-emit behind [`text`][laterite.Ags4File.text], without its
        refusal: for a writer that has asked its own question first."""
        if self._text is None:
            self._text = self._p["_handle"].emit()
        return self._text

    @property
    def bytes(self) -> builtins.bytes:
        """[`text`][laterite.Ags4File.text] encoded UTF-8 — the on-disk / wire form [`save`][laterite.Ags4File.save] writes.
        AGS4 is a text format, so ``bytes`` is just ``text.encode("utf-8")``. Memoised."""
        if self._bytes is None:
            self._bytes = self.text.encode("utf-8")
        return self._bytes

    def validate(
        self,
        *,
        dict_version: Edition | None = None,
        warnings: bool = True,
        fyi: bool = False,
        warnings_as_errors: bool = False,
        check_files: bool = False,
        encoding: str | None = None,
        dictionary: str | Path | builtins.bytes | None = None,
        dict_replace: bool = False,
        max_findings_per_rule: int | None = None,
    ) -> Self:
        """Validate this file against the AGS4 rules and return ``self`` (chainable —
        ``read(p).validate().query(...)``); the outcome lands on [`report`][laterite.Ags4File.report]. Same
        engine as the module-level [`validate`][laterite.validate], run on the source this handle was
        read from (so line numbers match the original file). A handle built without a
        retained source validates its spec-correct re-emit instead.

        Severity tiers track importance, like a compiler: **errors and WARNINGs show
        by default** (``warnings=True``); pass ``warnings=False`` to drop to
        errors-only, and ``fyi=True`` to add the low-signal FYI tier. (The ``compat``
        shim keeps its own python-ags4-faithful defaults, unaffected by this.)

        Those decide what the report **shows**. What it **concludes** is decided by
        errors alone, so a file carrying only warnings is
        [`is_valid`][laterite.Report.is_valid] with a non-zero
        [`count`][laterite.Report.count]. ``warnings_as_errors=True`` makes warnings
        fatal too — a compiler's ``-Werror``, and opt-in for the same reason. FYIs
        never decide anything.

        **Certificate short-circuit:** if this handle carries an ``index=`` certificate
        (from [`read`][laterite.read]), it is offered to the engine, which decides whether
        it can answer *this* question — and skips the rules only if it can answer it
        **completely**. A cert vouches for a tier only when it actually **measured** that
        tier and found it empty, so an errors-only check on a clean file skips, a
        ``warnings=True`` check skips only if the cert measured zero warnings, and a cert
        from a different rule engine is never trusted at all.

        The decision is **not made here.** It is made once, in the shared trust model, for
        every surface. This method used to make it itself, with its own conjunction of
        predicates — and so did the CLI, the Node package, and the browser, each slightly
        differently.

        ``check_files=True`` is never answered from a certificate: Rule 20's on-disk
        ``FILE/`` tree can be deleted without changing a byte of the ``.ags``, so no
        statement about the file's bytes can speak for it. It runs live, every time — and
        on a ``bytes``/``str`` handle, which has no directory to look in, it raises
        [`WorldCheckRequiresSourceError`][laterite.WorldCheckRequiresSourceError] rather
        than reporting Rule 20 clean.

        ``dictionary=`` overlays a custom AGS4 dictionary (laterite-dev#568) — a path or the raw
        ``.ags``/JSON bytes of one — so a bespoke group hung off a standard one validates
        as first-class rather than being flagged unknown. The base edition is detected from
        the dictionary itself; ``dict_version=`` forces it, or ``dict_replace=True`` drops
        it for a full replacement (the two cannot be combined). Re-parenting or overriding a
        standard heading is honoured **and** reported as a warning.

        ``max_findings_per_rule=N`` keeps at most ``N`` findings per rule, as
        [`validate`][laterite.validate] does; the verdict and counts still cover every
        finding, and [`Report.truncated`][laterite.Report.truncated] names the rules
        that were cut."""
        self._last_dict_version = dict_version
        self._last_dictionary = dictionary
        self._last_dict_replace = dict_replace
        if self._src is not None:
            path, txt, data = self._src
        else:
            path, txt, data = None, self.text, None
        # The handle already holds the parse of this source; parsing it again cost
        # as much as the read did (#1090). Only a different decoder needs a fresh
        # parse: an `encoding=` other than read()'s, or any encoding on a `text=`
        # read, which read() parsed as UTF-8 whatever it was told.
        same_parse = (
            self._src is not None
            and encoding in (None, self._encoding)
            and (txt is None or self._encoding is None)
        )
        r = _run_check(
            path,
            txt,
            data,
            dict_version=dict_version,
            warnings=warnings,
            fyi=fyi,
            warnings_as_errors=warnings_as_errors,
            check_files=check_files,
            encoding=encoding if encoding is not None else self._encoding,
            dictionary=dictionary,
            dict_replace=dict_replace,
            cert=self._cert,
            # Never strict here — see the module-level door's comment: a cert
            # this handle inherited from `read(index=)` was asserted THERE.
            strict_cert=False,
            retained=self._p["_handle"] if same_parse else None,
            max_findings_per_rule=max_findings_per_rule,
        )
        self._report = Report(raise_for(r))
        return self

    @property
    def report(self) -> Report:
        """The [`Report`][laterite.Report] from the most recent [`validate`][laterite.validate] (raises if
        ``validate()`` has not been called on this handle yet)."""
        if self._report is None:
            raise AttributeError("call .validate() before reading .report")
        return self._report

    def _source_bytes(self) -> builtins.bytes:
        """The ORIGINAL source bytes this handle was read from — what a certificate
        indexes and fingerprints. NOT the spec-correct re-emit [`bytes`][laterite.Ags4File.bytes], which
        can differ from a non-canonically-formatted on-disk file. A path re-reads the
        file; raw ``data=`` is returned as-is; ``text=`` is UTF-8-encoded; a
        synthesised handle (no retained source) falls back to the re-emit."""
        if self._src is None:
            return self.bytes
        path, text, data = self._src
        if path is not None:
            return _read_input(path)
        if data is not None:
            return data
        assert (
            text is not None
        )  # path/data both None => this handle was read from text=
        return text.encode("utf-8")

    def certify(
        self,
        path: str | Path | None = None,
        *,
        dict_version: Edition | None = None,
        dictionary: str | Path | builtins.bytes | None = None,
        dict_replace: bool = False,
    ) -> Path:
        """Mint this file's ``.ags.idx`` validity **certificate** — an error-clean
        validation plus a byte-offset index — and write it beside the file.

        ``certify`` **runs the validation itself**, with every severity tier on, and
        records what the rules actually returned. It used to require a prior
        [`validate`][laterite.validate] and then vouch for whatever that had found — which
        meant the certificate's contents were an *assertion by the caller*, and the
        caller got them wrong: the mint took ``warnings=0, fyi=0`` as default arguments
        and nothing ever passed them, so every certificate this library produced claimed
        to have measured zero warnings without having looked.

        It refuses a file with **errors**. Warnings and FYI findings are *recorded*, not
        fatal — a delivery may legitimately carry them, and a certificate that counted
        them honestly can still answer an errors-only question.

        A prior ``validate()`` on this handle is not needed, but it is not wasted either.
        If the handle's latest [`report`][laterite.Ags4File.report] came from a run with
        every tier on (``validate(fyi=True)``), with the same edition, dictionary and
        encoding as this mint and no ``check_files``, the mint uses that run's counts
        instead of running the rules a second time. That only happens when the source
        bytes still parse exactly as the handle read them. If not, or if the report
        asked less, ``certify`` validates as above. The certificate is the same either way.

        Pass ``dict_version=`` to certify against a forced edition; by default it uses the
        edition of the last [`validate`][laterite.validate] on this handle (or auto-resolves
        from ``TRAN_AGS``). ``dictionary=`` / ``dict_replace=`` certify against a custom
        ``--dict`` overlay (laterite-dev#568) and stamp its identity into the cert, so a later
        ``read(index=...)`` that names a different dictionary revalidates rather than
        inheriting a stale verdict; both default to the last ``validate`` on this handle.
        A later ``read(..., index=...)`` consumes the cert.

        ``path`` is the certificate's **output** location and defaults to
        ``<source>.idx`` (``delivery.ags`` → ``delivery.ags.idx``); a handle read from
        text/bytes has no source path, so pass ``path=`` explicitly. It is *not* a file
        to certify — certify refuses to overwrite the source file or any existing
        non-certificate file, so ``certify(p)`` reusing your ``.ags`` path can't destroy
        it. Returns the written ``Path``. The certificate indexes the original source
        bytes, which must be UTF-8 (the byte index rejects other encodings). For the
        certificate **bytes** in memory (no file), use [`certify_bytes`][laterite.Ags4File.certify_bytes]."""
        src_path = self._src[0] if self._src is not None else None
        if path is None:
            if src_path is None:
                raise Ags4Error(
                    "no source path to derive the .ags.idx location from; pass "
                    "certify(path=...) for a handle read from text/bytes"
                )
            path = f"{src_path}.idx"
        path = Path(path)
        # `path` is where the .ags.idx is WRITTEN, never a file to certify. Guard the
        # data-loss footgun `read(p).validate().certify(p)` (reusing the source path),
        # and more generally refuse to clobber any existing non-certificate file —
        # certify only ever writes or replaces an .ags.idx.
        if src_path is not None and path.resolve() == Path(src_path).resolve():
            raise Ags4Error(
                f"certify(path=...) is the .ags.idx OUTPUT location, not the file to "
                f"certify — refusing to overwrite the source file {path}. Omit path to "
                f"write <source>.ags.idx, or pass an explicit .idx output path."
            )
        if (
            path.is_file()
            and path.stat().st_size
            and not path.read_bytes()[:64].lstrip().startswith(b"{")
        ):
            raise Ags4Error(
                f"refusing to overwrite {path}: it is not a laterite certificate "
                "(certify writes or replaces an .ags.idx). Pass a new path, or the "
                "existing .ags.idx to replace."
            )
        path.write_bytes(self._mint(dict_version, dictionary, dict_replace).to_json())
        return path

    def certify_bytes(
        self,
        *,
        dict_version: Edition | None = None,
        dictionary: str | Path | builtins.bytes | None = None,
        dict_replace: bool = False,
    ) -> builtins.bytes:
        """Mint this file's ``.ags.idx`` validity **certificate** and return its bytes
        in memory — the filesystem-free twin of [`certify`][laterite.Ags4File.certify].
        Same behaviour (it runs the validation itself unless a matching every-tier
        ``validate()`` on this handle already did, refuses a file with errors, and
        records the warning/FYI counts it measured) and the same output, so the bytes
        interop with ``read(index=...)``, the CLI ``--index``, and the browser cert.

        Ideal for a web backend that wants to hand the certificate straight to an
        upload or object store without a temp-file round-trip — the certify analog of
        [`transport.lock_bytes`][laterite.transport.lock_bytes]. Returns the certificate JSON as ``bytes``.

        Raises:
            Ags4Error: If the file has error-severity findings (it cannot be certified).
            UnsupportedEditionError: The file's ``TRAN_AGS`` names AGS3 (exit code 4).
        """
        return self._mint(dict_version, dictionary, dict_replace).to_json()

    def _mint(
        self,
        dict_version: Edition | None,
        dictionary: str | Path | builtins.bytes | None = None,
        dict_replace: bool = False,
    ) -> _native.Sidecar:
        """Mint the ``Sidecar`` over the ORIGINAL source bytes.

        The mint validates; it is not told a verdict. There is no longer a parameter
        through which a caller could assert one — which is what the old ``assemble``
        signature (``warnings=0, fyi=0``) invited, and what every cert this library
        minted got wrong.

        The edition input is the caller's, not a guess: an explicit ``dict_version=``
        wins, else the one the last [`validate`][laterite.validate] on this handle used,
        else auto-resolution from ``TRAN_AGS``. The custom ``--dict`` overlay follows the
        same rule — an explicit ``dictionary=`` wins, else the last validate's.

        The handle's latest [`report`][laterite.Ags4File.report] goes along with its parse,
        and the native mint decides whether it can stand in for the rules (#1096). It can
        only if that run had every tier on, judged this handle's parse under the same
        edition, dictionary and decoder, and the source bytes still parse the same. Python
        only passes the engine's own native findings object along; it cannot build one.
        """
        from datetime import UTC, datetime

        # An explicit `dictionary=` brings its own `dict_replace`; falling back to the last
        # validate's overlay inherits that run's replace flag too.
        if dictionary is None:
            dictionary = self._last_dictionary
            dict_replace = dict_replace or self._last_dict_replace
        dict_path, dict_bytes = _split_dict(dictionary)
        try:
            return _native.Sidecar.mint(
                self._source_bytes(),
                datetime.now(UTC).isoformat(),
                dict_version=dict_version
                if dict_version is not None
                else self._last_dict_version,
                encoding=self._encoding,
                dict_path=dict_path,
                dict_bytes=dict_bytes,
                dict_replace=dict_replace,
                retained=self._p.get("_handle"),
                measured=None if self._report is None else self._report._r["_found"],
            )
        except _native.BadDictionary as e:
            # A dictionary the mint cannot use is the caller's argument: BadDictError,
            # exit 5, as it is on `validate`, not the mint's "cannot certify".
            raise BadDictError(str(e)) from None
        except _native.UnsupportedEdition as e:
            # An AGS3 `TRAN_AGS`: the edition `read` and `validate` refuse (exit 4), not
            # the mint's "cannot certify".
            raise UnsupportedEditionError(str(e)) from None
        except ValueError as e:
            # The native mint refuses an error-carrying file. Surface it as the library's
            # own error type, not a bare ValueError.
            raise Ags4Error(str(e)) from None

    def save(self, path: str | os.PathLike[str]) -> Path:
        """Write spec-correct AGS4 to ``path`` (UTF-8 — [`bytes`][laterite.Ags4File.bytes]); returns the
        ``Path``. The inverse of [`read`][laterite.read]."""
        path = Path(path)
        path.write_bytes(self.bytes)
        return path

    def to_excel(
        self,
        path: str | os.PathLike[str] | None = None,
        *,
        groups: list[str] | None = None,
        recover_duplicate_headings: bool = False,
        truncate_excess_fields: bool = False,
    ) -> dict | builtins.bytes:
        """Write this file to an XLSX workbook — one sheet per group.

        With ``path`` given, writes the ``.xlsx`` there and returns the Rust
        writer's stats (``{"sheets_written", "rows_written", "warnings"}``); with
        ``path=None`` returns the ``.xlsx`` **bytes** in memory (no filesystem) — so
        an uploaded/in-memory AGS4 needn't hit disk.

        Rust-backed via ``laterite_ags4_excel`` (``rust_xlsxwriter``); openpyxl and
        pyarrow never enter the dep graph. Sheets carry the AGS HEADING / UNIT /
        TYPE / DATA layout. ``groups`` optionally fixes the sheet order (a subset or
        re-ordering of [`groups`][laterite.Ags4File.groups]); default is source order. The workbook is
        written from this handle's spec-correct [`bytes`][laterite.Ags4File.bytes], so it round-trips
        through [`from_excel`][laterite.from_excel] regardless of how the handle was read.

        A group that cannot be a table (a HEADING row naming one heading twice)
        is not written: asked for, by name or by leaving ``groups`` out, it
        raises the [`Ags4Error`][laterite.Ags4Error]
        [`table`][laterite.Ags4File.table] raises for that group. Left out of
        ``groups``, it does not stop the groups asked for.
        ``fix(risky=True)`` renames the repeat, and
        ``recover_duplicate_headings=True`` writes the group with the repeat
        suffixed ``__2``, as [`read`][laterite.read] names it.

        A group with a DATA row that has more fields than the group has
        headings is refused the same way, as [`table`][laterite.Ags4File.table]
        refuses it. ``truncate_excess_fields=True`` writes the row without its
        extra values, as does a handle [`read`][laterite.read] with it."""
        truncate = truncate_excess_fields or self._truncate
        # The converter refuses a repeated heading in words of its own; the
        # handle's are the ones every accessor uses. It never sees an extra
        # field: the re-emit below holds none, so this is where one is refused.
        refusal = self._file_refusal(groups, recover_duplicate_headings, truncate)
        if refusal is not None:
            raise refusal
        # One FS-free pass over the spec-correct bytes — no temp file either way.
        xlsx, stats = _native.ags4_bytes_to_xlsx(
            self._emitted().encode("utf-8"),
            groups,
            recover_duplicate_headings,
            truncate_excess_fields,
        )
        if path is None:
            return xlsx
        Path(path).write_bytes(xlsx)
        return dict(stats)

    def to_duckdb(
        self,
        path: str | os.PathLike[str],
        *,
        groups: list[str] | None = None,
    ) -> dict:
        """Persist this file's groups to a DuckDB database at ``path`` — one
        born-typed table per group under its clean 4-letter code, each carrying the
        content-addressed ``_id`` / ``_parent_id`` key columns, so the store is
        join-ready and version-diffable by ``_id``. The DuckDB counterpart to
        [`save`][laterite.Ags4File.save] (AGS4 text) and [`to_excel`][laterite.Ags4File.to_excel] (XLSX).

        Returns ``{"path", "tables_written", "rows_written"}`` (``path`` is the
        written ``Path``). ``groups`` optionally restricts / re-orders
        the tables written (a subset of [`groups`][laterite.Ags4File.groups]); default
        is every group, in source order.

        The tables are **always keyed** — unlike a [`table`][laterite.Ags4File.table]
        frame, which drops the ids for display: the joinable, diffable keys are the
        whole point of the relational store, and a persisted ``_id`` is the
        cross-version contract the ``read_ags`` DuckDB extension diffs on.

        Refuses to overwrite an existing ``path`` — a database file is not clobbered
        silently the way [`save`][laterite.Ags4File.save] rewrites an ``.ags``; remove
        it first to replace it."""
        path = Path(path)
        if path.exists():
            raise FileExistsError(
                f"{path} exists; to_duckdb writes a fresh database (remove it first)"
            )
        codes = list(self._p["group_order"] if groups is None else groups)
        # KeyError if a named group isn't in the file, before any file is created.
        for code in codes:
            self._g(code)
        import duckdb

        # Write each group straight from its keyed Arrow table into a connection
        # of the target file's own. Staging through the handle's engine would hold
        # a native copy of every group at once and leave them all on the handle
        # afterwards (#1095); this way one group's Arrow table is alive at a time
        # and the handle's engine is never touched — a caller-`register()`ed frame
        # lives there, so it can't leak in. A per-group CTAS (not
        # `COPY FROM DATABASE`) so `groups=` selects/orders exactly.
        con = duckdb.connect(str(path))
        rows = 0
        try:
            for code in codes:
                self._create_table(con, code)
                # fetchall(), not fetchone(): duckdb 2.0 keeps a result open until a
                # fetch comes back empty, and the next group's register() is refused
                # while one is open (#1139). count(*) always yields exactly one row.
                rows += con.execute(f'SELECT count(*) FROM "{code}"').fetchall()[0][0]
        finally:
            con.close()
        return {"path": path, "tables_written": len(codes), "rows_written": rows}

    @property
    def fix_report(self) -> FixResult | None:
        """The [`FixResult`][laterite.FixResult] from the [`fix`][laterite.fix] that produced this handle —
        what was applied and the findings that could **not** be mechanically fixed —
        or ``None`` for a handle not produced by [`fix`][laterite.fix]."""
        return self._fix_report

    def fix(
        self,
        *,
        risky: bool = False,
        only: list[FixableRule] | None = None,
        exclude: list[FixableRule] | None = None,
        dict_version: Edition | None = None,
        encoding: str | None = None,
        recode: Mapping[str, Mapping[str, str]] | None = None,
        on_code_case: CodeCaseMode = "keep",
        on_date_mismatch: DateMismatchMode = "values",
        dictionary: str | Path | builtins.bytes | None = None,
        dict_replace: bool = False,
    ) -> Ags4File:
        """Repair this file and return a new, repaired [`Ags4File`][laterite.Ags4File] — the fluent
        transform, so ``read(path).fix().validate().save(out)`` reads as one chain.
        The **safe** mechanical fixes (CRLF / BOM / embedded-CR / short-row pad /
        numeric reformat / a date column rewritten into its declared format when
        every value reads with certainty / TRAN delimiter+concatenator rows /
        whitespace trimmed off an otherwise-defined abbreviation) are applied;
        ``risky=True`` also applies the intent-guessing ones (duplicate-heading
        rename, date rewrites that need a guess, typography). ``only`` / ``exclude`` restrict which rules'
        fixes are applied — rule labels from [`fixable_rules`][laterite.fixable_rules]
        (the risk gate still applies, so a rule whose only fix is risky needs
        ``risky=True`` even when named in ``only``). ``dict_version`` / ``encoding``
        override the edition / source encoding — ``encoding`` defaults to the one this
        handle was [`read`][laterite.read] with, so a cp1252 file is re-read as cp1252.
        ``recode`` / ``on_code_case`` rewrite ABBR codes on request, and
        ``on_date_mismatch`` picks which side of a date column moves, as on the free
        [`fix`][laterite.fix]. The same engine the browser fix UI uses.

        ``dictionary=`` / ``dict_replace=`` judge the file against a custom dictionary,
        as on [`validate`][laterite.Ags4File.validate]. Left out, they default to the
        last ``validate`` on this handle, together with the ``dict_version`` that run
        used, so a fix answers the same dictionary as the report that prompted it.

        Non-destructive — the source on disk is untouched; persist the repaired handle
        with [`save`][laterite.Ags4File.save]. The [`FixResult`][laterite.FixResult] — what was applied and the residual
        findings — rides on the returned handle's [`fix_report`][laterite.Ags4File.fix_report]. The new handle
        inherits this one's ``backend`` / ``xn`` / ``u``. For the report itself (and the
        ``in_place=`` / ``out=`` write options) instead of a handle, call the free
        [`fix`][laterite.fix]."""
        if self._src is not None:
            p, t, d = self._src
        else:
            # A synthesised handle has no retained source — fix its re-emit.
            p, t, d = None, None, self.bytes
        # As `_mint` does: an explicit `dictionary=` brings its own `dict_replace`.
        # The inherited one brings the edition it was validated with too, since that
        # edition is the overlay's base and the dictionary is not the same without it.
        if dictionary is None and self._last_dictionary is not None:
            dictionary = self._last_dictionary
            dict_replace = dict_replace or self._last_dict_replace
            if dict_version is None:
                dict_version = self._last_dict_version
        report = fix(
            path=p,
            text=t,
            data=d,
            risky=risky,
            only=only,
            exclude=exclude,
            dict_version=dict_version,
            encoding=encoding if encoding is not None else self._encoding,
            recode=recode,
            on_code_case=on_code_case,
            on_date_mismatch=on_date_mismatch,
            dictionary=dictionary,
            dict_replace=dict_replace,
        )
        repaired = read(
            data=report.bytes, backend=self._backend, xn=self._xn, u=self._u
        )
        repaired._fix_report = report
        return repaired

    def with_group(
        self,
        code: str,
        frame: Any,
        *,
        units: Literal["dictionary"] | Mapping[str, str] | None = None,
        types: Literal["dictionary"] | Mapping[str, str] | None = None,
    ) -> Ags4File:
        """Replace group ``code`` with ``frame`` and return a new
        [`Ags4File`][laterite.Ags4File]: the whole file, with every other
        group as it was. For the edit [`fix`][laterite.Ags4File.fix] will not
        guess at, made with ordinary polars or pandas::

            ags = laterite.read(path)
            abbr = ags["ABBR"].unique(
                ["ABBR_HDNG", "ABBR_CODE"], keep="first", maintain_order=True
            )
            ags.with_group("ABBR", abbr).validate().save(out)

        **The other groups** are copied from this handle's source byte for
        byte: their headings, UNIT and TYPE rows and values exactly as the
        file has them.

        **The edited group** is written as [`build_ags4`][laterite.build_ags4]
        writes a group: its standard headings in dictionary order, then the
        headings the file's ``DICT`` declares for it in ``DICT`` order, each
        value formatted to its TYPE. ``frame`` may drop columns or add them;
        its column names are the headings. A value the read could not hold (a
        non-numeric cell in a numeric column reads as null) is written blank.

        Its UNIT and TYPE rows are the file's own by default, a blank kept
        blank. ``units=`` and ``types=`` change that:

        * ``"dictionary"`` fills each blank as ``build_ags4`` fills it, from
          the dictionary edition the file's ``TRAN_AGS`` names, then the
          file's ``DICT``;
        * a mapping of heading to value sets those headings by hand (a blank
          value stays blank); the rest stay the file's own.

        A column the source group did not have is filled as ``"dictionary"``
        fills a blank, whichever you choose: the file declares nothing for it.

        Nothing is validated: call [`validate`][laterite.Ags4File.validate] on
        the result as on any handle. The new handle reads in this one's
        encoding, backend and read options; a file read in ``cp1252`` stays
        ``cp1252``.

        Raises:
            ValueError: ``code`` is not one of [`groups`][laterite.Ags4File.groups]
                (``with_group`` replaces a group, it does not add one); a
                ``units=`` / ``types=`` mapping names a heading ``frame``
                lacks, or is neither ``"dictionary"`` nor a mapping; a value
                cannot be written in the file's encoding, or holds a line
                break."""
        if code not in self.groups:
            raise ValueError(
                f"with_group: the file has no group {code!r}; with_group replaces "
                "a group the file has and does not add one"
            )
        for name, arg in (("units", units), ("types", types)):
            if arg is not None and arg != "dictionary" and not isinstance(arg, Mapping):
                raise ValueError(
                    f"with_group {name}=: expected 'dictionary' or a mapping of "
                    f"heading to value, got {arg!r}"
                )
        # `_bridge` must outlive the native call, as in build_ags4.
        tables, _bridge = _frames_to_tables(
            [(code, frame)], None, None, caller="with_group"
        )
        try:
            data = _native.with_group(
                self._source_bytes(),
                code,
                tables[0][1],
                self._encoding,
                units if units is None or isinstance(units, str) else dict(units),
                types if types is None or isinstance(types, str) else dict(types),
            )
        except RuntimeError as e:
            raise Ags4Error(str(e)) from None
        return read(
            data=data,
            encoding=self._encoding,
            backend=self._backend,
            xn=self._xn,
            u=self._u,
            keys=self._keys,
            content_hash=self._content_hash,
            groups=self.groups,
            recover_duplicate_headings=self._recover,
            truncate_excess_fields=self._truncate,
        )

    def diff(
        self,
        other: Any,
        *,
        dict_version: Edition | None = None,
        encoding: str | None = None,
        dictionary: str | Path | builtins.bytes | None = None,
        dict_replace: bool = False,
        max_rows_per_group: int | None = None,
    ) -> dict:
        """Compare this file (the **baseline**) against ``other`` (the **revision** —
        a path, AGS4 text, bytes, or another [`Ags4File`][laterite.Ags4File]); returns the
        [`diff`][laterite.diff] ``RevisionDelta`` dict. Rows are matched by the group's KEY
        headings, cells compared through the typed value. ``encoding`` defaults to the
        one this handle was [`read`][laterite.read] with; ``dictionary``,
        ``dict_replace`` and ``max_rows_per_group`` are [`diff`][laterite.diff]'s."""
        return diff(
            self,
            other,
            dict_version=dict_version,
            encoding=encoding if encoding is not None else self._encoding,
            dictionary=dictionary,
            dict_replace=dict_replace,
            max_rows_per_group=max_rows_per_group,
        )

    def __repr__(self) -> str:
        return (
            f"<Ags4File groups={len(self.groups)} backend={self._backend!r} "
            f"tran_ags={self.tran_ags!r}>"
        )


class AgsQuery:
    """A lazy, chainable view over an [`Ags4File`][laterite.Ags4File]'s DuckDB engine — the single
    query type returned by [`Ags4File.at`][laterite.Ags4File.at] and [`Ags4File.query`][laterite.Ags4File.query]. Nothing
    runs until a terminal. Two modes share the type:

    **Multi-group fan-out** (from ``.at()``) — key-filter several related groups at
    once. ``q[code]`` materialises one group with every applicable ``.at()`` filter,
    ``q.frames()`` pulls all related groups, ``q.groups`` lists them. ``.at()`` filters
    accumulate (AND); a group not carrying a filter's key column passes through
    unfiltered. Filters are parameterised (no SQL injection on the value lists).

    **Single result** (from ``.query()``) — one relation out. ``.filter(pred)`` adds a
    SQL ``WHERE`` fragment, ``.select(*cols)`` projects, and any ``.at()`` filters
    narrow it; finish with ``.frame()`` (handle backend), ``.to_polars()``,
    ``.to_pandas()``, or ``.relation()`` (the raw DuckDB relation, to chain more SQL).

    ``.filter()`` / ``.select()`` / ``.query()`` build the single-result relation and
    don't apply to the multi-group accessors — mixing them raises rather than silently
    dropping a filter. Every chaining method returns a NEW ``AgsQuery`` (immutable
    builder); the parent handle's backend is inherited.

    Future: ``.filter()`` today takes a SQL predicate string (use ``.at()`` for
    parameterised value lists); a later release may also accept typed
    ``column=value`` keywords or column-expression objects for an
    injection-safe, discoverable form — see the reliquary / future-work register."""

    __slots__ = ("_base", "_filters", "_parent", "_predicates", "_projection")

    def __init__(
        self,
        parent: Ags4File,
        *,
        filters: list[tuple[str, str | None, list]] | None = None,
        base: str | None = None,
        predicates: list[str] | None = None,
        projection: list[str] | None = None,
    ) -> None:
        self._parent = parent
        # [(group, by, [values])] — .at(), parameterised IN; by is None ({group}_ID)
        # or "_id" (the group's `_id`, its direct children's `_parent_id`).
        self._filters = filters or []
        self._base = base  # a .query() SQL string, or None
        self._predicates = predicates or []  # SQL WHERE fragments — .filter()
        self._projection = projection  # [col, ...] — .select(), or None

    # --- chaining (immutable builder; each returns a new AgsQuery) -------------

    def _with(self, **changes: Any) -> AgsQuery:
        state = {
            "filters": self._filters,
            "base": self._base,
            "predicates": self._predicates,
            "projection": self._projection,
        }
        state.update(changes)
        return AgsQuery(self._parent, **state)

    def at(
        self,
        group: str,
        values: Iterable[object],
        *,
        by: Literal["_id"] | None = None,
        strict: bool = False,
    ) -> AgsQuery:
        """Add a parent-entity key filter — ``.at("LOCA", ["BH01", "BH02"])`` keeps only
        rows whose ``{group}_ID`` (e.g. ``LOCA_ID``) is in ``values``. Filters accumulate
        with AND, and a group that doesn't carry a given filter's key column passes
        through unfiltered, so one ``.at()`` chain narrows a whole related record set at
        once. The value list is bound as a parameterised ``IN`` (no SQL injection on the
        values), unlike the SQL-fragment ``.filter()``.

        ``by="_id"`` keys on row identity: ``group``'s own rows by ``_id``, and the rows
        of its **direct** children by ``_parent_id``. Once a query carries one,
        ``q[code]`` raises for a group no filter reaches (a grandchild, the parent, a
        sibling) rather than hand it back whole, and ``.groups`` leaves out a child
        with no ids, none of whose rows can be "at" one. It narrows ``q[code]`` /
        ``.frames()`` only — a ``.query()`` base names no group to tell the two
        columns apart by.

        A ``None`` in ``values`` under the default ``by`` warns: a blank ``{group}_ID``
        reads as null, which ``IN`` never matches, so the rows it stands for can only
        be reached with ``by="_id"``.

        A value is **not found** when no group carrying the key column has a row
        with it: a mistyped, wrong-case or padded ID. It selects nothing, so it
        warns, naming the values not found (the first few, then a count of the
        rest), and the result is what it would have been. Found is what the
        filter matches. A value is compared as the key column's own type and
        matches a cell only when the two are equal; nothing is rounded. Text
        matches a text key as written. A number matches a text cell written as
        that number in plain decimal: ``12.5`` finds ``"12.50"``, ``13`` does
        not, and no number finds ``inf`` or ``1_000``. Text written as a plain
        decimal number matches a numeric key: ``"7"`` finds ``7``. A value that
        cannot be compared (``"abc"`` against a numeric key, an object) matches
        no row and is reported not found. The check reads the
        file, not the query so far, so a value an earlier ``.at()`` already
        filtered out is still found. ``by="_id"`` is checked the same way, against
        ``group``'s ``_id`` and its direct children's ``_parent_id``. An empty
        ``values`` asks for nothing and stays silent, and a ``None`` is left out
        of this check (it has the warning above). This is the one read
        ``.at()`` makes before a terminal: the key column of the group named, then
        of the other groups carrying it only while a value is still unaccounted
        for.

        Args:
            group: The parent group code whose ``{group}_ID`` key column is filtered
                (e.g. ``"LOCA"``).
            values: The key values to keep — any iterable; an empty selection matches
                no rows.
            by: ``None`` (the default) filters ``{group}_ID``; ``"_id"`` filters the
                synthetic row identity, for a group whose ``{group}_ID`` is optional
                (``SAMP_ID``) or absent (``GEOL``).
            strict: ``True`` raises ``ValueError`` for a value not found, instead
                of warning — for a script that must not carry on past a missing
                hole.

        Returns:
            AgsQuery: A new query with the added filter (the builder is immutable).

        Raises:
            ValueError: No group in the file carries ``{group}_ID`` — the filter would
                narrow nothing, and used to hand back every row unremarked (#1093). With
                ``by="_id"``: neither ``group`` nor any direct child of it is in the file.
                With ``strict=True``: a value in ``values`` was not found.
        """
        return self._add_at(group, values, by, strict)

    def _add_at(
        self, group: str, values: Iterable[object], by: str | None, strict: bool
    ) -> AgsQuery:
        # Both public `.at()`s call this directly, so one `stacklevel` lands the
        # warnings on the caller's line from either.
        values = list(values)
        p = self._parent
        if by is None:
            key = f"{group}_ID"
            call = f".at({group!r}, …)"
            where = f"in any group carrying {key}"
            if not any(key in p.headings(g) for g in p.groups):
                raise ValueError(
                    f"no group in this file carries {key}, so .at({group!r}, …) would "
                    f"filter nothing — check {group!r} in the file first, or key on "
                    'row identity with by="_id"'
                )
            if any(v is None for v in values):
                _warnings.warn(
                    f"a None in .at({group!r}, …) matches no row: a blank {key} reads "
                    f'as null, which IN never matches — key on row identity with by="_id" '
                    "to reach those rows",
                    UserWarning,
                    stacklevel=3,
                )
        elif by == "_id":
            call = f'.at({group!r}, …, by="_id")'
            where = f"of {group} or of a direct child of it"
            if not any(g == group or p._parent_of(g) == group for g in p.groups):
                raise ValueError(
                    f"neither {group} nor any direct child of it is in this file, so "
                    f"{call} would filter nothing"
                )
        else:
            raise ValueError(f'.at() by= takes "_id" or None (got {by!r})')
        # A value nothing in the file carries selects nothing and, unreported,
        # reads as an empty result rather than a mistyped ID (#1246).
        asked, missing = self._not_found(group, by, values)
        if missing:
            named = ", ".join(repr(v) for v in missing[:_AT_NAMES_SHOWN])
            if len(missing) > _AT_NAMES_SHOWN:
                named += f", and {len(missing) - _AT_NAMES_SHOWN} more"
            message = (
                f"{call}: {len(missing)} of {asked} values matched no row {where}: "
                f"{named}"
            )
            if strict:
                raise ValueError(message)
            _warnings.warn(message, UserWarning, stacklevel=3)
        return self._with(filters=[*self._filters, (group, by, values)])

    def _not_found(self, group: str, by: str | None, values: list) -> tuple[int, list]:
        """How many distinct ``values`` were asked for, and those of them no row
        carries in any column a ``.at(group, …, by=by)`` filter narrows on, in the
        order given. It reads the parent file, never this query's filters, so a
        chained call is judged on what the file holds. A ``None`` is neither
        counted nor reported: under the default ``by`` it has its own warning,
        which says why it matches nothing, and a second one would only repeat it.

        One column of one group is read at a time, the group named first, and the
        walk stops once every value is accounted for — so a list of valid ids
        costs a single read, and only a value that is missing reaches every group
        carrying the key."""
        p = self._parent
        left = [v for v in values if v is not None]
        try:
            left = list(dict.fromkeys(left))
        except TypeError:
            left = list(left)  # an unhashable value: it can equal no cell
        asked = len(left)
        if by is None:
            key = f"{group}_ID"
            sources = [(g, key) for g in p.groups if key in p.headings(g)]
            sources.sort(key=lambda source: source[0] != group)
        else:
            sources = [(group, "_id")] if group in p else []
            sources += [(g, "_parent_id") for g in p.groups if p._parent_of(g) == group]
        pending = left
        for code, column in sources:
            if not pending:
                break
            cells = (
                self._heading_cells(code, column)
                if by is None
                else self._identity_cells(code, column)
            )
            if cells is not None:
                pending = self._unmatched(code, column, cells, pending)
        return asked, pending

    def _unmatched(
        self, code: str, column: str, cells: pl.Series, wanted: list
    ) -> list:
        """Those of ``wanted`` the filter's test matches no cell of ``cells``
        with, in order. ``cells`` is ``column`` of group ``code``."""
        text = cells.dtype == pl.String
        matched: dict[int, bool] = {}
        # Text against a text column is plain equality, on the cells already
        # read: the engine is not needed to say what it would match, and for a
        # list of ids it is not started.
        strings = [v for v in wanted if isinstance(v, str)] if text else []
        if strings:
            present = set(cells.filter(cells.is_in(strings)).to_list())
            matched.update((id(v), v in present) for v in strings)
        # Any other value is asked of the engine, with the filter's own test,
        # one value at a time. One with no comparand is not asked: it matches
        # nothing.
        sql_type = "VARCHAR" if text else self._columns(code)[column]
        unit = self._unit(code, column)
        rest = [
            v
            for v in wanted
            if id(v) not in matched and _comparand(sql_type, v, unit) is not None
        ]
        if rest:
            p = self._parent
            p._register(code)
            asks: list[str] = []
            params: list = []
            for value in rest:
                test, bound = _at_test(column, sql_type, [value], unit)
                asks.append(f'(SELECT coalesce(bool_or({test}), FALSE) FROM "{code}")')
                params.extend(bound)
            (flags,) = (
                p._engine().sql(f"SELECT {', '.join(asks)}", params=params).fetchall()
            )
            matched.update(zip(map(id, rest), flags, strict=True))
        return [v for v in wanted if not matched.get(id(v), False)]

    def _heading_cells(self, code: str, heading: str) -> pl.Series:
        # Built without the row identities and without the engine: keying is the
        # dominant cost of a group's table and this check never reads an id, and
        # a table registered here would stay for the handle's life (#1091).
        p = self._parent
        if p._xn == "string" and p._u == "string":
            table = p._arrow_table(code, False, False)
            return frame_from_arrow(table).get_column(heading)
        # xn="numeric" / u="numeric" cast columns in the engine, and the filter
        # runs on the cast column: a key declared `U` holds 12.5 there, not the
        # written "12.50". So read the engine's column, which those modes
        # register for any frame of this group anyway.
        p._register(code)
        rel = p._engine().sql(f'SELECT DISTINCT "{heading}" FROM "{code}"')
        return frame_from_arrow(rel).get_column(heading)

    def _identity_cells(self, code: str, column: str) -> pl.Series | None:
        # Through the engine, unlike a heading: the ids exist only on the keyed
        # table, which the terminal registers for this same group anyway, so
        # the keying is brought forward rather than paid twice. A keyless group
        # has no such column, and so no row a value could match.
        if column not in self._columns(code):
            return None
        rel = self._parent._engine().sql(f'SELECT DISTINCT "{column}" FROM "{code}"')
        return frame_from_arrow(rel).get_column(column)

    def filter(self, predicate: str) -> AgsQuery:
        """Add a SQL ``WHERE`` fragment to the single-result relation (e.g.
        ``.filter("LOCA_GL > 100 AND LOCA_TYPE = 'CP'")``), AND-ed with any others.
        Finish with a terminal (``.frame()`` / …). For a parameterised value list use
        ``.at()``; you compose the SQL fragment yourself, so don't interpolate
        untrusted values into it."""
        return self._with(predicates=[*self._predicates, predicate])

    def select(self, *columns: str) -> AgsQuery:
        """Project the single-result relation to ``columns``."""
        return self._with(projection=list(columns))

    def query(self, sql: str) -> AgsQuery:
        """Set (or replace) the base SQL the single-result relation reads from."""
        return self._with(base=sql)

    def pipe(self, fn: Callable[..., Any], /, *args: Any, **kwargs: Any) -> Any:
        """Apply ``fn(self, *args, **kwargs)`` and return its result — a functional escape
        hatch to slot a custom step into a query chain without leaving the fluent flow.

        Args:
            fn: A callable taking this [`AgsQuery`][laterite.AgsQuery] as its first argument.
            *args: Extra positional arguments forwarded to ``fn``.
            **kwargs: Extra keyword arguments forwarded to ``fn``.

        Returns:
            Whatever ``fn`` returns.
        """
        return fn(self, *args, **kwargs)

    # --- multi-group fan-out (from .at) ---------------------------------------

    def _guard_fanout(self) -> None:
        if self._base is not None or self._predicates or self._projection is not None:
            raise TypeError(
                "filter()/select()/query() build a single-result query — finish with "
                ".frame()/.to_polars()/.to_pandas()/.relation(); they don't apply to "
                "the multi-group q[code]/.frames() accessors. Use .at() for multi-group "
                "key filters."
            )

    def _key_column(
        self, group: str, by: str | None, code: str | None, cols: Container[str]
    ) -> str | None:
        """The column one ``.at()`` filter narrows ``code`` on, or ``None`` where it
        passes through. A ``by="_id"`` filter reaches ``code`` by parentage, not by
        the columns present: a related group that carries no ids (a keyless declared
        group) is still reached, and none of its rows can be "at" an id."""
        if by is None:
            key = f"{group}_ID"
            return key if key in cols else None
        if code == group:
            return "_id"
        if code is not None and self._parent._parent_of(code) == group:
            return "_parent_id"
        return None

    def _key_where(self, code: str | None, cols: dict[str, str]) -> tuple[str, list]:
        """The accumulated ``.at()`` filters on ``code`` as a WHERE clause + params,
        keeping only those that reach it (others pass through)."""
        clauses: list[str] = []
        params: list = []
        for group, by, values in self._filters:
            key = self._key_column(group, by, code, cols)
            if key is None:
                continue
            if not values or key not in cols:
                clauses.append("FALSE")  # an empty selection matches nothing
            else:
                # A `.query()` base names no group: the key's own group
                # declares its UNIT.
                unit = self._unit(group if code is None else code, key)
                test, bound = _at_test(key, cols[key], values, unit)
                clauses.append(test)
                params.extend(bound)
        return (" AND ".join(clauses) if clauses else "TRUE"), params

    def _unit(self, code: str, column: str) -> str:
        """The UNIT of ``column`` of ``code``, ``""`` for one that is no heading
        (``_id``). A ``DT`` key's UNIT decides how an ``.at()`` value is read as
        a date or time."""
        p = self._parent
        if code not in p:
            return ""
        # Not strict: a UNIT row short of its HEADING row reads as no UNIT.
        return dict(zip(p.headings(code), p.units(code), strict=False)).get(column, "")

    def _columns(self, code: str) -> dict[str, str]:
        # The table's own columns, not the headings: `by="_id"` filters the
        # synthetic `_id`/`_parent_id`, which a keyless group lacks. Each with
        # its engine type, which decides how a value is compared with it.
        p = self._parent
        p._register(code)
        table = p._engine().table(code)
        return dict(zip(table.columns, map(str, table.types), strict=True))

    @property
    def groups(self) -> list[str]:
        """The related groups — those at least one ``.at()`` filter reaches with a
        column to filter on (a ``by="_id"`` child that carries no ids is left out)."""
        self._guard_fanout()
        p = self._parent
        out = []
        for g in p.groups:
            headings = set(p.headings(g))
            for group, by, _ in self._filters:
                key = self._key_column(group, by, g, headings)
                if key is not None and (by is None or key in self._columns(g)):
                    out.append(g)
                    break
        return out

    def __contains__(self, code: str) -> bool:
        return code in self._parent

    def __getitem__(self, code: str) -> Any:
        """``code`` filtered by every applicable ``.at()`` key, materialised to the
        handle's backend. A group carrying none of the keys passes through — unless a
        ``by="_id"`` filter is present, when it raises ``ValueError`` instead."""
        self._guard_fanout()
        p = self._parent
        cols = self._columns(code)
        reached = [
            self._key_column(group, by, code, cols) for group, by, _ in self._filters
        ]
        # A heading filter's pass-through is old, tested behaviour (PROJ after
        # `.at("LOCA", …)`). An identity filter asks for the rows at one entity,
        # so a group it cannot reach handed back whole would mix every
        # borehole's rows into the answer (#1093).
        if all(k is None for k in reached) and any(
            by is not None for _, by, _ in self._filters
        ):
            raise ValueError(
                f'no .at() filter reaches {code}: a by="_id" filter narrows its '
                "group and that group's direct children only — add an .at() that "
                f"reaches {code}, or read it from the file"
            )
        where, params = self._key_where(code, cols)
        # Strip the synthetic _id/_parent_id for the frame unless the handle was
        # read(keys=True) — same default as the direct accessor (#303).
        select = "*" if p._keys else p._frame_select(code)
        rel = p._engine().sql(
            f'SELECT {select} FROM "{code}" WHERE {where}', params=params or None
        )
        return p._materialize(rel)

    table = __getitem__

    def frames(self) -> dict:
        """``{group: frame}`` for every related group, each filtered — pull a
        location's whole related record set in one call."""
        self._guard_fanout()
        return {g: self[g] for g in self.groups}

    # --- single-result terminals (from .query / .filter / .select) ------------

    def relation(self) -> duckdb.DuckDBPyRelation:
        """The built DuckDB relation (lazy — ``.df()`` / ``pl.DataFrame(rel)`` to
        materialise, or chain more SQL). Requires a base set via [`Ags4File.query`][laterite.Ags4File.query]
        / [`query`][laterite.AgsQuery.query]; ``.at()`` filters and ``.filter()`` predicates that apply to
        the base's columns narrow it, and ``.select()`` projects."""
        p = self._parent
        if self._base is None:
            raise TypeError(
                "no base to run — start a single-result query with .query('SELECT … "
                "FROM …'), or use the multi-group accessors q[code] / q.frames() "
                "after .at()."
            )
        if any(by is not None for _, by, _ in self._filters):
            raise TypeError(
                '.at(…, by="_id") narrows the multi-group q[code] / q.frames() only — '
                "a .query() base names no group to tell `_id` from `_parent_id` by. "
                "Filter the base on _id / _parent_id with .filter() instead."
            )
        preds = [f"({pred})" for pred in self._predicates]
        # The groups come from the base and the predicates only: the `.at()` key
        # clause names no table, and its `?` parameters would make DuckDB's
        # table-name extraction refuse the statement and load every group.
        p._register_referenced(
            f"SELECT * FROM ({self._base}) AS _q WHERE {' AND '.join(preds) or 'TRUE'}"
        )
        base = p._sql(self._base)  # schema only — doesn't execute
        cols = dict(zip(base.columns, map(str, base.types), strict=True))
        key_where, params = self._key_where(None, cols)
        clauses = [key_where] if key_where != "TRUE" else []
        clauses.extend(preds)
        where = " AND ".join(clauses) if clauses else "TRUE"
        sel = ", ".join(f'"{c}"' for c in self._projection) if self._projection else "*"
        return p._sql(
            f"SELECT {sel} FROM ({self._base}) AS _q WHERE {where}",
            params=params or None,
        )

    def frame(self) -> Any:
        """Materialise the single-result relation to the handle's backend
        (polars / pandas)."""
        return self._parent._materialize(self.relation())

    def to_polars(self) -> pl.DataFrame:
        """Materialise the single-result relation to a polars frame (pyarrow-free),
        regardless of the handle's default backend."""
        return frame_from_arrow(self.relation())

    def to_pandas(self) -> Any:
        """Materialise the single-result relation to a pandas frame (DuckDB's NumPy
        ``.df()``, pyarrow-free), regardless of the handle's default backend."""
        return self.relation().df()

    def __repr__(self) -> str:
        bits: list[str] = []
        if self._filters:
            bits.append(
                "at["
                + ", ".join(
                    f"{g}_ID in {v!r}" if by is None else f"{g}.{by} in {v!r}"
                    for g, by, v in self._filters
                )
                + "]"
            )
        if self._base:
            bits.append(f"query={self._base!r}")
        if self._predicates:
            bits.append("filter[" + " AND ".join(self._predicates) + "]")
        if self._projection is not None:
            bits.append(f"select{self._projection!r}")
        return f"<AgsQuery {' '.join(bits) or 'empty'}>"


def _run_check(
    path: str | None,
    txt: str | None,
    data: builtins.bytes | bytearray | memoryview | None,
    *,
    dict_version: Edition | None,
    warnings: bool,
    fyi: bool,
    warnings_as_errors: bool,
    check_files: bool,
    encoding: str | None,
    dictionary: str | Path | builtins.bytes | None,
    dict_replace: bool,
    cert: Any,
    strict_cert: bool,
    retained: Any = None,
    max_findings_per_rule: int | None = None,
) -> dict:
    """The one piece of plumbing under BOTH validate doors (#927).

    Module-level `validate` and `Ags4File.validate` present the same 8-knob
    caller surface and used to restate this native call separately — a knob
    addition cost four edits inside one package (both doors, the `.pyi`,
    `_cli.py`). The knob→engine mapping is now declared once; what stays
    per-door is genuinely per-door (how the source and certificate were
    obtained, and `strict_cert`). Deleting this makes the 14-argument call
    reappear twice, which is the test it was extracted against.
    """
    dict_path, dict_bytes = _split_dict(dictionary)
    if max_findings_per_rule is not None and (
        isinstance(max_findings_per_rule, bool)
        or not isinstance(max_findings_per_rule, int)
        or max_findings_per_rule < 0
    ):
        raise ValueError(
            "max_findings_per_rule must be a non-negative int or None, "
            f"not {max_findings_per_rule!r}"
        )
    return _native.run_check(
        path=path,
        text=txt,
        data=data,
        dict_version=dict_version,
        include_warnings=warnings,
        include_fyi=fyi,
        warnings_as_errors=warnings_as_errors,
        check_files=check_files,
        encoding=encoding,
        dict_path=dict_path,
        dict_bytes=dict_bytes,
        dict_replace=dict_replace,
        cert=cert,
        strict_cert=strict_cert,
        retained=retained,
        max_findings_per_rule=max_findings_per_rule,
    )


def _load_cert(index: str | os.PathLike[str]) -> _native.Sidecar:
    """Read and parse the ``.ags.idx`` certificate a caller named with ``index=``.

    One loader for both doors that take ``index=`` (and for ``lat validate
    --index``), because the failure has to be typed the same way from each. They
    used to read and parse it bare, so a file that was not a certificate escaped as
    a ``ValueError`` no ``except Ags4Error`` caught, and a missing one as a
    ``FileNotFoundError`` that did not say which of the two paths was missing.

    Raises:
        FileNotFoundError: The certificate could not be read. Also an
            ``Ags4Error`` (``exit_code`` 3), which the builtin this case used to
            raise was not.
        Ags4Error: The file is not a certificate (``exit_code`` 6). Also a
            ``ValueError``, which is what this case used to raise.
    """
    name = os.fspath(index)
    try:
        data = Path(index).read_bytes()
    except OSError as e:
        # A missing certificate is named in words, not the OS's: `lat validate
        # --index` prints this in its note, and the three launchers' runtimes each
        # phrase that one error differently.
        why = (
            "not found"
            if isinstance(e, builtins.FileNotFoundError)
            else e.strerror or e
        )
        raise _UnreadableCertError(f"cannot read certificate {name}: {why}") from e
    try:
        return _native.Sidecar.from_json(data)
    except ValueError as e:
        raise _NotACertError(f"{name} is not a valid .ags.idx certificate: {e}") from e


def validate(
    source: Any = None,
    *,
    text: str | None = None,
    index: str | os.PathLike[str] | None = None,
    dict_version: Edition | None = None,
    warnings: bool = True,
    fyi: bool = False,
    warnings_as_errors: bool = False,
    check_files: bool = False,
    encoding: str | None = None,
    dictionary: str | Path | builtins.bytes | None = None,
    dict_replace: bool = False,
    max_findings_per_rule: int | None = None,
) -> Report:
    """Run the AGS4.1 numbered-rules engine over a file and return its verdict as a
    [`Report`][laterite.Report]. This is the validate door: it answers *is this a conformant
    AGS4 file, and where does it break the rules?* — distinct from [`read`][laterite.read]
    (which loads the data into an [`Ags4File`][laterite.Ags4File] over DuckDB) and
    [`build_ags4`][laterite.build_ags4] (which emits AGS4 from your own data).

    The distinction the door draws is **un-validatable input vs rule violations**.
    Input that can't even be assessed — a missing path, bytes that aren't AGS4 or
    aren't UTF-8, a recognised-but-unsupported edition, an unknown
    ``dict_version`` — *raises*, because there is no meaningful verdict to give.
    Genuine *violations* of a parseable AGS4 file never raise: they come back as
    findings in the [`Report`][laterite.Report] (a file with nothing to say about it
    at all is a [`Report`][laterite.Report] with ``count == 0``).

    **Two doors take a certificate, and they answer different questions.** Pass
    ``index=`` here when the verdict is *all* you want: a vouched cert lets the
    engine answer from the bytes' hash and the stamp, skipping the parse as well as
    the rules. Reach for ``read(path, index=…).validate()`` when you want the data
    too — that route must parse to build the handle, so it skips only the rules and
    the cert saves less. Neither is a faster spelling of the other; they cost
    different amounts because they do different work.

    ``source`` is auto-detected the same way [`read`][laterite.read] does it: a single
    positional argument is sniffed as a path (when it exists on disk — the
    unambiguous case), a file-like (``.read()``), raw bytes, or in-memory AGS4
    text. Pass ``text=`` to be explicit for an ambiguous string (e.g. AGS4 content
    whose first line could be read as a filename).

    Severity tiers track importance, and the defaults are tuned for a human
    reading a delivery: **errors and WARNINGs surface by default**
    (``warnings=True``). Pass ``warnings=False`` for an errors-only report, and
    ``fyi=True`` to add the low-signal FYI tier on top. Those choose what the
    report **shows**; the **verdict** is decided by errors alone, so a file
    carrying only warnings comes back ``is_valid`` with a non-zero ``count``, and
    ``warnings_as_errors=True`` is the separate dial that makes warnings fatal
    (a compiler's ``-Werror``). The tiers are also carried
    on each row of [`Report.findings`][laterite.Report.findings] (``severity``), so a single
    ``validate(warnings=True, fyi=True)`` run can be split back apart downstream.
    (The `laterite.compat` python-ags4 shim keeps its own faithful
    defaults — ``check_files`` and the FYI tier on — rather than these.)

    Args:
        source: The AGS4 to validate, auto-detected — a path, a file-like, raw
            bytes, or in-memory AGS4 text. Mutually exclusive with ``text``.
        text: In-memory AGS4 text, given explicitly to bypass the ``source``
            sniff for an ambiguous string.
        index: Path to this file's ``.ags.idx`` certificate (keyword-only), minted
            by [`Ags4File.certify`][laterite.Ags4File.certify]. Strictly opt-in —
            there is no autodiscovery, because naming it asserts the cert is for
            *this* file. A fresh, same-engine, tier-covering cert answers the
            verdict **without parsing**; anything less runs the rules as normal and
            explains itself on
            [`Report.revalidate_reason`][laterite.Report.revalidate_reason].
        dict_version: The AGS edition whose dictionary the rules are projected
            from (e.g. ``"4.1"``); ``None`` resolves the edition from the file
            (see [`Report.resolution`][laterite.Report.resolution]). An unknown value raises
            [`BadDictError`][laterite.BadDictError].
        warnings: Include WARNING-tier findings alongside errors (default
            ``True``); ``False`` gives an errors-only [`Report`][laterite.Report].
        fyi: Also include the low-signal FYI tier (default ``False``).
        warnings_as_errors: Let warnings decide the verdict too (default
            ``False``). A separate question from ``warnings``, which only decides
            what is shown: without this a warning is reported and the file still
            passes. FYIs are never fatal, under this flag or any other.
        check_files: Run Rule 20 FILE-attachment checks against files on disk
            (default ``False``).
        encoding: WHATWG encoding label for path / bytes input (default UTF-8;
            ignored for ``text=``). Set it for legacy ``cp1252`` / ``latin1``
            deliveries so extended-ASCII cells decode correctly rather than
            surfacing as Rule 1 findings.
        dictionary: A custom AGS4 dictionary to overlay (laterite-dev#568) — a path or the raw
            ``.ags``/JSON bytes of one — so a bespoke group (or a re-parented or
            overridden standard heading) validates as first-class instead of being
            flagged unknown. The base edition is detected from the dictionary itself
            unless ``dict_version`` forces it or ``dict_replace`` drops it. Overrides
            of standard headings are honoured **and** reported as warnings.
        dict_replace: Treat ``dictionary`` as a full replacement — drop the bundled
            base entirely rather than overlaying it (default ``False``). Cannot be
            combined with ``dict_version``.
        max_findings_per_rule: Keep at most this many findings per rule (default
            ``None``, every finding). Past it a rule is only counted, so a file whose
            one defect repeats on every line costs the cap's worth of memory, not the
            file's worth. The verdict and every count still cover all findings, and
            [`Report.truncated`][laterite.Report.truncated] names the rules that were
            cut. ``0`` keeps no findings, only the counts.

    Returns:
        A [`Report`][laterite.Report] — ``is_valid`` for the verdict at a glance,
        ``count`` (split by ``errors`` / ``warnings`` / ``fyi``) for how much it
        found, and ``findings`` (a polars frame, one row per violation) for the detail.

    Raises:
        FileNotFoundError: ``source`` is a path that doesn't exist, or an IO
            error occurred reading it.
        NotAgs4Error: The input is not parseable AGS4 (no GROUP rows) or is not
            valid UTF-8.
        UnsupportedEditionError: The input is a recognised but unsupported
            edition (e.g. AGS3).
        BadDictError: ``dict_version`` is not a known edition, or ``dictionary`` is
            malformed / contradicts ``dict_replace``.
        ValueError: ``max_findings_per_rule`` is negative or not an ``int``.
        StaleCertError: ``index=`` names a certificate whose size / SHA-256 do not
            match this file. Raised **before** the rule engine runs, because the
            point of naming a cert is to skip that work — finding the mismatch
            afterwards would cost exactly what the caller was trying to save.
        Ags4Error: ``index=`` names a file that is not a certificate, or one
            that cannot be read at all. The second is a ``FileNotFoundError``
            too, as a missing ``source`` is.
    """
    path, txt, data = _resolve_source(source, text=text)
    # Loaded here, checked in the engine. The freshness comparison needs the
    # source BYTES, and the native layer is about to read them anyway — doing it
    # here would read a 25 MB delivery twice to save parsing it once, which is
    # most of the saving this parameter exists to deliver.
    cert = _load_cert(index) if index is not None else None
    r = _run_check(
        path,
        txt,
        data,
        dict_version=dict_version,
        warnings=warnings,
        fyi=fyi,
        warnings_as_errors=warnings_as_errors,
        check_files=check_files,
        encoding=encoding,
        dictionary=dictionary,
        dict_replace=dict_replace,
        cert=cert,
        # This door NAMED the cert, so a stale one is an error. `Ags4File.validate`
        # passes False: a cert it inherited from `read(index=)` was asserted
        # there, not here, and quietly re-validating is the right answer if the
        # file has since moved under it.
        strict_cert=cert is not None,
        max_findings_per_rule=max_findings_per_rule,
    )
    return Report(raise_for(r))


def read(
    source: Any = None,
    *,
    path: str | os.PathLike[str] | None = None,
    text: str | None = None,
    data: bytes | bytearray | memoryview | None = None,
    index: str | os.PathLike[str] | None = None,
    encoding: str | None = None,
    backend: Backend = "polars",
    xn: XnMode = "string",
    u: UMode = "string",
    keys: bool = False,
    content_hash: bool = False,
    groups: list[str] | None = None,
    recover_duplicate_headings: bool = False,
    truncate_excess_fields: bool = False,
) -> Ags4File:
    """Read AGS4 — from a path, a file-like, raw bytes, or in-memory text — into
    an [`Ags4File`][laterite.Ags4File] over an in-memory DuckDB engine. This is the front door
    to the read surface: the inverse of [`Ags4File.save`][laterite.Ags4File.save], and the source of
    the handle every later verb (``ags[code]`` / [`Ags4File.validate`][laterite.Ags4File.validate] /
    [`Ags4File.certify`][laterite.Ags4File.certify] / ``sql`` / ``at``) hangs off. To build AGS4 *from*
    your own data rather than parse it, reach for [`build_ags4`][laterite.build_ags4] instead.

    One positional ``source`` is auto-detected (path / file-like / bytes / AGS4
    text); when an input is ambiguous, name it with the keyword-only ``path=`` /
    ``text=`` / ``data=`` doors to skip the sniff. ``encoding`` (a WHATWG label,
    default UTF-8) governs how bytes / path input is decoded — ``text=`` is
    already a string and is untouched. ``backend`` picks the default frame type
    handed back by ``ags[code]`` — ``"polars"`` (default) or ``"pandas"`` — both
    pyarrow-free bridges off the DuckDB engine.

    ``xn`` controls AGS ``XN``-typed columns (numeric values that may carry a
    non-numeric qualifier — ``NP`` / ``<5`` / ``>100``). ``"string"`` (default)
    keeps them byte-faithful as text; ``"numeric"`` casts every column the
    file's TYPE row declares ``XN``, and every heading the dictionary types
    ``XN``, to ``Float64`` across the whole handle (``ags[code]`` / ``sql`` /
    ``at``), with non-numeric tokens becoming null. This is read-side only — [`Ags4File.save`][laterite.Ags4File.save] and the
    ``.text`` / ``.bytes`` doors stay byte-faithful regardless of the setting.
    (A fuller bidirectional XN treatment is future work.)

    ``u`` does the same for AGS ``U``-typed columns (a value with a variable
    format). A ``U`` value is always a number, but how it is written states its
    accuracy — ``12.50`` and ``12.5`` are different readings that a float cannot
    tell apart — so ``"string"`` (default) keeps the text. ``"numeric"`` casts
    every column the file's TYPE row declares ``U`` to ``Float64`` across the
    whole handle, a value that does not parse becoming null. It is independent
    of ``xn``, and read-side only on the same terms: [`Ags4File.save`][laterite.Ags4File.save]
    still writes each cell as the source had it.

    ``content_hash`` adds a ``_content_hash`` column: a **typed, blank-insensitive
    fingerprint of a row's whole value**, as against ``_id``, which fingerprints its
    *identity*. Two deliveries of borehole ``BH01`` with a corrected ``LOCA_GL``
    share an ``_id`` and differ in ``_content_hash`` — so ``DISTINCT ON
    (_content_hash)`` collapses rows that are genuinely identical while keeping a
    revised one. Cells are canonicalised through the same ``parse_value`` that
    ``merge``'s revision report trusts, so a formatting-only re-emit (``10.0`` →
    ``10.00``) is *not* a difference; a blank cell hashes as absent, so two
    deliveries with different heading sets still dedup on the columns they share.

    Two limits worth knowing before you rely on it. The hash is computed from one
    file using **that file's own TYPE row**, so two deliveries that disagree on a
    column's TYPE across the typed/free-text boundary (``2DP`` vs ``X``) will *not*
    dedup identical bytes — reconcile those with [`merge`][laterite.merge] instead.
    And it tells you *that* a row changed, never *which* cell — that is
    ``merge``'s revision report and ``diff``.

    ``index`` is the explicit path to this file's ``.ags.idx`` certificate (minted
    by [`Ags4File.certify`][laterite.Ags4File.certify]). It is strictly opt-in — there is no
    autodiscovery — because naming it asserts the cert belongs to *this* file.
    When given, the cert is loaded and freshness-checked against the source bytes
    (format version + size + SHA-256): a **fresh** cert is carried so a later
    default [`Ags4File.validate`][laterite.Ags4File.validate] can skip the rule engine, while a **stale**
    one fails fast with [`StaleCertError`][laterite.StaleCertError].

    ``groups`` keeps only the groups named: the handle lists, reads and writes
    those, in file order, and a name the file does not hold is not one of them.
    [`Ags4File.validate`][laterite.Ags4File.validate] still judges the whole
    source.

    ``recover_duplicate_headings`` reads a group whose HEADING row names one
    heading twice, which is otherwise refused, with the 2nd..nth occurrence
    renamed ``NAME__2``, ``NAME__3``, …, as ``lat read
    --recover-duplicate-headings`` names them. The names are not AGS4 headings:
    this is for reading the data out of a broken file. They are what the handle's
    accessors show; [`Ags4File.text`][laterite.Ags4File.text], ``save`` and
    ``validate`` keep the file's own.

    A DATA row with more fields than its group has headings (AGS4 Rules 4/5)
    has values that belong to no heading, so it cannot be read faithfully. The
    file still opens, but reading that group's rows, or writing the file
    (``text``, ``save``, ``to_excel``), raises [`Ags4Error`][laterite.Ags4Error]
    with ``exit_code`` 6, naming the group and the line, as ``lat read``
    refuses it. ``truncate_excess_fields=True`` reads and writes the row
    without its extra values, as ``lat read --truncate-excess-fields`` does.
    [`Ags4File.validate`][laterite.Ags4File.validate] reports the row either
    way.

    Args:
        source: The AGS4 to read, auto-detected as a path, a file-like, raw
            bytes, or in-memory AGS4 text. Leave as ``None`` and use one of the
            keyword doors below to be explicit.
        path: Explicit on-disk path to an AGS4 file (keyword-only).
        text: Explicit already-decoded AGS4 text (keyword-only); not subject to
            ``encoding``.
        data: Explicit raw AGS4 bytes (keyword-only).
        index: Path to this file's ``.ags.idx`` certificate (keyword-only).
            Opt-in, no autodiscovery; a fresh cert is carried to let a later
            [`Ags4File.validate`][laterite.Ags4File.validate] skip the rule engine.
        encoding: WHATWG encoding label for bytes / path input (keyword-only);
            defaults to UTF-8. Ignored for ``text=``. A byte it does not decode
            raises [`NotAgs4Error`][laterite.NotAgs4Error] rather than being
            replaced, so name the legacy encoding (``cp1252``, which decodes
            every byte) for a file that is not UTF-8.
        backend: Default frame type for ``ags[code]`` — ``"polars"`` (default)
            or ``"pandas"`` (keyword-only); both pyarrow-free.
        xn: Read-side handling of ``XN`` columns — ``"string"`` (default,
            byte-faithful) or ``"numeric"`` (cast to ``Float64``, non-numeric
            tokens to null) (keyword-only).
        u: Read-side handling of ``U`` columns — ``"string"`` (default, the
            written form kept) or ``"numeric"`` (cast to ``Float64``, a value
            that does not parse to null) (keyword-only).
        keys: Whether ``ags[code]`` / ``ags.table(code)`` frames INCLUDE the two
            synthetic content-addressed key columns ``_id`` / ``_parent_id``
            (keyword-only). Default ``False`` — frames carry AGS columns only. The
            relational ``.sql()`` layer always exposes the keys regardless, so
            cross-group joins (``s._parent_id = l._id``) work either way; a frame
            can opt in per call with ``ags.table(code, keys=True)``.
        groups: Keep only these groups (keyword-only); default every group.
        recover_duplicate_headings: Read a group that repeats a heading with
            the repeats suffixed ``__2``, ``__3``, … instead of refusing it
            (keyword-only); default ``False``.
        truncate_excess_fields: Read and write a DATA row with more fields
            than its group has headings without the extra values, instead of
            refusing its group (keyword-only); default ``False``.

    Returns:
        Ags4File: A handle over an in-memory DuckDB engine, carrying a fresh
        certificate when a matching ``index=`` was supplied.

    Raises:
        NotAgs4Error: The input has no GROUP row (an empty file), or holds a
            byte ``encoding`` does not decode (exit code 4).
        UnsupportedEditionError: The input is in AGS3's syntax (exit code 4).
        StaleCertError: If ``index=`` points at a certificate whose size /
            SHA-256 do not match the bytes just read — the source changed under
            the cert; rebuild it with ``read(...).validate().certify()``.
        FileNotFoundError: If ``index=`` names a certificate that cannot be read.
            It is an ``Ags4Error`` too.
        Ags4Error: If ``index=`` names a file that is not a certificate.
    """
    p, txt, raw = _resolve_source(source, path=path, text=text, data=data)
    res = _native.parse_arrow(
        path=p,
        text=txt,
        data=raw,
        encoding=encoding,
        recover_duplicate_headings=recover_duplicate_headings,
        groups=groups,
    )
    handle = Ags4File(
        raise_for(res),
        backend=backend,
        xn=xn,
        u=u,
        keys=keys,
        content_hash=content_hash,
        _src=(p, txt, raw),
    )
    handle._encoding = encoding  # so chained .validate()/.fix()/.diff() stay faithful
    handle._recover = recover_duplicate_headings
    handle._truncate = truncate_excess_fields
    if index is not None:
        cert = _load_cert(index)
        if not cert.is_fresh_for(handle._source_bytes()):
            raise StaleCertError(
                f"certificate {os.fspath(index)!r} does not match the file it was "
                "read for (size/SHA-256 differ) — the source changed under it; "
                "rebuild it with read(...).validate().certify()"
            )
        handle._cert = cert
    return handle


# `source` is the fluent-chain entry name (`laterite.source(x).validate()…`);
# `read` is the plain-verb name. Same callable — one surface, two vocabularies.
source = read


def _excel_convert(fn: Callable[..., Any], *args: Any) -> dict:
    """Call a native AGS4↔XLSX conversion fn and normalise its outcome: the stats
    PyDict becomes a plain ``dict``; the engine's "no valid AGS4 data" RuntimeError
    is re-raised as [`NotAgs4Error`][laterite.NotAgs4Error] to match the rest of the read surface."""
    try:
        return dict(fn(*args))
    except RuntimeError as exc:
        if "No valid AGS4 data" in str(exc):
            raise NotAgs4Error(str(exc)) from exc
        raise


def _excel_bytes_convert(fn: Callable[..., Any], *args: Any) -> tuple[bytes, dict]:
    """The in-memory twin of [`_excel_convert`][laterite._excel_convert] for the
    ``(bytes, stats)``-returning FS-free cores: normalise the stats to a plain
    ``dict`` and map the engine's "no valid AGS4 data" RuntimeError to
    [`NotAgs4Error`][laterite.NotAgs4Error]."""
    try:
        blob, stats = fn(*args)
        return blob, dict(stats)
    except RuntimeError as exc:
        if "No valid AGS4 data" in str(exc):
            raise NotAgs4Error(str(exc)) from exc
        raise


def _ags4_file_to_excel(
    path: str | os.PathLike[str],
    output: str | os.PathLike[str],
    groups: list[str] | None,
    options: tuple[bool, bool],
) -> dict:
    """An on-disk AGS4 file to an ``.xlsx`` file in one Rust pass. The path pass
    takes no read options, so with any given the file's own bytes go through the
    bytes pass: not a re-emit, which never holds a row the options are about."""
    if not any(options):
        return _excel_convert(
            _native.ags4_to_excel, os.fspath(path), os.fspath(output), groups
        )
    xlsx, stats = _excel_bytes_convert(
        _native.ags4_bytes_to_xlsx, Path(path).read_bytes(), groups, *options
    )
    Path(output).write_bytes(xlsx)
    return stats


def to_excel(
    source: Any = None,
    output: str | os.PathLike[str] | None = None,
    *,
    path: str | os.PathLike[str] | None = None,
    text: str | None = None,
    data: bytes | bytearray | memoryview | None = None,
    groups: list[str] | None = None,
    recover_duplicate_headings: bool = False,
    truncate_excess_fields: bool = False,
) -> dict | bytes:
    """Convert AGS4 to an XLSX workbook — one sheet per group.

    With ``output`` given, writes the ``.xlsx`` there and returns the Rust writer's
    stats (``{"sheets_written", "rows_written", "warnings"}``); with ``output=None``
    returns the ``.xlsx`` **bytes** in memory (no filesystem) — so an in-memory
    AGS4 workbook needn't hit disk on the way to an upload.

    Rust-backed via ``laterite_ags4_excel`` (``rust_xlsxwriter``); openpyxl and pyarrow
    never enter the dep graph. ``source`` is anything [`read`][laterite.read] accepts (a path /
    file-like / bytes / AGS4 text) or an already-[`read`][laterite.read] [`Ags4File`][laterite.Ags4File];
    ``groups`` optionally fixes the sheet order (a subset or re-ordering of the
    file's groups); default is source order.

    A group whose HEADING row names one heading twice is not written: asked
    for, by name or by leaving ``groups`` out, it raises the
    [`Ags4Error`][laterite.Ags4Error] that
    [`Ags4File.table`][laterite.Ags4File.table] raises for that group. Left out
    of ``groups``, it does not stop the groups asked for. A path
    that cannot be opened raises the ``FileNotFoundError``
    [`read`][laterite.read] raises for it, and a file that is not AGS4 to read
    at all (empty, or in AGS3's syntax) the
    [`NotAgs4Error`][laterite.NotAgs4Error] or
    [`UnsupportedEditionError`][laterite.UnsupportedEditionError] it raises;
    nothing is written.

    ``recover_duplicate_headings=True`` writes such a group with the repeat
    suffixed ``__2``, as [`read`][laterite.read] names it. A DATA row with more
    fields than its group has headings is refused as
    [`Ags4File.table`][laterite.Ags4File.table] refuses it;
    ``truncate_excess_fields=True`` drops the extra fields instead. A file
    written to ``output`` from a path is refused for such a row in any group,
    asked for or not, as ``lat`` refuses it; the other forms write through a
    handle, as [`Ags4File.to_excel`][laterite.Ags4File.to_excel] does, and
    refuse it only in the groups written."""
    options = (recover_duplicate_headings, truncate_excess_fields)
    if isinstance(source, Ags4File):
        return source.to_excel(
            output,
            groups=groups,
            recover_duplicate_headings=recover_duplicate_headings,
            truncate_excess_fields=truncate_excess_fields,
        )
    p, txt, raw = _resolve_source(source, path=path, text=text, data=data)
    if output is not None and p is not None:
        # A real on-disk AGS4 file → one Rust pass straight to XLSX (no re-emit).
        try:
            return _ags4_file_to_excel(p, output, groups, options)
        except (RuntimeError, OSError) as failed:
            if isinstance(failed, OSError) and not any(options):
                raise
            # This pass refuses a repeated heading in the converter's words,
            # not the handle's. A file that failed to convert is read once
            # more to see whether it holds one, so the group is named as
            # every other accessor names it.
            try:
                handle = read(path=p)
                refusal = handle._file_refusal(groups, *options)
                # This pass refuses a row's extra fields in a group not asked
                # for too, as `lat` does: name that one rather than none.
                for code in handle.groups if refusal is None else ():
                    refusal = handle._excess_refusal(code, truncate_excess_fields)
                    if refusal is not None:
                        break
            except (OSError, NotAgs4Error, UnsupportedEditionError) as unreadable:
                # A path that cannot be opened, or bytes that are not AGS4 to
                # read at all, are what `read` says they are, not the
                # converter's "schema error …" (#1374).
                raise unreadable from None
            except Ags4Error:
                # Not a file this surface reads at all: the first error stands.
                refusal = None
            if refusal is not None:
                raise refusal from None
            raise
    # bytes-out (output None) or a text/bytes source → go through a handle, whose
    # to_excel writes the spec-correct re-emit or returns the workbook bytes.
    return read(path=p, text=txt, data=raw).to_excel(
        output,
        groups=groups,
        recover_duplicate_headings=recover_duplicate_headings,
        truncate_excess_fields=truncate_excess_fields,
    )


def to_duckdb(
    source: Any = None,
    output: str | os.PathLike[str] | None = None,
    *,
    path: str | os.PathLike[str] | None = None,
    text: str | None = None,
    data: bytes | bytearray | memoryview | None = None,
    groups: list[str] | None = None,
) -> dict:
    """Persist AGS4 to a DuckDB database — one born-typed, keyed table per group.

    ``source`` is anything [`read`][laterite.read] accepts (a path / file-like / bytes /
    AGS4 text) or an already-[`read`][laterite.read] [`Ags4File`][laterite.Ags4File];
    ``output`` is the ``.duckdb`` path to write — **required**, since a database is a
    file with no bytes-in-memory form (unlike [`to_excel`][laterite.to_excel]). Returns
    ``{"path", "tables_written", "rows_written"}`` and refuses to overwrite an
    existing ``output``. ``groups`` optionally restricts / re-orders the tables.

    The functional twin of the fluent [`Ags4File.to_duckdb`][laterite.Ags4File.to_duckdb]
    (``read(src).to_duckdb(out)``). Each table carries the content-addressed
    ``_id`` / ``_parent_id`` keys, so the store joins and version-diffs by ``_id``."""
    if output is None:
        raise TypeError("to_duckdb requires an output path (a DuckDB database file)")
    if isinstance(source, Ags4File):
        return source.to_duckdb(output, groups=groups)
    p, txt, raw = _resolve_source(source, path=path, text=text, data=data)
    # The write never spins up the handle's engine (#1095), so there is none to close.
    return read(path=p, text=txt, data=raw).to_duckdb(output, groups=groups)


def from_excel(
    source: str | os.PathLike[str] | bytes | bytearray | memoryview,
    output: str | os.PathLike[str] | None = None,
    *,
    format_numeric_columns: bool = True,
    backend: Backend = "polars",
    xn: XnMode = "string",
    u: UMode = "string",
) -> dict | Ags4File:
    """Convert an AGS4-shaped XLSX workbook to AGS4.

    Rust-backed via ``laterite_ags4_excel`` (``calamine``). Each worksheet with a
    ``HEADING`` column becomes one group; columns not matching Rule 19's heading
    pattern are dropped. ``source`` is the ``.xlsx`` as a path **or raw workbook
    bytes** — so an uploaded ``.xlsx`` needn't hit disk. With ``output`` given,
    writes an AGS4 file and returns the Rust converter's stats; with
    ``output=None`` (default), returns a parsed [`Ags4File`][laterite.Ags4File] read straight from
    the conversion. ``format_numeric_columns`` (default ``True``) re-formats DATA
    cells to their column's TYPE precision so floats from XLSX keep trailing zeros;
    ``backend`` / ``xn`` / ``u`` apply only to the returned-handle form.

    A workbook path that cannot be opened raises the ``FileNotFoundError``
    [`read`][laterite.read] raises for such a path, and nothing is written."""
    fmt = bool(format_numeric_columns)
    if isinstance(source, (bytes, bytearray, memoryview)):
        # XLSX bytes → AGS4 bytes, in memory (no temp file at either end).
        ags, stats = _excel_bytes_convert(
            _native.xlsx_bytes_to_ags4, bytes(source), fmt
        )
        if output is not None:
            Path(output).write_bytes(ags)
            return stats
        return read(data=ags, backend=backend, xn=xn, u=u)
    src = os.fspath(source)
    import tempfile

    try:
        if output is not None:
            return _excel_convert(_native.excel_to_ags4, src, os.fspath(output), fmt)
        with tempfile.TemporaryDirectory() as d:
            tmp = Path(d) / "_from_excel.ags"
            _excel_convert(_native.excel_to_ags4, src, str(tmp), fmt)
            raw = tmp.read_bytes()
    except RuntimeError:
        # The converter words a workbook it cannot open as a schema error. Asked
        # of `read`, the same path is the error `read` raises for one it cannot
        # open; a workbook that is there is no AGS4 file, and the first error
        # stands.
        try:
            read(path=src)
        except OSError as unreadable:
            raise unreadable from None
        except (Ags4Error, ValueError):
            pass
        raise
    # Read from bytes (not the now-deleted temp path) so the handle is self-contained
    # — its `.validate()` / `.certify()` don't depend on a vanished file.
    return read(data=raw, backend=backend, xn=xn, u=u)


def dict_for(source: Any = None, *, text: str | None = None) -> tuple[str, str]:
    """``(edition, resolution)`` the engine would validate this file against —
    e.g. ``("4.1.1", "fallback")`` — without running rules."""
    path, txt, data = _resolve_source(source, text=text)
    p = raise_for(_native.parse_primitives(path=path, text=txt, data=data))
    return _native.resolve_dict(p.get("tran_ags"), None)


def editions() -> list[str]:
    """The AGS4 dictionary editions this build bundles, oldest first (``"4.0.3"``
    … ``"4.2"``): the values every ``dict_version=`` argument accepts. Read from
    the bundled dictionary, the same list the Rust crate's ``ags4::editions()``,
    Node's ``editions()`` and ``lat``'s ``--dict-version`` choices give."""
    return list(_native.registry_editions())


def list_rules() -> list[dict]:
    """The rule catalogue the engine enforces — one dict per AGS4 rule with
    ``rule`` (e.g. ``"10c"``), ``title``, ``checks`` (a plain-English summary),
    ``severity`` (``"error"`` / ``"fyi"`` / ``"mixed"``), ``fixable`` (whether
    [`fix`][laterite.fix] can repair it), and ``observations`` (the cited ``O-N`` divergence
    notes). Read-only and file-independent — sourced from the engine's gated rule
    metadata, so it always matches the rules ``validate`` actually runs."""
    import json

    return json.loads(_native.list_rules())["rules"]


def fixable_rules() -> list[dict]:
    """The AGS Format Rules whose findings [`fix`][laterite.fix] can repair — the
    subset of [`list_rules`][laterite.list_rules] with ``fixable=True`` (each a
    ``rule`` / ``title`` / ``severity`` dict). The ``rule`` labels are exactly the
    valid values for ``fix(only=…, exclude=…)`` and the [`FixableRule`][laterite.FixableRule]
    type, so you can discover what's fixable without memorising the list. Sourced
    from the same gated rule metadata as ``list_rules`` (which the engine gates
    against the fix engine's own ``FIXABLE_RULE_LABELS``)."""
    return [r for r in list_rules() if r.get("fixable")]


def engine_version() -> str:
    """The validation engine's own version — a hand-bumped semver, distinct from
    the wheel's since the two tiers split. Useful for humans and **useless as an
    identity**: edit a rule without bumping the crate and this does not move. Reach
    for [`engine_fingerprint`][laterite.engine_fingerprint] when you need to know
    what actually ran."""
    return _native.engine_version()


def engine_fingerprint() -> str:
    """The identity of the engine that produced a verdict — a build-time digest
    over every rule source, the dictionary and the rules catalogue.

    ``importlib.metadata.version("laterite")`` says which release you installed;
    this says what is inside it. The two are independent numbers, so the release
    version cannot answer "which rules ran" — only this can. Two surfaces (the
    wheel, the npm package, the browser build) reporting the same fingerprint
    **are** running the same rules; two reporting the same release number merely
    shipped together.

    It is also what an ``.ags.idx`` certificate stamps, which is what lets a later
    run tell "this verdict is still current" from "this verdict was made by a
    different engine" — so it is the right thing to quote in a bug report."""
    return _native.engine_fingerprint()


def _validate_fixable(
    names: list[FixableRule] | None, kw: str
) -> list[FixableRule] | None:
    """Reject a ``fix(only=…)`` / ``exclude=…`` label that isn't fixable, with a
    helpful message — the static [`FixableRule`][laterite.FixableRule] type catches
    it at type-check time, this catches a dynamic value at runtime."""
    if names is None:
        return None
    valid = {r["rule"] for r in fixable_rules()}
    bad = sorted(set(names) - valid)
    if bad:
        raise ValueError(
            f"fix({kw}=…): {bad} are not fixable rules; fixable rules are "
            f"{sorted(valid, key=lambda s: (int(''.join(filter(str.isdigit, s)) or 0), s))}"
        )
    return list(names)


@dataclasses.dataclass(frozen=True, slots=True)
class TranStamp:
    """The transmission a file represents — the caller's half of a synthesised ``TRAN``.

    The five fields are **required together** because all five are REQUIRED
    headings in the dictionary. A partial stamp doesn't merely look thin: it
    emits a ``TRAN`` that fails Rule 10b on every cell it leaves blank. Making
    them positional-or-keyword fields with no defaults means a half-stamp is a
    ``TypeError`` where you wrote it, not a finding buried in the output.

    ``TRAN_AGS``, ``TRAN_DLIM`` and ``TRAN_RCON`` are deliberately absent. They
    describe the syntax of the file the emitter is writing, so it fills them —
    a value you passed could only contradict the bytes.

    ``FILE_FSET`` is also absent: it references an associated file set (Rule 20),
    and offering it without the ``FILE`` group machinery would let you mint a
    reference to nothing.

    Example::

        laterite.build_ags4(
            frames,
            synthesise_metadata=True,
            tran=laterite.TranStamp(
                issue="1",
                date="2026-07-30",
                producer="Acme Ground Engineering",
                recipient="Client Ltd",
                status="FINAL",
            ),
        )
    """

    issue: str
    """``TRAN_ISNO`` — the issue sequence reference."""
    date: str
    """``TRAN_DATE`` — ``yyyy-mm-dd``."""
    producer: str
    """``TRAN_PROD`` — who produced the file."""
    recipient: str
    """``TRAN_RECV`` — who it is for."""
    status: str
    """``TRAN_STAT`` — e.g. ``"FINAL"``."""
    description: str | None = None
    """``TRAN_DESC`` — what was transferred. Optional."""
    remarks: str | None = None
    """``TRAN_REM`` — free remarks. Optional.

    On a **merge** these are appended to the provenance note rather than
    replacing it — both are true of the result, so both are written. On
    **build** there is no provenance note to append to (that concept only
    exists where inputs were reconciled), so this is ``TRAN_REM`` verbatim."""


class BuildResult:
    """What [`build_ags4`][laterite.build_ags4] hands back: a finished AGS4 file plus the verdict on it.

    Where [`read`][laterite.read] opens a file someone else wrote and [`validate`][laterite.validate] judges
    one, ``build_ags4`` *constructs* a fresh AGS4 file from your own per-group data —
    and this is what it returns. The whole point of a result object is that building
    and judging happen together: the same call that emits the bytes also runs them
    back through the validator, so you never hold output you haven't checked.

    The file lives in [`bytes`][laterite.BuildResult.bytes] (the canonical form — UTF-8, byte-faithful AGS4).
    Reach for [`text`][laterite.BuildResult.text] when you want it as a ``str`` for display or diffing, and
    [`save`][laterite.BuildResult.save] when you want it on disk; ``save`` writes the bytes verbatim and
    returns the `~pathlib.Path` it wrote, so it composes in a pipeline.

    [`findings`][laterite.BuildResult.findings] and [`fixes_applied`][laterite.BuildResult.fixes_applied] are the verdict, and what they hold
    depends on the ``mode`` you built under. In the default ``"autofix"`` mode the
    emitter applies the *safe* mechanical repairs first — padding decimals,
    normalising — counts them in [`fixes_applied`][laterite.BuildResult.fixes_applied], and leaves only what it
    couldn't safely fix (a missing required heading, say) in [`findings`][laterite.BuildResult.findings]; so a
    clean autofix build comes back with empty findings and a non-zero fix count. In
    ``"report"`` mode nothing is touched, [`fixes_applied`][laterite.BuildResult.fixes_applied] is ``0``, and every
    finding the validator raised is yours to act on. (``"strict"`` mode never yields
    a result with error-severity findings — it raises instead.) Each entry in
    [`findings`][laterite.BuildResult.findings] is a dict carrying its ``rule`` alongside the validator's
    per-finding detail.

    Attributes:
        bytes: The emitted AGS4 file as canonical UTF-8 ``bytes`` (byte-faithful).
        findings: The validator findings on those bytes — post-fix in ``"autofix"``
            mode, the full set in ``"report"`` mode. Each is a dict with a ``rule``
            key plus the validator's per-finding fields.
        applied: The ledger of safe mechanical fixes made during the build — each a
            ``{kind, label, rule, line, risk}`` dict, the same shape
            [`FixResult.applied`][laterite.FixResult.applied] carries (empty outside ``"autofix"`` mode).
        fixes_applied: Count of safe mechanical fixes applied during the build — just
            ``len(applied)`` (``0`` outside ``"autofix"`` mode).
        text: The bytes decoded as a UTF-8 ``str`` (read-only property).
    """

    __slots__ = ("applied", "bytes", "findings", "fixes_applied")

    def __init__(self, data: bytes, findings: list[dict], applied: list[dict]) -> None:
        self.bytes = data
        self.findings = findings
        self.applied = applied
        self.fixes_applied = len(applied)

    @property
    def text(self) -> str:
        return self.bytes.decode("utf-8")

    def save(self, path: str | os.PathLike[str]) -> Path:
        path = Path(path)
        path.write_bytes(self.bytes)
        return path

    def __repr__(self) -> str:
        return (
            f"<BuildResult {len(self.bytes)} bytes, "
            f"{len(self.findings)} finding(s), fixes_applied={self.fixes_applied}>"
        )


class BuildSaved:
    """What ``build_ags4(..., out=path)`` hands back: the verdict on a file already on disk.

    The to-disk twin of [`BuildResult`][laterite.BuildResult] — same
    [`findings`][laterite.BuildResult.findings] /
    [`applied`][laterite.BuildResult.applied] /
    [`fixes_applied`][laterite.BuildResult.fixes_applied] verdict, but the
    document lives at [`path`][laterite.BuildSaved.path] rather than on the
    result. There is deliberately no ``bytes`` here: the point of ``out=`` is
    a long-lived caller that does not want the whole file resident after the
    call, and a result quietly carrying it anyway would defeat that.

    Build-and-judge survives the trip to disk: the bytes are staged to a
    temporary file beside the destination and moved into place only after
    the verdict allows, so ``path`` never holds unjudged output — a
    ``mode="strict"`` failure raises with nothing written.

    Attributes:
        path: Where the judged AGS4 document was written.
        findings: The validator findings on the written bytes — post-fix in
            ``"autofix"`` mode, the full set in ``"report"`` mode.
        applied: The ledger of safe mechanical fixes made during the build
            (empty outside ``"autofix"`` mode).
        fixes_applied: Count of safe fixes applied — ``len(applied)``.
    """

    __slots__ = ("applied", "findings", "fixes_applied", "path")

    def __init__(self, path: Path, findings: list[dict], applied: list[dict]) -> None:
        self.path = path
        self.findings = findings
        self.applied = applied
        self.fixes_applied = len(applied)

    def __repr__(self) -> str:
        return (
            f"<BuildSaved {str(self.path)!r}, "
            f"{len(self.findings)} finding(s), fixes_applied={self.fixes_applied}>"
        )


def _typed_group_code(obj: Any) -> str | None:
    """The AGS group code if ``obj`` is a typed-graph node, else ``None``.

    The Python twin of laterite-node's ``instanceof AgsGroup`` test. Node has a
    shared ``AgsGroup`` base; the compiled ``#[pyclass]`` types here don't (their
    MRO is just ``[PROJ, object]``), so we key off identity instead: a compiled
    group is its class name being a known code in the native module; a
    ``laterite.dynamic`` passthrough carries its code on ``_ags_code``."""
    code = getattr(type(obj), "_ags_code", None)
    if isinstance(code, str):
        return code
    cls = type(obj)
    if cls.__module__ == "laterite._laterite_native" and cls.__name__ in _GROUPS:
        return cls.__name__
    return None


def _typed_graph_to_items(root: Any) -> list[tuple[str, pl.DataFrame]]:
    """Walk a typed PROJ tree depth-first into ``(code, polars frame)`` pairs —
    the Python twin of laterite-node's ``walkTree``. Only the headings you *set*
    become columns (entirely-unset ones are dropped, except KEY); the registry's parent→child links drive
    recursion via the ``<child>s`` accessors, so only the PROJ-rooted subtree is
    walked. Root-metadata groups (TRAN/UNIT/TYPE/ABBR/DICT, parent ``None``) and
    orphaned subtrees (a child whose intermediate parent is absent) aren't part
    of the tree, so the walk yields only PROJ's subtree. Those metadata groups
    are therefore absent from the output unless you pass
    ``synthesise_metadata=True`` (see [`build_ags4`][laterite.build_ags4]);
    without it they surface as Rule 14/15/17 findings rather than being filled
    in silently. Coverage for
    standard groups is identical to Node's walk by construction (same dictionary
    parent→child map); additionally — a Python-only superset, since Node has no
    passthrough surface — a custom group that ``read_typed`` hangs off a parent
    (a dynamic ``laterite.dynamic`` node on an undeclared ``<code>s`` accessor)
    is also carried, so a ``read_typed`` → ``build_ags4`` round trip is lossless."""
    buckets: dict[str, list[dict[str, Any]]] = {}

    def heading_names(code: str, node: Any) -> list[str]:
        desc = _GROUPS.get(code)
        if desc is not None:
            return [h.name for h in desc.headings]
        specs = getattr(type(node), "_ags_heading_specs", None)
        if specs:
            return [name for name, _type in specs]
        # Defensive: a validly-built typed node is either a dictionary group or a
        # dynamic node carrying _ags_heading_specs, so neither branch above misses.
        raise TypeError(  # pragma: no cover
            f"build_ags4: cannot determine headings for group {code!r}"
        )

    def visit(node: Any) -> None:
        code = _typed_group_code(node)
        if code is None:
            raise TypeError(
                "build_ags4: not a known typed AGS group instance "
                f"(got {type(node).__name__!r})"
            )
        names = heading_names(code, node)
        buckets.setdefault(code, []).append(
            {n: getattr(node, n.lower(), None) for n in names}
        )
        # Registry-declared children (standard parent→child links).
        declared = [f"{child.code.lower()}s" for child in _child_groups(code)]
        for accessor in declared:
            for kid in getattr(node, accessor, None) or []:
                visit(kid)
        # Passthrough children: read_typed hangs a *custom* group off its
        # parent's `<code>s` accessor via setattr (the registry doesn't know
        # that link), so it lives in the instance __dict__ rather than on a
        # declared accessor. Pick up any extra list of typed nodes so a
        # read_typed → build_ags4 round trip doesn't silently drop it.
        declared_set = set(declared)
        for attr, value in (getattr(node, "__dict__", None) or {}).items():
            if attr in declared_set or not isinstance(value, list) or not value:
                continue
            if _typed_group_code(value[0]) is not None:
                for kid in value:
                    visit(kid)

    visit(root)

    items: list[tuple[str, pl.DataFrame]] = []
    for code, rows in buckets.items():
        names = list(rows[0])  # every row of a group shares its heading set
        df = pl.DataFrame({n: [r[n] for r in rows] for n in names})
        # Emit only the headings you actually set: drop columns that are entirely
        # unset (None) so the typed-graph door matches the frames door — you emit
        # your data, not the full union schema. (Otherwise a sparse node emits
        # ~45 blank columns, and the unset edition-specific / PA ones trip
        # Rule 9 / 16.) An entirely-None column infers as polars `Null`, so that
        # dtype IS the "unset" signal. KEY headings are always kept — a missing
        # key must be flagged, not silently dropped — as are custom passthrough
        # groups (no descriptor), so a read_typed → build_ags4 round trip stays
        # lossless. A heading set to "" (not None) survives: that's a real value.
        desc = _GROUPS.get(code)
        if desc is not None:
            keys = {h.name for h in desc.headings if "KEY" in (h.status or "").upper()}
            drop = [
                c
                for c, dtype in df.schema.items()
                if dtype == pl.Null and c not in keys
            ]
            if drop:
                df = df.drop(drop)
        # A remaining all-None column (an unset KEY kept above, or a custom
        # group's column) infers as polars Null; the Arrow canonicaliser wants a
        # (possibly empty) string column, not a Null one — cast those.
        null_cols = [c for c, dtype in df.schema.items() if dtype == pl.Null]
        if null_cols:
            df = df.with_columns([pl.col(c).cast(pl.Utf8) for c in null_cols])
        items.append((code, df))
    return items


def _columns_of(frame: Any) -> list[str] | None:
    """The frame's column NAMES if they can actually be read, else ``None``.

    ``column_names`` is tried before ``.columns`` because the two mean different
    things across libraries: on polars and pandas ``.columns`` is the names, but
    on a ``pyarrow.Table`` it is the column *arrays*, which crashed the heading
    check's ``set()`` (#1000). Anything whose answer is not all strings reads as
    "no columns" rather than being guessed at.

    A plain ``getattr`` default only swallows AttributeError, but either
    attribute may be a *property that raises* — pyo3-arrow's ``PyTable.columns``
    imports its arro3 companion package and dies with ModuleNotFoundError in a
    venv without it, even though the object's ``__arrow_c_stream__`` capsule
    (the only thing the build consumes) is fine. Both probes below want "no
    columns", not a foreign import error, for such inputs. (#852)"""
    try:
        cols = getattr(frame, "column_names", None)
        if cols is None:
            cols = getattr(frame, "columns", None)
        if cols is None:
            return None
        names = list(cols)
    except Exception:
        return None
    return names if all(isinstance(n, str) for n in names) else None


def _drop_synth_keys(frame: Any) -> Any:
    """Drop the synthetic ``_``-prefixed key columns (``_id`` / ``_parent_id``) a
    user frame may carry from ``read(keys=True)[code]`` — AGS4 emit is byte-faithful
    to the DATA and must never write a synthetic column out. AGS headings never
    start with ``_``, so this is safe; a frame with none is returned unchanged.
    Handles polars and pandas (the two frame types ``read`` ever hands back). (#303)"""
    cols = _columns_of(frame)
    if cols is None:
        return frame  # not a columnar frame (e.g. an Arrow capsule) — nothing to strip
    synth = [c for c in cols if c.startswith("_")]
    if not synth:
        return frame
    if isinstance(frame, pl.DataFrame):
        return frame.drop(synth)
    return frame.drop(columns=synth)  # pandas, and pyarrow.Table (#1000)


@overload
def build_ags4(
    groups: Mapping[str, Any] | list[tuple[str, Any]] | Any,
    *,
    dict_version: Edition | None = None,
    mode: BuildMode = "autofix",
    units: Mapping[str, Mapping[str, str]] | None = None,
    types: Mapping[str, Mapping[str, str]] | None = None,
    synthesise_metadata: bool = False,
    tran: TranStamp | None = None,
    dict_rows: DictRowsMode = "keep",
    row_order: RowOrderMode = "input",
    out: None = None,
) -> BuildResult: ...
@overload
def build_ags4(
    groups: Mapping[str, Any] | list[tuple[str, Any]] | Any,
    *,
    dict_version: Edition | None = None,
    mode: BuildMode = "autofix",
    units: Mapping[str, Mapping[str, str]] | None = None,
    types: Mapping[str, Mapping[str, str]] | None = None,
    synthesise_metadata: bool = False,
    tran: TranStamp | None = None,
    dict_rows: DictRowsMode = "keep",
    row_order: RowOrderMode = "input",
    out: str | os.PathLike[str],
) -> BuildSaved: ...
def build_ags4(
    groups: Mapping[str, Any] | list[tuple[str, Any]] | Any,
    *,
    dict_version: Edition | None = None,
    mode: BuildMode = "autofix",
    units: Mapping[str, Mapping[str, str]] | None = None,
    types: Mapping[str, Mapping[str, str]] | None = None,
    synthesise_metadata: bool = False,
    tran: TranStamp | None = None,
    dict_rows: DictRowsMode = "keep",
    row_order: RowOrderMode = "input",
    out: str | os.PathLike[str] | None = None,
) -> BuildResult | BuildSaved:
    """Build AGS4 from your own per-group data — the data→AGS4 door.

    Where [`read`][laterite.read] loads an *existing* file, ``build_ags4`` *constructs* a new
    one (and autofixes + validates it); persist the result with
    [`BuildResult.save`][laterite.BuildResult.save]. The verdict is the point
    of this door; if you have weighed its cost and declined it,
    [`build_ags4_unchecked`][laterite.build_ags4_unchecked] is the same
    construction with no judgement at all.

    ``groups`` arrives in one of two shapes — the same two laterite-node's
    ``buildAgs4`` accepts:

    * a **typed-graph root** — a ``PROJ`` instance with its children attached
      (``PROJ(...)``; ``proj.locas.append(LOCA(...))``), walked depth-first via the
      registry's parent→child links. A typed graph emits only its PROJ-rooted
      subtree: the root-metadata groups (TRAN/UNIT/TYPE/ABBR/DICT) aren't children
      of ``PROJ``, so reach for the ``(code, frame)`` form if you need to carry
      those — or pass ``synthesise_metadata=True`` to have the derivable ones
      (UNIT/TYPE from your data, and ABBR when PA picklist codes are used) minted
      for you; pass ``tran=TranStamp(...)`` to stamp a TRAN as well. That is **opt-in**: by default a typed-graph
      build reports Rule 14/15/16/17 rather than quietly filling the gaps, so you
      can see what is missing. PROJ (real project identity) and DICT (your schema
      extension) are never synthesised at all.
    * a **mapping or list of ``(code, frame)`` pairs**, where each frame (pandas
      **or** polars) has **column names that are the AGS headings** (e.g.
      ``LOCA_ID``, ``LOCA_GL``).

    UNIT/TYPE are filled from the chosen dictionary edition and each cell is
    formatted to its canonical AGS4 string. A heading the edition does not
    define takes its UNIT/TYPE from your ``DICT`` group's row for it
    (``DICT_UNIT`` / ``DICT_DTYP``) when you pass one, and a KEY heading
    inherited from the parent group takes the parent's; ``units=``/``types=``
    still win over both. Order is preserved — pass an ordered
    mapping or a list of ``(code, frame)`` pairs, and put ``PROJ`` first.

    Each frame crosses into Rust zero-copy via the Arrow C-stream — **pyarrow-free
    for polars** (so this stays a base feature, no ``[compat]`` needed) and for
    pandas ≥ 2.2; an older pandas with no capsule routes through DuckDB instead, but
    pandas only ships via the ``[compat]`` extra, which carries those deps, so that
    fallback never burdens a base polars user.

    Args:
        groups: The source data. Either a typed-graph ``PROJ`` root (any compiled
            ``#[pyclass]`` group or a `laterite.dynamic` passthrough node with
            its children attached), a mapping of ``{code: frame}``, or a list of
            ``(code, frame)`` pairs. Each ``frame`` is a polars or pandas
            ``DataFrame`` whose column names are the AGS headings — or any
            object exposing an Arrow C-stream capsule (``__arrow_c_stream__``),
            e.g. an Arrow table, which is handed to the emitter zero-copy. The
            ``units=``/``types=`` heading check only vouches for frames whose
            column names it can read (``column_names``, else ``.columns``);
            capsule-only inputs skip it.
        dict_version: The dictionary edition to fill UNIT/TYPE and validate against —
            one of ``"4.0.3"`` | ``"4.0.4"`` | ``"4.1"`` | ``"4.1.1"`` | ``"4.2"``.
            ``None`` (default) uses the engine's bundled fallback edition —
            the same one every surface's build door falls back to.
        mode: How findings are handled. ``"autofix"`` (default) builds, then applies
            the *safe* mechanical fixes to what you wrote (pad decimals, normalise,
            …); anything left unfixable stays in ``BuildResult.findings``.
            ``"report"`` builds unchanged and returns the findings for you to act
            on. ``"strict"`` raises if the output violates any error-severity rule.
        units: Per-heading UNIT overrides, keyed ``{code: {heading: unit}}`` — e.g.
            ``{"LOCA": {"LOCA_XTRA": "kPa"}}``. Name only the headings you want to set;
            every other heading fills from the dictionary as usual. Handy for giving a
            *custom* heading (one the standard dictionary doesn't know) a real unit.
            Raises ``ValueError`` if a code or heading isn't in the data.
        types: Per-heading AGS data-TYPE overrides, same ``{code: {heading: type}}``
            shape (e.g. ``{"LOCA": {"LOCA_XTRA": "3DP"}}``).
        synthesise_metadata: Mint the mandatory metadata catalogs your data doesn't
            carry — UNIT and TYPE (derived from the data), and ABBR when PA picklist
            codes are used. Honoured in every ``mode``: ``"report"`` writes your
            groups unchanged and the minted ones after them, ``"strict"`` judges the
            completed file. A TRAN is minted only if you
            also supply ``tran=TranStamp(...)`` (see below).

            **Off by default, deliberately.** Synthesis adds whole *groups* you
            never wrote, and that should be something you ask for rather than
            discover. Left off, a data-only build reports Rule 14/15/17 instead —
            which tells you exactly what is missing. Turn it on when you want the
            derived catalogs filled in for you::

                res = build_ags4(frames, synthesise_metadata=True)

            Only *derivable* metadata is ever minted. ``PROJ`` (your project
            identity), ``DICT`` (your schema extension) and ``TRAN`` (the
            transmission — see below) are never synthesised from nothing: those
            are facts only you know, and a guessed ``DICT`` parent would turn a
            visible Rule 18 error into a silent false statement about your data
            model that the relational checks then trust.
        tran: The transmission this file represents, as a
            [`TranStamp`][laterite.TranStamp]. All five of its required fields
            are REQUIRED headings, so the dataclass demands them together — a
            half-stamp is a ``TypeError`` at your call site rather than a Rule
            10b finding in the output.

            Pass one (with ``synthesise_metadata=True``) and the build stamps a
            TRAN describing *your* transmission::

                res = build_ags4(
                    frames,
                    synthesise_metadata=True,
                    tran=TranStamp(
                        issue="1",
                        date="2026-07-30",
                        producer="Acme Ground Engineering",
                        recipient="Client Ltd",
                        status="FINAL",
                    ),
                )

            **Leave it out and no TRAN is written at all** — Rule 14 then reports
            the gap. That is deliberate. Until 0.8.2 this minted a stub reading
            ``TRAN_DATE="1900-01-01"`` with ``"TBC"`` for producer/recipient/status,
            and that combination *satisfies* Rule 14: the file asserted a
            transmission that never happened, passed validation, and gave a
            recipient no way to tell it from a real transmission record. A missing
            TRAN that reports honestly is strictly better than a present one that
            lies. Same five arguments [`merge`][laterite.merge] takes.
        dict_rows: What to do with the ``DICT`` rows you pass. ``"keep"``
            (default) writes them exactly as given. ``"prune"`` drops each row
            that restates a group or heading in the edition's standard
            dictionary (validation already ignores those: the standard
            definition applies), and each row defining a group or heading your
            data does not contain. The rows left keep their order, and ``DICT``
            is written after your last group; with no row left it is omitted,
            unless a non-standard heading still needs one (Rule 18), when it is
            written as given. Pruning never adds a finding. Raises
            ``ValueError`` for any other value.
        row_order: The order each group's rows are written in. ``"input"``
            (default) keeps the order of your frames. ``"key"`` sorts them by
            the group's KEY headings, inherited parent keys first (``SAMP``:
            ``LOCA_ID``, ``SAMP_TOP``, ``SAMP_REF``, ``SAMP_TYPE``,
            ``SAMP_ID``). A key whose TYPE in the output is ``nDP``, ``nSF``,
            ``nSCI`` or ``U`` compares by exact value (``1.0`` equals ``1.00``,
            and an unparsable value follows every number); any other compares
            in natural order — digit runs as numbers, so ``BH2`` precedes
            ``BH10``, and letters ignoring case. Blank keys sort last, and rows
            that tie on every key keep their order. ``TRAN``, ``TYPE``,
            ``UNIT``, ``ABBR``, ``DICT`` and groups without KEY headings are
            left as given; a group your ``DICT`` defines sorts by the KEYs it
            declares. Raises ``ValueError`` for any other value.
        out: Destination path — the ``fix(out=)`` idiom for the build door.
            Given, the judged document is written there and the result is a
            [`BuildSaved`][laterite.BuildSaved] carrying ``path`` and the
            verdict but **no** ``bytes`` — for a long-lived caller that wants
            the file on disk, not a whole-file ``bytes`` held on the result.
            The write stages to a temporary file in the destination's
            directory and ``os.replace``s it into place only after the
            verdict allows, so ``out`` never holds unjudged output: a
            ``mode="strict"`` failure raises with nothing written, and any
            autofix rewrite happens before the path exists. ``None``
            (default) returns the bytes-carrying ``BuildResult`` as always.

    Returns:
        A [`BuildResult`][laterite.BuildResult] carrying the AGS4 ``bytes``, the validator
        ``findings`` on those bytes (post-fix in ``"autofix"`` mode), and
        ``fixes_applied`` — the count of safe fixes made. ``.text`` decodes the
        bytes; ``.save(path)`` writes them. With ``out=`` given, a
        [`BuildSaved`][laterite.BuildSaved] instead — the same verdict fields
        plus the ``path`` written, and no ``bytes``.

    Raises:
        TypeError: If a typed-graph node isn't a known AGS group instance, or its
            headings can't be determined.
        RuntimeError: In ``mode="strict"``, if the emitted output violates an
            error-severity rule ("strict mode rejected …"); also for an unknown
            ``dict_version`` or ``mode``.
        ValueError: If ``dict_rows`` is not ``"keep"`` or ``"prune"``, or
            ``row_order`` is not ``"input"`` or ``"key"``.
    """
    # `dict_version=None` passes through: the native side resolves it to the
    # dictionary's own generated fallback (`hostopts`, #923). A literal here
    # would pin this surface to an edition the engine has moved past.
    import json

    _dict_rows_arg(dict_rows)
    _row_order_arg(row_order)
    # `_bridge` (the DuckDB fallback connection, usually None) must outlive
    # the native call — its registered relations stream lazily.
    tables, _bridge = _frames_to_tables(groups, units, types, caller="build_ags4")
    data, findings_json, applied, _fixes = _native.emit_ags4_from_arrow(
        tables,
        dict_version,
        mode,
        {k: dict(v) for k, v in units.items()} if units else None,
        {k: dict(v) for k, v in types.items()} if types else None,
        synthesise_metadata,
        tran.issue if tran else None,
        tran.date if tran else None,
        tran.producer if tran else None,
        tran.recipient if tran else None,
        tran.status if tran else None,
        tran.description if tran else None,
        tran.remarks if tran else None,
        dict_rows=dict_rows,
        row_order=row_order,
    )
    by_rule: dict[str, list[dict]] = json.loads(findings_json)
    findings = [{"rule": rule, **f} for rule, items_ in by_rule.items() for f in items_]
    if out is None:
        return BuildResult(data, findings, list(applied))
    # The to-disk rider (dec-emit-streamed-verdict): the engine has already
    # judged `data` (a strict failure raised above, autofix rewrote in
    # memory), so the destination path never holds unjudged bytes.
    return BuildSaved(_staged_write(data, out), findings, list(applied))


def _frames_to_tables(
    groups: Mapping[str, Any] | list[tuple[str, Any]] | Any,
    units: Mapping[str, Mapping[str, str]] | None,
    types: Mapping[str, Mapping[str, str]] | None,
    *,
    caller: str,
) -> tuple[list[tuple[str, Any]], Any]:
    """The build doors' shared marshalling (#858): a typed graph, mapping or
    ``(code, frame)`` list → ordered Arrow-capsule tables, with the
    ``units=``/``types=`` typo check spoken in the caller's name. Returns
    ``(tables, bridge)`` — ``bridge`` is the DuckDB fallback connection
    (usually ``None``) and must outlive the native call consuming the
    tables, because its registered relations stream lazily."""
    if _typed_group_code(groups) is not None:
        items = _typed_graph_to_items(groups)
    elif isinstance(groups, Mapping):
        items = list(groups.items())
    else:
        items = list(groups)

    # Per-heading UNIT/TYPE overrides (#294 F#9): a `{code: {heading: value}}`
    # map. Validate up front — an unknown group code or a heading not in that
    # group is a typo the caller wants to hear about, not a silent no-op.
    _codes = {code for code, _ in items}
    _cols = {
        code: set(cols)
        for code, frame in items
        if (cols := _columns_of(frame)) is not None
    }

    def _check_meta(meta: Mapping[str, Mapping[str, str]] | None, name: str) -> None:
        if meta is None:
            return
        for code, hmap in meta.items():
            if code not in _codes:
                raise ValueError(f"{caller} {name}=: unknown group {code!r}")
            known = _cols.get(code)
            if known is not None:
                for heading in hmap:
                    if heading not in known:
                        raise ValueError(
                            f"{caller} {name}=: group {code!r} has no heading {heading!r}"
                        )

    _check_meta(units, "units")
    _check_meta(types, "types")
    # Hand each frame straight to Rust via its Arrow C-stream PyCapsule
    # (`__arrow_c_stream__`) — pyo3-arrow reads it with NO pyarrow, so the polars
    # path stays a base feature. polars always exposes the capsule; pandas does
    # from 2.2. Only an older pandas (no capsule) falls back through DuckDB — and
    # pandas ships solely via [compat], which carries pyarrow + duckdb, so that
    # branch never burdens a base polars user. (#111 base-surface audit: the old
    # code registered EVERY frame into DuckDB, whose polars ingest goes via
    # polars `.to_arrow()` → pyarrow, leaking [compat] into a base call.)
    tables: list[tuple[str, Any]] = []
    con = None
    for i, (code, frame) in enumerate(items):
        frame = _drop_synth_keys(frame)  # never emit a read(keys=True) _id/_parent_id
        # A pandas >=2.2 frame exposes a *pyarrow-backed* Arrow C-stream capsule.
        # Normalise those to a native polars capsule first — the guard compat's
        # writer (`_to_polars`) also applies. A pandas <2.2 frame has no capsule and
        # falls through to the DuckDB bridge below (its existing pyarrow-free path),
        # so that branch stays reachable.
        #
        # This was added for what was diagnosed as an arrow-rs use-after-free
        # consuming a pyarrow-produced stream (#122, apache/arrow-rs#10439). #294
        # established that diagnosis was wrong: the Arrow FFI is not involved, and
        # the crash needed no laterite call at all — it was mimalloc v3 in our
        # cdylib colliding with the mimalloc pyarrow bundles, now pinned to v2 in
        # rust-packages/laterite-py/Cargo.toml. So this guard is NOT what makes the
        # pandas path safe, and removing it would not reintroduce that crash. It is
        # kept because it is also what keeps the pandas branch pyarrow-free; retire
        # it deliberately, with measurements, not as a side effect of #294.
        if type(frame).__module__.partition(".")[0] == "pandas" and hasattr(
            frame, "__arrow_c_stream__"
        ):
            frame = pl.from_pandas(frame)
        # polars infers dtype `Null` for a column that is all `None` — an optional
        # heading nobody filled — and exports it with a buffer the Rust Arrow FFI
        # import rejects, so the build died in the C Data layer naming neither the
        # group nor the heading (#996). An all-null column means empty cells, which
        # is exactly what an all-null String column already emits; cast to that.
        if isinstance(frame, pl.DataFrame) and pl.Null in frame.dtypes:
            frame = frame.with_columns(pl.col(pl.Null).cast(pl.String))
        if hasattr(frame, "__arrow_c_stream__"):
            tables.append((code, frame))
            continue
        # DuckDB bridge for a frame with no Arrow C-stream capsule: only pandas
        # <2.2 reaches here (>=2.2 has the capsule and was normalised above), so
        # it is unreachable on the dev/CI pandas — kept live for the old floor.
        if con is None:  # pragma: no cover
            import duckdb

            con = duckdb.connect()
        name = f"_emit_{i}"  # pragma: no cover
        con.register(name, frame)  # pragma: no cover
        tables.append((code, con.sql(f'SELECT * FROM "{name}"')))  # pragma: no cover
    return tables, con


def _staged_write(data: bytes, out: str | os.PathLike[str]) -> Path:
    """Write ``data`` to ``out`` via the engine's shared staged write
    (``hostopts::staged_write``, #938) — a temp file in the destination's own
    directory + rename, atomic on one filesystem, so ``out`` never holds a
    partial write. The dance itself has one implementation for every surface;
    a failed write raises ``OSError``, as this door always has. Shared by the
    two build doors' ``out=`` riders; what each door lets REACH this write is
    the doors' difference, not the write's."""
    out_path = Path(out)
    _native.staged_write(os.fspath(out_path), data)
    return out_path


@overload
def build_ags4_unchecked(
    groups: Mapping[str, Any] | list[tuple[str, Any]] | Any,
    *,
    dict_version: Edition | None = None,
    units: Mapping[str, Mapping[str, str]] | None = None,
    types: Mapping[str, Mapping[str, str]] | None = None,
    out: None = None,
) -> bytes: ...
@overload
def build_ags4_unchecked(
    groups: Mapping[str, Any] | list[tuple[str, Any]] | Any,
    *,
    dict_version: Edition | None = None,
    units: Mapping[str, Mapping[str, str]] | None = None,
    types: Mapping[str, Mapping[str, str]] | None = None,
    out: str | os.PathLike[str],
) -> Path: ...
def build_ags4_unchecked(
    groups: Mapping[str, Any] | list[tuple[str, Any]] | Any,
    *,
    dict_version: Edition | None = None,
    units: Mapping[str, Mapping[str, str]] | None = None,
    types: Mapping[str, Mapping[str, str]] | None = None,
    out: str | os.PathLike[str] | None = None,
) -> bytes | Path:
    """[`build_ags4`][laterite.build_ags4] without the verdict — you are choosing to ship
    unchecked bytes.

    Builds exactly what ``build_ags4(mode="report")`` builds — the same
    dictionary UNIT/TYPE fills, the same canonical cell formatting, the same
    section order, byte for byte (a test pins the identity) — and skips the
    validation that follows. **Nothing here confirms the output satisfies any
    AGS4 rule, and nothing downstream will**: no findings, no fixes, no
    strict gate. The rule engine is most of what ``build_ags4`` spends its
    time on (the decomposition is recorded on issue #858), so this door
    exists for the caller who validates elsewhere or has decided not to — a
    pipeline's inner loop whose output the pipeline's end validates once, a
    file bound for an external checker.

    The judge-coupled knobs are gone, not defaulted: no ``mode=`` (there is
    no verdict for a mode to act on), no ``synthesise_metadata=`` / ``tran=``
    (synthesis fills gaps a report would have told you about; with no report,
    a silently minted catalog is a statement nobody checked). ``groups``,
    ``dict_version``, ``units=`` and ``types=`` behave exactly as on
    ``build_ags4`` — they shape the data, not the verdict.

    Returns the AGS4 ``bytes``. With ``out=`` given, writes them to that path
    instead — the same staged temp-file + ``os.replace`` as
    ``build_ags4(out=)``, minus the verdict gate in front of it — and returns
    the ``Path`` written. Deliberately **not** a
    [`BuildResult`][laterite.BuildResult]: its empty ``findings`` would read
    as "judged clean", and nothing here judged anything.

    If you want the fastest *checked* build, ``build_ags4(mode="report")`` is
    the same construction with the verdict attached; ``compat``'s writer is
    the byte-faithful door for data you hold as strings. This one is for when
    you have weighed the verdict's cost and declined it.
    """
    # `_bridge` (the DuckDB fallback connection, usually None) must outlive
    # the native call — its registered relations stream lazily.
    tables, _bridge = _frames_to_tables(
        groups, units, types, caller="build_ags4_unchecked"
    )
    # `dict_version=None` passes straight through: the binding's own fallback
    # (generated from the dictionary) is the single source of the default.
    data = _native.emit_ags4_from_arrow_unchecked(
        tables,
        dict_version,
        {k: dict(v) for k, v in units.items()} if units else None,
        {k: dict(v) for k, v in types.items()} if types else None,
    )
    if out is None:
        return data
    return _staged_write(data, out)


class FixResult:
    """The product of [`fix`][laterite.fix] — and the same object carried on
    [`Ags4File.fix_report`][laterite.Ags4File.fix_report] after a handle is repaired.

    Where [`Report`][laterite.Report] tells you what is *wrong* with a file, ``FixResult`` is
    the answer after the fixer has had its turn: the mechanically repaired AGS4
    document plus an honest account of what it could and could not put right. The
    headline payload is `bytes` — the rewritten file, always UTF-8 with no
    BOM, so a single fix run that targets a CRLF or encoding fault also normalises
    the file's line endings and encoding as a side effect. `text` decodes
    those bytes for you, and `save` writes them to a path (returning the
    `~pathlib.Path` it wrote), for the common case where [`fix`][laterite.fix] was
    called without ``in_place`` / ``out`` and you decide where the output lands.

    The result is deliberately two-sided about success. `applied` is the
    ledger of every repair that was made — each a ``{kind, label, rule, line,
    risk}`` record, and [`fixes_applied`][laterite.BuildResult.fixes_applied] is just its length — so you can show
    or audit exactly what changed. `findings` is the complement: the
    fixer re-validates its own output, so these are the issues that **survived**
    the repair and still need a human (each finding carries its ``rule`` alongside
    the usual per-rule fields). A run that leaves ``findings`` empty fixed
    everything; a run with entries did what it mechanically could and is telling
    you what it couldn't guess. [`dict_version`][laterite.Report.dict_version] records the AGS dictionary
    edition the repaired bytes were validated against, whether you pinned it or it
    was derived from the file's ``TRAN_AGS``.

    Attributes:
        bytes (bytes): The repaired AGS4 document, always UTF-8 with no BOM.
        findings (list[dict]): The issues that remain after fixing — what could
            not be mechanically resolved; each carries its ``rule`` plus the
            per-rule fields.
        applied (list[dict]): The fixes that were made, each a ``{kind, label,
            rule, line, risk}`` record.
        dict_version (str): The AGS dictionary edition the repaired bytes were
            validated against.
        fixes_applied (int): Count of applied fixes — ``len(applied)``.
        risky_available (int): How many further fixes ``risky=True`` would apply
            (intent-guessing fixes withheld from the safe set); ``0`` when ``risky``
            was passed. A discoverability signal — non-zero means more is repairable
            without your having to guess that an opt-in tier exists.
        skipped (list[dict]): The ABBR code rewrites you asked for (``recode`` /
            ``on_code_case="standard"``) that were left undone because they would
            have given two rows of one group the same KEY — each a ``{heading,
            codes, target, group, key}`` record: the spellings left as written,
            the code they would have become, and the group and KEY they would
            have collided on. Empty when nothing was skipped. A skip is not a
            finding, so ``findings`` stays errors and warnings only.
        text (str): The repaired bytes decoded as UTF-8.
    """

    __slots__ = (
        "applied",
        "bytes",
        "dict_version",
        "findings",
        "risky_available",
        "skipped",
    )

    def __init__(
        self,
        data: bytes,
        findings: list[dict],
        applied: list[dict],
        dict_version: str,
        risky_available: int = 0,
        skipped: list[dict] | None = None,
    ) -> None:
        self.bytes = data
        self.findings = findings
        self.applied = applied
        self.dict_version = dict_version
        self.risky_available = risky_available
        self.skipped = [] if skipped is None else skipped

    @property
    def fixes_applied(self) -> int:
        return len(self.applied)

    @property
    def text(self) -> str:
        return self.bytes.decode("utf-8")

    def save(self, path: str | os.PathLike[str]) -> Path:
        path = Path(path)
        path.write_bytes(self.bytes)
        return path

    def __repr__(self) -> str:
        risky = (
            f", {self.risky_available} more with risky=True"
            if self.risky_available
            else ""
        )
        skipped = f", {len(self.skipped)} rewrite(s) skipped" if self.skipped else ""
        return (
            f"<FixResult {len(self.bytes)} bytes, applied={self.fixes_applied}, "
            f"{len(self.findings)} residual finding(s){risky}{skipped}>"
        )


def fix(
    source: Any = None,
    *,
    path: str | os.PathLike[str] | None = None,
    text: str | None = None,
    data: bytes | bytearray | memoryview | None = None,
    dict_version: Edition | None = None,
    encoding: str | None = None,
    risky: bool = False,
    only: list[FixableRule] | None = None,
    exclude: list[FixableRule] | None = None,
    in_place: bool = False,
    out: str | os.PathLike[str] | None = None,
    recode: Mapping[str, Mapping[str, str]] | None = None,
    on_code_case: CodeCaseMode = "keep",
    on_date_mismatch: DateMismatchMode = "values",
    dictionary: str | Path | builtins.bytes | None = None,
    dict_replace: bool = False,
) -> FixResult:
    """Mechanically repair an existing AGS4 file and return a [`FixResult`][laterite.FixResult].

    The same fix engine the browser uses, run headless: ``source`` is anything
    [`read`][laterite.read] accepts (path / file-like / bytes / AGS4 text), or name the input
    explicitly with one of the ``path`` / ``text`` / ``data`` doors. The **safe**
    fixes (CRLF / BOM / embedded-CR / short-row pad / numeric reformat / a date
    column rewritten into its declared format when every value reads with
    certainty / the TRAN delimiter+concatenator rows / whitespace trimmed off an
    otherwise-defined abbreviation) are always applied; ``risky=True`` also
    applies the intent-guessing ones (duplicate-heading rename, date rewrites
    that need a guess, smart-quote→ASCII typography). The repaired bytes are
    re-validated, so [`FixResult.findings`][laterite.FixResult.findings] is what could **not** be
    mechanically fixed.

    Non-destructive by default — the fixed bytes come back on the result and are
    written only if you ask: ``in_place=True`` overwrites the source file (which
    requires a path source), or ``out=<path>`` writes there; the two are mutually
    exclusive. Otherwise call [`FixResult.save`][laterite.FixResult.save]. The output is always UTF-8
    with no BOM, so fixing a non-UTF-8 file also normalises its encoding.

    Args:
        source: The AGS4 input, given positionally — a path, file-like, raw bytes,
            or AGS4 text (anything [`read`][laterite.read] accepts). Leave unset to name the
            input via the ``path`` / ``text`` / ``data`` keywords instead.
        path: Explicit filesystem path to the source file, as an alternative to
            passing it positionally.
        text: Explicit AGS4 source text, as an alternative to passing it
            positionally.
        data: Explicit raw source bytes, as an alternative to passing them
            positionally.
        dict_version: AGS dictionary version (edition) to validate the repaired
            file against. ``None`` derives it from the file's ``TRAN_AGS``.
        encoding: WHATWG encoding label for the source; defaults to UTF-8. A
            byte it does not decode raises [`NotAgs4Error`][laterite.NotAgs4Error]
            rather than being written out as a replacement character, so name
            the legacy encoding (``cp1252``, which decodes every byte) for a
            file that is not UTF-8.
        risky: When ``True``, also apply the intent-guessing fixes (duplicate-heading
            rename, date rewrites that need a guess, typography) on top of the
            always-on safe set. Defaults to ``False``.
        only: If given, apply *only* the fixes for these AGS Format Rule labels
            (the labels from [`fixable_rules`][laterite.fixable_rules]); fixes for
            other rules are left for you to handle.
        exclude: AGS Format Rule labels whose fixes to skip. Combines with ``only``
            (``only`` narrows the set, then ``exclude`` removes from it). The risk
            gate still applies, so a rule whose only fix is risky needs ``risky=True``.
        in_place: When ``True``, write the repaired bytes back over the source file.
            Requires a path source and is mutually exclusive with ``out``. Defaults
            to ``False``.
        out: Destination path to write the repaired bytes to. Mutually exclusive
            with ``in_place``. ``None`` leaves the result unwritten.
        recode: ABBR code rewrites you name, ``{heading: {from_code: to_code}}`` —
            for example ``{"TRIG_COND": {"Undisturbed": "UNDISTURBED"}}`` — with
            [`merge`][laterite.merge]'s meaning: the ABBR rows and every ``PA`` cell
            under the heading are rewritten, part by part for values joined with
            ``TRAN_RCON``, and an ABBR row whose code collapses into one the file
            already declares is removed. A heading the file does not type ``PA``,
            or a code it does not use there, is refused.
        on_code_case: ``"keep"`` (default) leaves ABBR codes that differ only by
            letter case as written; ``"standard"`` rewrites such a set to the
            edition's standard code when exactly one matches it ignoring case, and
            leaves it when none or several do. Applied after ``recode``, never to
            a set ``recode`` names. ``recode`` and ``"standard"`` are your explicit
            instructions, so they apply without ``risky=True``; they are rule
            ``"16"`` repairs, so ``only`` / ``exclude`` select them like any other.
            A rewrite that would give two rows of one group the same KEY is not
            made: that whole set is left as written and listed in
            [`FixResult.skipped`][laterite.FixResult.skipped], and the rest of the
            file is still fixed. ``fix`` never chooses a spelling itself — the
            "did you mean" codes in the Rule 16 FYIs are suggestions only.
        on_date_mismatch: Which side moves when a ``DT`` column's values do not
            follow the UNIT it declares. ``"values"`` (default) rewrites the
            values into the declared format, whatever format that is, judging
            the column as a whole. When every non-blank value shares one other
            form and each reads with certainty, one safe fix rewrites them all.
            When they share one form but day and month cannot be told apart,
            nothing is rewritten without ``risky=True``, which reads each
            day-first. When only some values are off, nothing is rewritten
            without ``risky=True``, which converts each readable odd value on
            its own. A value that is no real date is never changed. ``"unit"``
            rewrites the UNIT cell to declare the values as they stand instead,
            and lists the new unit in the ``UNIT`` group when it is missing. It
            needs ``risky=True``, applies only to a column whose every value
            shares one form, and offers nothing on any other column. These are
            rule ``"8"`` repairs for ``only`` / ``exclude``.
        dictionary: A custom AGS4 dictionary to judge the file against, a path or
            the raw ``.ags``/JSON bytes of one, with [`validate`][laterite.validate]'s
            meaning. The fixes offered and the residual ``findings`` both answer to
            it: a bespoke group's KEY, for one, decides which of its rows are
            duplicates.
        dict_replace: Treat ``dictionary`` as a full replacement, as on
            [`validate`][laterite.validate] (default ``False``). Cannot be combined
            with ``dict_version``.

    Returns:
        FixResult: The repaired UTF-8 ``bytes``, the residual ``findings`` that the
        fixer could not mechanically resolve, the ``applied`` list of fixes made,
        the resolved ``dict_version``, and any requested code rewrites it
        ``skipped``.

    Raises:
        TypeError: If both ``in_place=True`` and ``out`` are given.
        ValueError: If ``only`` / ``exclude`` name a rule that is not fixable, or
            if ``recode`` / ``on_code_case="standard"`` is asked for while ``only``
            leaves out rule ``"16"`` or ``exclude`` names it, or if
            ``on_date_mismatch="unit"`` is asked for without ``risky=True`` or
            while ``only`` leaves out rule ``"8"`` or ``exclude`` names it.
        BadDictError: ``on_code_case`` is not ``"keep"`` or ``"standard"``,
            ``on_date_mismatch`` is not ``"values"`` or ``"unit"``, a
            ``recode`` entry names a heading the file does not type ``PA`` or a
            code it does not use there, or ``dictionary`` is malformed /
            contradicts ``dict_replace``.
        Ags4Error: If ``in_place=True`` but the source is not a path (so there is
            nothing to overwrite) — use ``out=<path>`` or [`FixResult.save`][laterite.FixResult.save]
            instead.
        NotAgs4Error: The source has no GROUP row, or holds a byte ``encoding``
            does not decode (exit code 4).
        UnsupportedEditionError: The source is in AGS3's syntax (exit code 4).
    """
    import json

    if in_place and out is not None:
        raise TypeError("pass only one of in_place=True / out=<path>")
    only = _validate_fixable(only, "only")
    exclude = _validate_fixable(exclude, "exclude")
    if (recode or on_code_case == "standard") and (
        (only is not None and "16" not in only)
        or (exclude is not None and "16" in exclude)
    ):
        raise ValueError(
            "fix(): recode= / on_code_case='standard' ask for an ABBR code rewrite, "
            'which is a rule "16" repair, but only= / exclude= leave rule "16" out'
        )
    if on_date_mismatch == "unit":
        # Both would otherwise return the file untouched with no word why.
        if not risky:
            raise ValueError(
                "fix(): on_date_mismatch='unit' changes a UNIT to match its values, "
                "which is a risky fix: pass risky=True as well"
            )
        if (only is not None and "8" not in only) or (
            exclude is not None and "8" in exclude
        ):
            raise ValueError(
                "fix(): on_date_mismatch='unit' is a rule \"8\" repair, but "
                'only= / exclude= leave rule "8" out'
            )
    p, txt, raw = _resolve_source(source, path=path, text=text, data=data)
    dict_path, dict_bytes = _split_dict(dictionary)
    res = raise_for(
        _native.fix_file(
            path=p,
            text=txt,
            data=raw,
            dict_version=dict_version,
            encoding=encoding,
            include_risky=risky,
            only=only,
            exclude=exclude,
            dict_path=dict_path,
            dict_bytes=dict_bytes,
            dict_replace=dict_replace,
            on_code_case=on_code_case,
            recode=(
                None
                if recode is None
                else {h: dict(codes) for h, codes in recode.items()}
            ),
            on_date_mismatch=on_date_mismatch,
        )
    )
    by_rule: dict[str, list[dict]] = json.loads(res["findings_json"])
    findings = [{"rule": rule, **f} for rule, items_ in by_rule.items() for f in items_]
    result = FixResult(
        res["fixed"],
        findings,
        list(res["applied"]),
        res["dict_version"],
        res.get("risky_available", 0),
        json.loads(res.get("skipped_json", "[]")),
    )

    if in_place:
        if p is None:
            raise Ags4Error(
                "fix(in_place=True) needs a path source to overwrite; pass a file "
                "path, or use out=<path> / FixResult.save(path)"
            )
        result.save(p)
    elif out is not None:
        result.save(out)
    return result


def diff(
    a: Any,
    b: Any,
    *,
    dict_version: Edition | None = None,
    encoding: str | None = None,
    dictionary: str | Path | builtins.bytes | None = None,
    dict_replace: bool = False,
    max_rows_per_group: int | None = None,
) -> dict:
    """Compare two AGS4 documents and return their **revision diff**.

    ``a`` (the baseline) and ``b`` (the revision) are each anything [`read`][laterite.read]
    accepts — a path, AGS4 text, raw bytes, a file-like, or an [`Ags4File`][laterite.Ags4File].
    The door answers the question "what actually changed between this submission and
    the last one" in *AGS terms*, not text terms.

    Two design choices make the diff meaningful rather than noisy. Rows are matched
    by the group's dictionary **KEY** headings, not by line order — so a file whose
    boreholes have been re-sorted still pairs each ``LOCA`` against its prior self,
    and the result reports genuine row churn (``groups_added`` / ``groups_removed``)
    instead of a wholesale rewrite. Cells are compared through the **typed** value, so
    a formatting-only edit (``"1.0"`` → ``"1.00"``, a re-padded coordinate) is *not* a
    diff; only a change in the parsed quantity counts. The dictionary edition used to
    locate the KEY headings is the revision's ``TRAN_AGS`` by default; pass
    ``dict_version`` to pin it when the file's own stamp is wrong or absent.

    Returns a ``RevisionDelta`` dict — ``groups`` (a per-group list of row/heading
    deltas) plus ``groups_added`` / ``groups_removed`` and the
    ``total_added`` / ``total_removed`` / ``total_changed`` counts. This is the same
    engine the browser's revision-diff tool and ``lat diff <a> <b>`` use.

    Args:
        a: The baseline document — a path, AGS4 text, raw bytes, a file-like, or an
            [`Ags4File`][laterite.Ags4File] (anything [`read`][laterite.read] accepts).
        b: The revision document, in any of the same forms as ``a``.
        dict_version: Dictionary edition (e.g. ``"4.1"``) used to resolve each group's
            KEY headings. Defaults to ``None``, which takes the edition from the
            revision's ``TRAN_AGS`` stamp.
        encoding: WHATWG encoding label for both documents; defaults to UTF-8.
            A byte it does not decode raises [`NotAgs4Error`][laterite.NotAgs4Error]
            rather than being compared as a replacement character, so name the
            legacy encoding (``cp1252``, which decodes every byte) for a file
            that is not UTF-8.
        dictionary: A custom AGS4 dictionary — a path or the raw ``.ags``/JSON bytes
            of one — layered over a base edition detected from the dictionary itself
            unless ``dict_version`` forces it or ``dict_replace`` drops it. It
            supplies the KEY headings rows are matched on, so a group only it defines
            pairs a revised row with its prior self instead of reading as a removal
            and an addition. The revision's ``TRAN_AGS`` is then not consulted.
        dict_replace: Treat ``dictionary`` as a full replacement — no bundled edition
            contributes (default ``False``). Cannot be combined with
            ``dict_version``.
        max_rows_per_group: Report at most this many row changes in each group's
            ``rows`` list. The group's ``added`` / ``removed`` / ``changed`` counts
            and the ``total_*`` counts stay the true totals, so a group with tens
            of thousands of changed rows can be summarised without building a
            record for each. Defaults to ``None``, which reports every row.

    Returns:
        A ``RevisionDelta`` dict: ``groups`` (per-group row/heading deltas),
        ``groups_added`` / ``groups_removed``, and the ``total_added`` /
        ``total_removed`` / ``total_changed`` counts.

    Raises:
        ValueError: ``max_rows_per_group`` is negative.
        NotAgs4Error: Either document has no GROUP row, or holds a byte
            ``encoding`` does not decode (exit code 4).
        UnsupportedEditionError: Either document is in AGS3's syntax (exit
            code 4).
    """
    import json

    if max_rows_per_group is not None and max_rows_per_group < 0:
        raise ValueError(
            f"max_rows_per_group must be 0 or more, got {max_rows_per_group}"
        )
    dict_path, dict_bytes = _split_dict(dictionary)
    r = _native.diff_files(
        _source_bytes(a),
        _source_bytes(b),
        dict_version=dict_version,
        encoding=encoding,
        dict_path=dict_path,
        dict_bytes=dict_bytes,
        dict_replace=dict_replace,
        max_rows_per_group=max_rows_per_group,
    )
    return json.loads(raise_for(r)["delta_json"])


class MergeResult:
    """The product of [`merge`][laterite.merge] — the reconciled AGS4 document plus an
    honest audit of what merging had to resolve.

    The headline payload is `bytes` — the single merged file, spec-correct UTF-8
    with no BOM. `text` decodes it and `save` writes it to a path (returning the
    `~pathlib.Path` written), for the common case where you let ``merge`` build the
    document and then decide where it lands.

    The two report sides make the merge auditable rather than a black box.
    `warnings` is the advisory ledger — each a ``{kind, group, heading, message}``
    record for something merge resolved without failing. Its ``kind`` is one of:

    - ``recency_contradiction`` — a file stamped older carried the winning row.
    - ``type_promoted``, ``type_coerced``, ``type_widened_to_u``,
      ``type_widened``, ``type_absorbed_by_x``, ``type_rounded`` — a column
      whose TYPE two files disagreed on, named for what became of it (the
      last two ``X`` kinds: two typed files, or one typed column meeting ``X``).
    - ``promote_value_kept_verbatim``, ``coerce_value_kept_verbatim``,
      ``round_value_kept_verbatim`` — a column settled by rewriting holds
      values that could not be rewritten and were kept as written, as every
      value outside a clash is.
    - ``duplicate_key_in_file`` — one input has two rows with the same KEY.
    - ``parent_revised_check_children`` — a parent group's row was revised and
      its child groups are present; merge does not check they still agree.
    - ``tran_not_stamped`` — no merge-TRAN stamp was supplied.
    - ``abbr_code_case`` — ABBR codes differing only by letter case. This one
      also carries a ``case`` field — see [`merge`][laterite.merge]'s
      ``on_code_case``.

    `revisions` is the per-row change log — each a
    ``{group, key, changed, winner_file}`` record naming a KEY-matched row whose
    values a later file changed (compared through the typed value, so a
    formatting-only edit is not reported) and which input (`winner_file`, an
    argument index) supplied the winning content. An empty `revisions` means every
    shared row agreed; entries are exactly the rows a human should eyeball.

    Attributes:
        bytes (bytes): The merged AGS4 document, spec-correct UTF-8 with no BOM.
        warnings (list[dict]): Advisory notes, each ``{kind, group, heading,
            message}``; the kinds are listed above.
        revisions (list[dict]): Per-row content revisions, each ``{group, key,
            changed, winner_file}`` — a later file changed a KEY-matched row.
        text (str): The merged bytes decoded as UTF-8.
    """

    __slots__ = ("bytes", "revisions", "warnings")

    def __init__(
        self,
        data: builtins.bytes,
        warnings: list[dict],
        revisions: list[dict],
    ) -> None:
        self.bytes = data
        self.warnings = warnings
        self.revisions = revisions

    @property
    def text(self) -> str:
        """The merged bytes decoded as UTF-8."""
        return self.bytes.decode("utf-8")

    def save(self, path: Any) -> Any:
        """Write the merged bytes to ``path``; return the `~pathlib.Path` written."""
        from pathlib import Path

        p = Path(path)
        p.write_bytes(self.bytes)
        return p

    def __repr__(self) -> str:
        return (
            f"MergeResult({len(self.bytes)} bytes, "
            f"{len(self.warnings)} warning(s), {len(self.revisions)} revision(s))"
        )


def merge(
    *sources: Any,
    on_type_clash: TypeClashMode = "error",
    on_missing_tran: MissingTranMode = "reconcile",
    dict_version: Edition | None = None,
    encoding: str | None = None,
    tran: TranStamp | None = None,
    dict_rows: DictRowsMode = "keep",
    row_order: RowOrderMode = "input",
    on_code_case: CodeCaseMode = "keep",
    recode: Mapping[str, Mapping[str, str]] | None = None,
    dictionary: str | Path | builtins.bytes | None = None,
    dict_replace: bool = False,
    mode: BuildMode = "report",
) -> MergeResult:
    """Reconcile two or more AGS4 deliveries of one project into a single file.

    Each of ``sources`` is anything [`read`][laterite.read] accepts — a path, AGS4
    text, raw bytes, a file-like, or an [`Ags4File`][laterite.Ags4File]. They are
    merged **in argument order**, and that order *is* the authority: when two files
    carry the same row, the later argument wins. Rows are identified by their
    dictionary **KEY** headings, not line order, so a re-sorted borehole list still
    merges each ``LOCA`` onto its prior self instead of duplicating it. The merge is
    a **union** — a row present in one file and absent in another is kept, because
    silence is not deletion.

    Every value is written as its input had it. A value that does not fit its
    column's TYPE (``8.555`` under ``1DP``, a date in another form than its UNIT
    declares, a padded code) is not repaired on the way out: it is written
    unchanged and [`validate`][laterite.validate] reports it on the merged file
    under the rule that reports it on the input. [`fix`][laterite.fix] on the
    merged file repairs it and lists what it changed. ``merge`` changes a value
    only where you asked: the padding or rounding ``on_type_clash`` names, a
    ``recode`` or ``on_code_case`` rewrite, and the ``tran`` stamp, each
    reported in ``warnings``. Passing ``mode="autofix"`` also asks for the
    validator's safe repairs, which are not reported there.

    Columns are reconciled per heading. When two files declare the same heading with
    **different TYPEs**, ``on_type_clash`` decides — and the default (``"error"``)
    refuses to guess, raising [`MergeConflictError`][laterite.MergeConflictError]:

    The other four values are a ladder, each trying harder to keep the column a
    number. Types sit on three levels: fixed-form numbers (``nDP``, ``nSF``,
    ``nSCI``), then ``U`` (any finite number), then ``X`` (anything).

    * ``"promote"`` keeps the column *numeric* when every clashing code is in the
      ``nDP`` family: it takes the greatest precision (``2DP`` + ``5DP`` → ``5DP``)
      and zero-pads the coarser file's values (``10.00`` → ``10.00000``), so the
      merged file satisfies Rule 8. No digit is ever changed, and a value it
      cannot pad losslessly is kept as written and warned about; Rule 8
      reports it on the merged file.
    * ``"coerce"`` does the same, and a column one file declared ``X`` joins the
      typed column (``2DP`` + ``X`` → ``2DP``). Numeric values are zero-padded,
      never rounded. A value that cannot be padded (it is not a number, or
      has more decimal places than the column) is kept as written and
      counted in one warning for the column; Rule 8 then reports it on the
      merged file.
    * ``"widen"`` always finishes, going up only as far as needed: ``U`` when
      every clashing code is a number type, ``X`` otherwise. It rewrites no
      value. A column widened to ``U`` gains a ``U`` row in the ``TYPE`` group
      if the file had none.
    * ``"round"`` merges *down*: when every clashing code is ``nDP`` it takes the
      coarsest precision and rounds the finer values half away from zero
      (``12.55`` → ``12.6``, ``-12.55`` → ``-12.6``), on the decimal text. Its
      warning says how many values lost a non-zero digit. It refuses a KEY
      heading. No other value ever rounds.

    ``"promote"``, ``"coerce"`` and ``"round"`` have no fallback: a clash they
    cannot settle raises [`MergeConflictError`][laterite.MergeConflictError],
    naming every such column at once, and no column is turned to text. Pass
    ``"widen"`` for a merge that always finishes.

    ``"promote"`` is what lets a merged file still value-dedup against its own
    inputs: [`_content_hash`][laterite.read] canonicalises ``10.00`` as a *number*
    under ``2DP`` but as a *string* under ``U`` or ``X``, so a widened column no
    longer matches its typed source while a promoted one does.

    Every settled clash leaves one warning per heading, and its ``kind`` says what
    became of the column: ``type_promoted`` (the greatest ``nDP`` precision),
    ``type_coerced`` (an ``X`` column joined the typed one), ``type_widened_to_u``
    (number types, now ``U``), ``type_widened`` (two different non-``X`` types,
    now ``X``), ``type_absorbed_by_x`` (one typed column met a file declaring it
    ``X``, so it is now ``X``) or ``type_rounded`` (the coarsest ``nDP``
    precision).

    A column widening, promoting or coercing around an unchanged value is *not* a
    revision: zero-padding changes the bytes but not the value. In a rounded
    column a revision is judged on the rounded values, so rounding alone is never
    one; it is reported by ``type_rounded``.

    A conflicting **UNIT** is fatal in every mode: ``TYPE`` has a universal absorber
    (``X``), ``UNIT`` has none, and silently picking one would mislabel the other
    file's values.

    The merged file genuinely *is* a new transmission, so pass a ``tran`` to stamp
    it with a synthesised ``TRAN`` row, which also records the input issues/dates
    in ``TRAN_REM`` for provenance. Omit it and the inputs' own ``TRAN`` rows are
    reconciled like any other group, with a warning that no merge-transmission
    stamp was supplied.

    Returns a [`MergeResult`][laterite.MergeResult] — the merged ``bytes`` plus the
    ``warnings`` and per-row ``revisions`` audit. This is the same engine
    ``lat merge`` uses.

    Args:
        *sources: Two or more documents to merge, each a path, AGS4 text, raw bytes,
            a file-like, or an [`Ags4File`][laterite.Ags4File]. Order is authority —
            a later argument wins a KEY conflict.
        on_type_clash: How to settle a heading two files typed differently:
            ``"error"`` (default, refuse), ``"promote"`` (keep the greatest
            ``nDP`` precision, zero-padding the coarser values), ``"coerce"``
            (promote, and an ``X`` column joins the typed one), ``"widen"``
            (``U`` for number types, ``X`` otherwise; no value rewritten) or
            ``"round"`` (the coarsest ``nDP`` precision, rounded).
        on_missing_tran: What to do when no ``tran`` is given and the sources carry
            ``TRAN`` rows of their own — ``"reconcile"`` (default) folds ``TRAN``
            like any other group and warns, leaving a merged file with one ``TRAN``
            row per input, which Rule 14 refuses; ``"error"`` raises
            [`MergeConflictError`][laterite.MergeConflictError] before any bytes are
            produced. Has no effect when ``tran`` is given.
        dict_version: Dictionary edition used to resolve each group's KEY headings.
            Defaults to ``None`` (taken from the newest file's ``TRAN_AGS``).
        encoding: WHATWG encoding label for every input; defaults to UTF-8. A
            byte it does not decode raises [`NotAgs4Error`][laterite.NotAgs4Error]
            rather than being merged as a replacement character, so name the
            legacy encoding (``cp1252``, which decodes every byte) for a file
            that is not UTF-8.
        tran: The transmission the merged file represents, as a
            [`TranStamp`][laterite.TranStamp]. Omit it and ``TRAN`` is reconciled
            like any other group, with a warning noting no merge-transmission
            stamp was supplied — and because ``TRAN_ISNO`` is a KEY heading, each
            input's transmission normally survives, leaving more ``TRAN`` rows
            than Rule 14 permits. ``remarks`` is *appended* to
            merge's own provenance note (``"Merged from N deliveries: …"``)
            rather than replacing it — both are true of the merged file.
        dict_rows: What to do with the sources' unioned ``DICT`` rows. ``"keep"``
            (default) writes them as reconciled. ``"prune"`` drops each row that
            restates a group or heading in the edition's standard dictionary —
            exporters often write one for every heading, so a merge piles them
            up — and each row defining a group or heading the merged file does
            not contain. ``DICT`` is written after the other groups, and is left
            out when no row remains and no non-standard heading needs it
            (Rule 18). Pruning never adds a finding.
        row_order: The order the merged rows are written in. ``"input"``
            (default) is first-seen order across the sources, which interleaves
            the deliveries. ``"key"`` sorts each group by its KEY headings, as
            [`build_ags4`][laterite.build_ags4]'s ``row_order`` describes.
            Sorting happens after reconciliation, so it never changes which row
            wins, nor ``revisions`` or ``warnings`` — only the order rows are
            written in.
        on_code_case: What to do with ABBR codes under one heading that are
            equal ignoring letter case but differ as written
            (``"Undisturbed"`` / ``"UNDISTURBED"``). Each such set is reported in
            every mode as an ``abbr_code_case`` warning whose ``case`` field lists
            every spelling with the inputs that used it, the ``suggested``
            standard spelling (``None`` when there is not exactly one) and the
            spelling it was ``resolved`` to (``None`` when left as written).
            ``"keep"`` (default) leaves them as written, so the output is as
            before. ``"standard"`` rewrites a set to the edition's standard code
            when exactly one matches it ignoring case — even a spelling no input
            used — in the ABBR rows and every ``PA`` cell under that heading,
            part by part for values joined with ``TRAN_RCON``. A set with no
            standard match, or several, is left as written. The rewrite runs
            before reconciliation, so a settled case difference is not a
            revision.
        recode: Rewrites you name, ``{heading: {from_code: to_code}}`` — for
            example ``{"TRIG_COND": {"Undisturbed": "UNDISTURBED"}}``. Applied
            like ``"standard"`` (ABBR rows and every ``PA`` cell, part by part,
            before reconciliation) and before it, so it wins for the sets it
            names. The ABBR row a target ends with is the target's own row when
            an input declares one; otherwise it takes the standard description,
            failing that the first mapped row's. A heading no input types ``PA``,
            or a code no input uses under it, is refused.
        dictionary: A custom AGS4 dictionary — a path or the raw ``.ags``/JSON bytes
            of one — layered over a base edition detected from the dictionary itself
            unless ``dict_version`` forces it or ``dict_replace`` drops it. It is the
            dictionary for everything merge asks one: the KEY headings that decide
            which rows are the same row (so a group only it defines is merged on its
            KEYs, not on whole rows), a revised parent's children, and, as the merged
            file is written, its column order, the UNIT/TYPE of a stamped TRAN, the
            keys ``row_order="key"`` sorts by and the rows ``dict_rows="prune"``
            counts as restating it. The newest file's ``TRAN_AGS`` is then not
            consulted.
        dict_replace: Treat ``dictionary`` as a full replacement — no bundled edition
            contributes (default ``False``). Cannot be combined with
            ``dict_version``.
        mode: What the write that ends the merge does about findings on the
            merged file, as in [`build_ags4`][laterite.build_ags4] but with
            another default. ``"report"`` (default) writes every value as merge
            left it. ``"autofix"`` also applies the validator's safe repairs,
            and nothing in ``warnings`` or ``revisions`` lists what they
            changed; [`fix`][laterite.fix] on the merged file does. ``"strict"``
            refuses a merged file with an error-severity finding, writing
            nothing.

    Returns:
        A [`MergeResult`][laterite.MergeResult]: the merged ``bytes`` and the
        ``warnings`` / ``revisions`` audit.

    Raises:
        MergeConflictError: Its ``kind`` names the refusal. ``"type_conflict"``:
            a heading was typed differently by two files and
            ``on_type_clash="error"`` (the default) refused to settle it, or
            ``"promote"``, ``"coerce"`` or ``"round"`` could not.
            ``"unit_conflict"``: two files declared conflicting UNITs (fatal in
            every mode). ``"missing_tran"``: no ``tran`` was given and
            ``on_missing_tran="error"`` refused rather than warned.
            ``"key_collision"``: a code rewrite (``recode`` or
            ``on_code_case="standard"``) would give two rows the same KEY they
            did not share, so merging them would lose a row. ``"emit_error"``:
            the merged output failed to emit, or ``mode="strict"`` refused it.
        BadDictError: ``on_code_case`` is not ``"keep"`` or ``"standard"`` (the
            same refusal as an unknown ``on_type_clash``), ``mode`` is not
            ``"autofix"``, ``"report"`` or ``"strict"``, a ``recode`` entry
            names a heading no input types ``PA`` or a code no input uses, or
            ``dictionary`` cannot be read or is not a dictionary.
        ValueError: Fewer than two sources were given, ``dict_rows`` is not
            ``"keep"`` or ``"prune"``, or ``row_order`` is not ``"input"`` or
            ``"key"``.
        NotAgs4Error: A source has no GROUP row, or holds a byte ``encoding``
            does not decode (exit code 4).
        UnsupportedEditionError: A source is in AGS3's syntax (exit code 4).
    """
    if len(sources) < 2:
        raise ValueError("merge needs at least two source documents")
    _dict_rows_arg(dict_rows)
    _row_order_arg(row_order)
    import json

    dict_path, dict_bytes = _split_dict(dictionary)
    r = _native.merge_files(
        [_source_bytes(s) for s in sources],
        on_type_clash=on_type_clash,
        on_missing_tran=on_missing_tran,
        dict_version=dict_version,
        encoding=encoding,
        tran_issue=tran.issue if tran else None,
        tran_date=tran.date if tran else None,
        tran_producer=tran.producer if tran else None,
        tran_recipient=tran.recipient if tran else None,
        tran_status=tran.status if tran else None,
        tran_description=tran.description if tran else None,
        tran_remarks=tran.remarks if tran else None,
        dict_rows=dict_rows,
        row_order=row_order,
        on_code_case=on_code_case,
        recode=(
            None if recode is None else {h: dict(codes) for h, codes in recode.items()}
        ),
        dict_path=dict_path,
        dict_bytes=dict_bytes,
        dict_replace=dict_replace,
        mode=mode,
    )
    r = raise_for(r)
    return MergeResult(
        r["merged"],
        json.loads(r["warnings_json"]),
        json.loads(r["revisions_json"]),
    )
