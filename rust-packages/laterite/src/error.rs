//! One error type for the whole surface.
//!
//! Opaque struct + coarse kind, rather than an enum mirroring the engines'.
//! Every engine error type is free to gain a variant — that is the point of the
//! two tiers — and re-exporting them here would make each of those a breaking
//! change for every consumer of this crate.

use std::fmt;

/// What went wrong, coarsely.
///
/// `#[non_exhaustive]` because this list will grow: a consumer must be able to
/// keep compiling when it does. Match with a `_` arm, or use [`Error::kind_str`]
/// if you are routing on the string.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The file could not be read, written, or found.
    Io,
    /// The bytes are not AGS4 — structurally unparseable, not merely invalid.
    NotAgs4,
    /// A dictionary or edition was requested that does not exist or does not parse.
    BadDictionary,
    /// The data could not be written as valid AGS4.
    Emit,
    /// A caller argument was wrong — an unknown group code, a row index out of
    /// range, an encoding label nothing recognises.
    InvalidArgument,
    /// Something the engine reported that this crate does not classify.
    ///
    /// Not dead weight: the engine names its error kinds as strings and is the
    /// single producer of that domain, so it can add one without this crate
    /// changing. Mapping such a token onto whichever existing kind looked
    /// closest would be a confident wrong answer; this is the honest one. It
    /// carries the engine's own message.
    Other,
    // --- Appended, and that is not a style choice ------------------------
    //
    // New variants go at the END of this enum, never in the middle, however
    // much better they would read grouped with their neighbours. A variant's
    // discriminant is its position, so inserting one renumbers every variant
    // after it and breaks any downstream `kind as isize` — `cargo semver-checks`
    // calls that a MAJOR change and is right to. `#[non_exhaustive]` makes
    // APPENDING a variant non-breaking; it does nothing for inserting one.
    // Learned by inserting these two above `Other` and moving it from 5 to 7.
    /// Two files being merged declare different AGS TYPEs for one heading, and
    /// no resolution was chosen.
    ///
    /// Its own kind rather than [`ErrorKind::InvalidArgument`] because the
    /// caller CAN settle it — [`ags4::Merge::on_type_clash`](crate::ags4::Merge::on_type_clash)
    /// chooses how. Also raised when the chosen mode will not settle a column:
    /// `Promote`, `Coerce` and `Round` never fall back to text.
    /// The Python, Node and `lat` surfaces draw the same distinction under the
    /// same `type_conflict` token.
    TypeConflict,
    /// Two files being merged declare different UNITs for one heading.
    ///
    /// Separate from [`ErrorKind::TypeConflict`] because it is fatal in every
    /// mode and the two need different fixes: no resolution absorbs a unit
    /// disagreement, since picking one would silently mislabel the other file's
    /// values. Reconcile the `UNIT` row in the sources.
    UnitConflict,
    /// A merge was asked to refuse when no transmission stamp is supplied
    /// ([`ags4::MissingTran::Refuse`](crate::ags4::MissingTran::Refuse)) and
    /// none was.
    ///
    /// Its own kind rather than [`ErrorKind::InvalidArgument`] for the same
    /// reason the two above are: it is a merge refusal, it shares their exit
    /// code, and a caller routing on `kind_str()` should be able to tell which
    /// of merge's three refusals it hit — they need three different fixes.
    MissingTran,
    /// The file declares an edition this build knows of and refuses: AGS3.
    ///
    /// Split from [`ErrorKind::BadDictionary`] because the two are different
    /// mistakes with different exit codes on `lat`: asking for an edition that
    /// does not exist is a bad argument, while a file declaring one this build
    /// will not judge against an AGS4 dictionary is a file it cannot work with.
    UnsupportedEdition,
    /// A certificate named as the one for a file does not match it.
    ///
    /// Not raised by this crate today: its [`ags4::Validate::index`](crate::ags4::Validate::index)
    /// and [`ags4::Read::index`](crate::ags4::Read::index) take a certificate as a hint,
    /// as `lat validate --index` does, so a stale one runs the full check and
    /// [`ags4::Report::revalidate_reason`](crate::ags4::Report::revalidate_reason)
    /// says why. The kind exists so a caller routing on the shared `stale_cert`
    /// token, which the Python and Node surfaces raise, has a variant to name.
    StaleCertificate,
    /// The on-disk `FILE/` check (Rule 20) was asked of bytes or text, where
    /// there is no directory to look beside.
    ///
    /// Its own kind rather than [`ErrorKind::InvalidArgument`] so a service
    /// validating uploads can tell "drop `check_files`" from any other bad
    /// argument without reading the message.
    WorldCheckRequiresSource,
    /// A merge [`recode`](crate::ags4::Merge::recode) would give two rows of one
    /// group the same KEY, so the merge was refused.
    ///
    /// The fourth merge refusal, kept apart from the other three for the reason
    /// they are kept apart from each other: each needs a different fix. This one
    /// needs a different rewrite, or none. The Python, Node and `lat` surfaces
    /// raise it under the same `key_collision` token and exit code.
    KeyCollision,
    /// A typed read was given a file with no PROJ row, so its struct graph
    /// has no root: every AGS4 transfer has exactly one.
    ///
    /// Raised by `ags4::read_typed`, behind the `typed` feature, but present
    /// without it so a caller routing on the shared `no_proj` token, which
    /// Python's and Node's `NoProjError` carry, has a variant to name (#1443).
    NoProj,
}

