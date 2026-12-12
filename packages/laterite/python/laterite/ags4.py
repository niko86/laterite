"""AGS4 → typed PROJ tree, in one call — on the DuckDB-free base path.

The base AGS4 typed reader: hand it an AGS4 transfer file, get the
typed-graph form directly.

**Where the tree comes from** (#1443). The linkage, the casting and the drop
report are core's ``typed_read``, in Rust, which Node's ``readTyped`` and the
Rust crate's ``typed`` feature build from too, so the three cannot disagree
about which row is whose child. This module only turns that host-neutral tree
into classes: the compiled ``#[pyclass]`` types for the standard groups, and
``laterite.dynamic`` classes for the rest. Until #1443 the linkage was written
here, in Python; core's port of it is held to that code's behaviour
(``dec-shared-typed-read`` in the wiki has the contract).

It stays a *base* API: the tree comes from the base parser and the registry,
no DuckDB, so it works on a plain ``pip install laterite``.
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Any, NamedTuple

from laterite import (
    Ags4Error,
    _repeated_heading_error,
    _resolve_source,
    dynamic,
    raise_for,
)
from laterite import _laterite_native as _native

if TYPE_CHECKING:
    from os import PathLike

__all__ = ["TypedRead", "read_typed"]


class TypedRead(NamedTuple):
    """What [`read_typed`][laterite.ags4.read_typed] returns with
    ``with_report=True``: the root, what the typed view left out, and the
    other roots."""

    #: The root PROJ instance, as ``read_typed`` returns it alone.
    root: Any
    #: Per group code, what the typed view of that group leaves out, for each
    #: group that loses anything: ``headings_not_in_dictionary`` (file headings
    #: the dictionary does not give the group, whose cells are not read),
    #: ``nulled_cells`` (``{"line", "heading", "value"}`` for a cell whose text
    #: does not read as its type), ``merged_rows`` (``{"line", "into"}`` for a
    #: row identical to an earlier one) and ``orphans`` (the lines of rows
    #: whose declared parent could not be found, which the graph cannot
    #: reach; never the rows of a group the dictionary gives no parent).
    report: dict[str, dict[str, Any]]
    #: The roots beside PROJ: every group the dictionary gives no parent,
    #: other than PROJ and the groups that describe the file (TRAN, UNIT,
    #: TYPE, ABBR, DICT, FILE). Each code (``LBSG``, ``PREM``, ``STND``) maps
    #: to its rows, each with its children (an LBSG's ``lbsts``), or to an
    #: empty list when the file holds none.
    roots: dict[str, list[Any]]


def read_typed(
    source: Any = None,
    *,
    path: str | PathLike[str] | None = None,
    text: str | None = None,
    data: bytes | bytearray | memoryview | None = None,
    encoding: str | None = None,
    truncate_excess_fields: bool = False,
    with_report: bool = False,
) -> Any:
    """Read an AGS4 transfer — from a path, a file-like, raw bytes, or in-memory
    text — and return its typed PROJ tree.

    The base AGS4 typed read: hand it AGS4 and get the whole transfer back as a
    single live object graph, rooted at its PROJ row, with every group already cast
    to its AGS data type. This is the *base* door — it stands the PROJ tree up from
    the pure-string parser and the dictionary registry alone, so it works on a plain
    ``pip install laterite`` with no DuckDB on the path.

    Cells are cast by the **dictionary** type of their heading, not by the file's
    TYPE row: a ``SAMP_TOP`` is a ``float`` whatever the file declares, and a cell
    whose text does not read as that type is ``None``. [`read`][laterite.read]
    follows the TYPE row instead. A group the dictionary does not know has no
    dictionary type, so its TYPE row decides.

    Input is resolved exactly as [`read`][laterite.read]: one positional ``source``
    is auto-detected (path / file-like / bytes / AGS4 text), and the keyword-only
    ``path=`` / ``text=`` / ``data=`` doors name an ambiguous input to skip the
    sniff. ``encoding`` (a WHATWG label, default UTF-8) governs how bytes / path
    input is decoded — ``text=`` is already a string and is untouched.

    The shape it hands back mirrors the standard's parent/child model rather than the
    file's flat ``GROUP`` / ``HEADING`` / ``DATA`` blocks: the one PROJ instance is the
    root, and each group hangs off its parent under a ``<child code lower>s`` list
    (``root.locas``, a LOCA's ``samps``, and so on). Edges are recovered from the
    groups' shared KEY headings; identical raw rows collapse to one instance (first
    occurrence wins), and a non-PROJ row whose parent can't be resolved is built but
    left out of the tree as an orphan — the same way the converter drops a row whose
    parent reference points at nothing.

    Groups present in the file but absent from the standard dictionary flow through
    the `laterite.dynamic` factory: they become runtime classes parented to
    LOCA, every heading OTHER-status carrying the file's declared AGS type (an empty
    type padded to ``X``).

    Args:
        source: The AGS4 to read, auto-detected as a path, a file-like, raw bytes,
            or in-memory AGS4 text. Leave as ``None`` and use one of the keyword
            doors below to be explicit.
        path: Explicit on-disk path to an AGS4 file (keyword-only).
        text: Explicit already-decoded AGS4 text (keyword-only); not subject to
            ``encoding``.
        data: Explicit raw AGS4 bytes (keyword-only).
        encoding: WHATWG encoding label for bytes / path input (keyword-only);
            defaults to UTF-8. Ignored for ``text=``.
        truncate_excess_fields: Read a DATA row with more fields than its group
            has headings without the extra values, as ``lat read
            --truncate-excess-fields`` does, instead of refusing the file
            (keyword-only); default ``False``.
        with_report: Return a [`TypedRead`][laterite.ags4.TypedRead] of the
            root, a report of what the typed view left out, and the roots
            beside PROJ (LBSG, PREM, STND), instead of the root alone
            (keyword-only); default ``False``.

    Returns:
        The root PROJ instance, with descendant groups attached under their
        ``<child code lower>s`` lists. Standard groups are the compiled
        ``#[pyclass]`` types; custom / passthrough groups are dynamic classes minted
        via `laterite.dynamic.get_or_register`. With ``with_report``, a
        [`TypedRead`][laterite.ags4.TypedRead] of that root, the report and
        the other roots.

    Raises:
        FileNotFoundError: if a resolved path does not exist.
        NotAgs4Error: if the input is not valid AGS4, or holds a byte
            ``encoding`` (UTF-8 by default) does not decode.
        NoProjError: if the file parses but contains no PROJ row (every AGS4
            transfer must have exactly one). It is also a ``RuntimeError``, the
            class this raised before (``exit_code`` 6).
        Ags4Error: if a DATA row has more fields than its group has headings
            and ``truncate_excess_fields`` is not set (``exit_code`` 6): the
            extra values belong to no heading, so the row cannot be read
            faithfully. [`read`][laterite.read] refuses the same row. Also if
            a group's HEADING row names a heading twice (``exit_code`` 6), as
            [`read`][laterite.read] refuses that group: two columns would
            share one name.
    """
    p, txt, raw = _resolve_source(source, path=path, text=text, data=data)
    # Lossless, as `read` is: a byte the encoding does not decode is refused,
    # not replaced (#1377).
    tree = _native.typed_read(
        path=p,
        text=txt,
        data=raw,
        encoding=encoding,
        truncate_excess_fields=truncate_excess_fields,
    )
    if not tree["ok"]:
        if tree["error_kind"] == "repeated_heading":
            raise _repeated_heading_error(tree["group"], tree["heading"], others=False)
        if tree["error_kind"] == "excess_fields":
            # The class `lat read` gives the row: unusable as read.
            raise Ags4Error(tree["error"], exit_code=tree["exit_code"])
        raise_for(tree)

    # Per group (parents first), its instances in row order.
    built: list[list[Any]] = []
    for group in tree["groups"]:
        code = group["code"]
        names = [name.lower() for name, _ in group["headings"]]
        cls = _class_for(code, group)
        instances = [cls(**dict(zip(names, row, strict=True))) for row in group["rows"]]
        built.append(instances)
        parent_group = group["parent_group"]
        if parent_group is None:
            continue
        parents = built[parent_group]
        for instance, parent in zip(instances, group["parents"], strict=True):
            if parent is not None:
                _attach_child(parents[parent], code, instance)

    root = built[tree["root_group"]][0]
    if with_report:
        roots = {
            code: [] if at is None else built[at] for code, at in tree["roots"].items()
        }
        return TypedRead(root, tree["report"], roots)
    return root


def _class_for(code: str, group: dict[str, Any]) -> type:
    """Compiled ``#[pyclass]`` for a standard group; a ``laterite.dynamic``
    class for a custom one (every heading the file's, typed by its TYPE row)."""
    if not group["custom"]:
        return getattr(_native, code)
    return dynamic.get_or_register(
        code, [{"name": name, "type": ags_type} for name, ags_type in group["headings"]]
    )


def _attach_child(parent: Any, child_code: str, child: Any) -> None:
    """Append ``child`` to the parent's ``<child_code lower>s`` list. For a
    compiled parent the list field already exists; for a custom child it is
    made here, via setattr."""
    field = f"{child_code.lower()}s"
    existing = getattr(parent, field, None)
    if existing is not None:
        existing.append(child)
    else:
        setattr(parent, field, [child])
