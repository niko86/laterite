"""Exception hierarchy + mapping from the native layer's error dicts.

The Rust module never raises for un-validatable input — it returns
``{"ok": False, "error_kind", "error", "exit_code"}``. The nice API
and ``compat`` translate that into Python exceptions here; the CLI
reads ``exit_code`` directly. ``exit_code`` mirrors the Rust
``lat`` binary (3 not-found/io, 4 not-utf8/not-ags4/
unsupported-edition, 5 bad-dict/bad-args).
"""

from __future__ import annotations

import builtins
from typing import Literal, cast

#: Which refusal a [`MergeConflictError`][laterite.MergeConflictError] is, as
#: its ``kind``: ``"type_conflict"`` (two files typed a heading differently and
#: ``on_type_clash`` did not settle it), ``"unit_conflict"`` (two files gave a
#: heading different UNITs, fatal in every mode), ``"missing_tran"`` (no
#: ``tran`` and ``on_missing_tran="error"``), ``"key_collision"`` (a code
#: rewrite would give two rows one KEY) or ``"emit_error"`` (the merged file
#: could not be written, which includes ``mode="strict"`` refusing it). The
#: same tokens the native layer reports, and Node's ``MergeConflictError.kind``.
MergeConflictKind = Literal[
    "type_conflict", "unit_conflict", "missing_tran", "key_collision", "emit_error"
]


class Ags4Error(Exception):
    """Base for every laterite error. Carries the validator exit code."""

    exit_code: int = 1

    def __init__(self, message: str, *, exit_code: int | None = None) -> None:
        super().__init__(message)
        if exit_code is not None:
            self.exit_code = exit_code


class _NotACertError(Ags4Error, ValueError):
    """``index=`` names a file that is not an ``.ags.idx`` certificate.

    Private, and a ``ValueError`` as well as an ``Ags4Error``: this case was a
    bare ``ValueError`` until #1283, so ``except ValueError`` written against
    that still catches it, and ``except Ags4Error`` now does too."""

    exit_code = 6


# Named for the builtin it extends, as Node names its own. From here down this
# module's bare `FileNotFoundError` is this class; the builtin is spelled
# `builtins.FileNotFoundError` wherever it is the one meant.
class FileNotFoundError(builtins.FileNotFoundError, Ags4Error):
    """A path laterite was given to read could not be opened.

    Both the builtin ``FileNotFoundError`` and an [`Ags4Error`][laterite.Ags4Error]:
    ``except FileNotFoundError`` written against the builtin this case raised
    before still catches it, and ``except Ags4Error`` now catches it with the
    rest. ``exit_code`` is ``3``, as ``lat`` exits for the same failure and Node's
    ``FileNotFoundError`` carries.

    ``laterite.compat`` does not raise it: python-ags4 raises the builtin, so
    the drop-in does too."""

    exit_code = 3

    def __init__(self, *args: object, exit_code: int | None = None) -> None:
        # The builtin's constructor rather than `Ags4Error`'s, because it is the
        # one that reads `(errno, strerror, filename)` into the attributes an
        # `OSError` handler looks at.
        builtins.FileNotFoundError.__init__(self, *args)
        if exit_code is not None:
            self.exit_code = exit_code


class _UnreadableCertError(FileNotFoundError):
    """``index=`` names a certificate that cannot be read.

    Private, and a ``FileNotFoundError`` as well as an ``Ags4Error``, for the
    reason ``_NotACertError`` is a ``ValueError``: this case was the bare builtin
    until #1288, so ``except FileNotFoundError`` still catches it, and ``except
    Ags4Error`` now does too."""


class NotAgs4Error(Ags4Error):
    """Input has no GROUP rows — not a parseable AGS4 file."""

    exit_code = 4


class UnsupportedEditionError(Ags4Error):
    """A recognised but unsupported edition (AGS3). Clean-room refuses
    rather than silently validating it against an AGS4 schema (O-30)."""

    exit_code = 4


class BadDictError(Ags4Error):
    """Bad ``--dict-version`` / unimplemented external ``--dict`` (O-28)."""

    exit_code = 5


class StaleCertError(Ags4Error):
    """A passed ``index=`` certificate (``.ags.idx``) does not match the file it
    was read for — its size/SHA-256 differ, so its byte offsets and clean verdict
    are now lies. Raised by **both** doors that take ``index=`` — [`read`][laterite.read]
    and [`validate`][laterite.validate] — because naming one asserts "this cert is for
    this file", and a false assertion is an error rather than a silent fall-back to
    re-validation. Rebuild it (``read(p).validate().certify()``).

    NOT raised for a cert that is genuinely for these bytes but cannot answer *this*
    question — a different rule engine, a severity tier it never measured,
    ``check_files=True``. That is not a caller error: the rules run and
    [`Report.revalidate_reason`][laterite.Report.revalidate_reason] says why the cert
    did not stand in. A handle carrying a cert from ``read(index=)`` is in the same
    position: nothing was asserted at ``.validate()``, so nothing is raised there.
    """

    exit_code = 4