impl ErrorKind {
    /// The stable wire token for this kind.
    ///
    /// Shared verbatim with the Python, Node and `lat` surfaces, which is what
    /// makes it worth freezing: a tool that routes on laterite's error strings
    /// gets the same tokens whichever binding produced them. These strings are
    /// part of the public API and will not change under a consumer.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorKind::Io => "io",
            ErrorKind::NotAgs4 => "not_ags4",
            ErrorKind::BadDictionary => "bad_dict",
            // `emit_error`, as Python and Node raise it: this crate said `emit`,
            // so one failed write routed two ways (#1417).
            ErrorKind::Emit => "emit_error",
            ErrorKind::InvalidArgument => "invalid_argument",
            ErrorKind::TypeConflict => "type_conflict",
            ErrorKind::UnitConflict => "unit_conflict",
            ErrorKind::MissingTran => "missing_tran",
            ErrorKind::UnsupportedEdition => "unsupported_edition",
            ErrorKind::StaleCertificate => "stale_cert",
            ErrorKind::WorldCheckRequiresSource => "world_check_requires_source",
            ErrorKind::KeyCollision => "key_collision",
            ErrorKind::NoProj => "no_proj",
            ErrorKind::Other => "error",
        }
    }

    /// The process exit code `lat` exits with for the same failure, so a
    /// wrapper binary can exit the same way without restating the mapping.
    ///
    /// 3 the file could not be read or found · 4 it is not AGS4 or declares an
    /// edition this build refuses · 5 a bad dictionary or argument · 6 a merge
    /// refusal, an emit failure, a typed read with no PROJ row, or anything
    /// else. The same numbers the Python
    /// and Node surfaces give. 1 is never returned: on `lat` it means the file
    /// was checked and has findings, which is a result, not an error.
    #[must_use]
    pub fn exit_code(self) -> i32 {
        // Held to the binary by `laterite-cli/tests/cli_exit_codes.rs`, which
        // causes each failure through this crate and through `lat` and compares
        // the two. A new kind needs a row there as well as an arm here.
        match self {
            ErrorKind::Io => 3,
            // A stale certificate takes 4 from the surfaces that raise it: `lat`
            // never does (its `--index` is a hint), so it has no number to copy.
            ErrorKind::NotAgs4 | ErrorKind::UnsupportedEdition | ErrorKind::StaleCertificate => 4,
            ErrorKind::BadDictionary
            | ErrorKind::InvalidArgument
            | ErrorKind::WorldCheckRequiresSource => 5,
            ErrorKind::Emit
            | ErrorKind::TypeConflict
            | ErrorKind::UnitConflict
            | ErrorKind::MissingTran
            | ErrorKind::KeyCollision
            | ErrorKind::NoProj
            | ErrorKind::Other => 6,
        }
    }
}

/// An error from any laterite operation.
///
/// Deliberately a struct with private fields, not an enum. Adding a case to a
/// public enum is a breaking change; adding an [`ErrorKind`] to this is not.
pub struct Error {
    kind: ErrorKind,
    message: String,
    /// The engine error, kept so `{:#}` and an `anyhow`/`eyre` chain render the
    /// underlying detail. It is wrapped in a PRIVATE newtype (see [`Source`]),
    /// so `source()` can be walked and printed but never `downcast_ref` onto an
    /// engine type — which would put that type back in the public API through
    /// the back door.
    source: Option<Source>,
}

struct Source(String);

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Source {}

impl Error {
    pub(crate) fn new(kind: ErrorKind, message: impl Into<String>) -> Error {
        Error {
            kind,
            message: message.into(),
            source: None,
        }
    }

    pub(crate) fn with_source(
        kind: ErrorKind,
        message: impl Into<String>,
        source: impl fmt::Display,
    ) -> Error {
        Error {
            kind,
            message: message.into(),
            source: Some(Source(source.to_string())),
        }
    }

    /// Which coarse category this is.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The stable wire token — shorthand for `self.kind().as_str()`.
    #[must_use]
    pub fn kind_str(&self) -> &'static str {
        self.kind.as_str()
    }

    /// The process exit code `lat` exits with for this failure — shorthand for
    /// `self.kind().exit_code()`.
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        self.kind.exit_code()
    }
}

impl fmt::Display for Error {
    /// `{}` is the message alone; `{:#}` appends the cause.
    ///
    /// Plain `{}` stays terse because that is what a wrapper expects: `anyhow`
    /// and `eyre` walk `source()` themselves and print each link with `{}`, so an
    /// error that appended its own cause would render it twice in every chain.
    ///
    /// `{:#}` exists because the terse form alone is not always enough to act on,
    /// and a caller who is *not* using one of those crates has otherwise no way to
    /// see the cause short of walking `source()` by hand. The field's doc has
    /// claimed `{:#}` did this since the crate was written; it does now.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        if let Some(source) = self.source.as_ref().filter(|_| f.alternate()) {
            write!(f, ": {source}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("kind", &self.kind)
            .field("message", &self.message)
            .field("source", &self.source)
            .finish()
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|s| s as &(dyn std::error::Error + 'static))
    }
}