class WorldCheckRequiresSourceError(Ags4Error):
    """``check_files=True`` was asked of an input with no path — [`read`][laterite.read]
    of ``bytes`` or ``str``, where there is no directory for the sibling ``FILE/`` tree
    to be in.

    Rule 20's on-disk half is the one check that reads state the AGS4 bytes do not
    contain, so it is the one check that cannot be answered from content alone. The
    engine used to answer it anyway — by dropping the request and reporting Rule 20
    clean. Passing a path (``read("delivery.ags")``) makes the question answerable;
    dropping ``check_files`` makes it unasked. Both are honest; a silent clean was not.
    """

    exit_code = 5


class MergeConflictError(Ags4Error):
    """A [`merge`][laterite.merge] could not be reconciled. Either two files typed the
    same heading differently and ``on_type_clash="error"`` (the default) refused to
    guess, or the chosen ``"promote"``, ``"coerce"`` or ``"round"`` could not settle
    it — pass ``"widen"`` for a merge that always finishes; or two files declared
    conflicting **UNITs**, which is
    fatal in every mode (no mode can absorb it — see below); or a requested ABBR
    code rewrite (``recode`` / ``on_code_case="standard"``) would give two rows the
    same KEY, so merging them would lose one; or the merged output failed the
    emitter's own re-validation.

    ``kind`` says which of these it was, as a
    [`MergeConflictKind`][laterite.MergeConflictKind] token, so a caller can
    route on it without matching the message. It is ``None`` only on an
    instance built by hand. Every kind is this one class with exit code ``6``,
    so ``except MergeConflictError`` catches them all."""

    exit_code = 6

    def __init__(
        self,
        message: str,
        *,
        exit_code: int | None = None,
        kind: MergeConflictKind | None = None,
    ) -> None:
        super().__init__(message, exit_code=exit_code)
        self.kind: MergeConflictKind | None = kind


class NoProjError(Ags4Error, RuntimeError):
    """[`read_typed`][laterite.ags4.read_typed] was given a file with no PROJ
    row, so its typed tree has no root: every AGS4 transfer has exactly one.

    A ``RuntimeError`` as well as an ``Ags4Error``: this case was a bare
    ``RuntimeError`` until #1443, so ``except RuntimeError`` written against
    that still catches it, and ``except Ags4Error`` now does too. ``exit_code``
    is ``6``, the class a file unusable as read takes. Node throws its own
    ``NoProjError``, and the Rust crate's ``ErrorKind::NoProj`` is the same
    ``no_proj`` token."""

    exit_code = 6


# error_kind (from the Rust layer) → exception. "not_found" and "io" are routed
# inline by `_raise_for`, to whichever `FileNotFoundError` its caller names.
_KIND_TO_EXC: dict[str, type[Ags4Error]] = {
    "not_ags4": NotAgs4Error,
    "not_utf8": NotAgs4Error,
    "unsupported_edition": UnsupportedEditionError,
    "bad_dict": BadDictError,
    "bad_args": BadDictError,
    "world_check_requires_source": WorldCheckRequiresSourceError,
    # Raised BEFORE the engine runs — the point of a named cert is to skip that
    # work, so a mismatch found afterwards would cost what the caller was saving.
    "stale_cert": StaleCertError,
    "type_conflict": MergeConflictError,
    # Fatal in EVERY merge mode — no `on_type_clash` value absorbs a unit clash (laterite-dev#501).
    "unit_conflict": MergeConflictError,
    # `on_missing_tran="error"`: no stamp was supplied and the caller asked to be
    # refused. A merge refusal like the two either side, sharing their exit code —
    # its own token only so a caller can tell the three apart, because the three
    # need different fixes.
    "missing_tran": MergeConflictError,
    # A requested ABBR code rewrite would give two rows one KEY (#1010).
    "key_collision": MergeConflictError,
    "emit_error": MergeConflictError,
    # The typed read's own refusal: the file holds no PROJ row (#1443).
    "no_proj": NoProjError,
}


def raise_for(result: dict) -> dict:
    """Pass a successful native result through; raise the mapped
    exception for a failure dict."""
    return _raise_for(result, compat=False)


def raise_for_compat(result: dict) -> dict:
    """``raise_for`` for ``laterite.compat``, which
    raises the builtin ``FileNotFoundError`` for a path it cannot open.

    python-ags4 raises the builtin, and its ``AGS4Error`` is not one. A drop-in
    script may catch ``AGS4Error`` before ``FileNotFoundError``; an error that
    was both would land in the wrong handler there."""
    return _raise_for(result, compat=True)


def _raise_for(result: dict, *, compat: bool) -> dict:
    if result.get("ok"):
        return result
    kind = result.get("error_kind", "")
    msg = result.get("error", "unknown error")
    code = int(result.get("exit_code", 1))
    if kind in ("not_found", "io"):
        if compat:
            raise builtins.FileNotFoundError(msg)
        raise FileNotFoundError(msg, exit_code=code)
    exc = _KIND_TO_EXC.get(kind, Ags4Error)
    if exc is MergeConflictError:
        # The token is the refusal's name; every one of them is this class.
        raise MergeConflictError(
            msg, exit_code=code, kind=cast("MergeConflictKind", kind)
        )
    raise exc(msg, exit_code=code)
