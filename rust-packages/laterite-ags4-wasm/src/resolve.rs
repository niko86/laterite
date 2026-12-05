//! Turning what a caller *said* into what the engine takes.
//!
//! An encoding label, a `dictVersion` string and a custom-dictionary blob all
//! arrive from JS as text and bytes, and every door that accepts them has to
//! reach the same verdict about what they mean — including what to say when
//! they mean nothing. Shared here rather than per-verb so a label cannot be
//! tolerated at one door and refused at the next.
use crate::boundary::{Kind, Refusal};
use laterite_ags4_validator::{DictVersion, ValidatorError, overlay};

/// Map a `ValidatorError` to a [`Refusal`]. In the wasm path only `NotAgs4` /
/// `UnsupportedEdition` / `BadDict` are actually reachable — there is no
/// filesystem (so no `NotFound`/`Io`) and no on-disk scope (so no
/// `WorldCheckRequiresSource`) — but every arm is mapped so the `match` is
/// total and a new variant is a decision here rather than a silent fallback.
pub(crate) fn classify(e: &ValidatorError) -> Refusal {
    // By variant, to the facade's kinds: the producer's `kind()` token for each
    // but `NotFound`, which the facade folds into `io` as this does. Held to
    // the producer by `classify_agrees_with_the_producer_but_for_not_found`.
    let kind = match e {
        ValidatorError::NotFound(_) | ValidatorError::Io { .. } => Kind::Io,
        ValidatorError::NotAgs4(_) => Kind::NotAgs4,
        ValidatorError::BadDict { .. } => Kind::BadDict,
        ValidatorError::UnsupportedEdition { .. } => Kind::UnsupportedEdition,
        ValidatorError::WorldCheckRequiresSource => Kind::WorldCheckRequiresSource,
    };
    kind.with(e.to_string())
}

/// [`classify`] for a parse the engine refused: `validate`'s report and the
/// refusals of the doors that read as `read` does (#1382) share this one copy,
/// so the slim build carries the conversion once.
#[inline(never)]
pub(crate) fn parse_refusal(e: laterite_ags4_parse::ParseError) -> Refusal {
    classify(&ValidatorError::from(e))
}

/// Resolve a UI encoding label to an `encoding_rs` encoding, via the shared label
/// table in the parse leaf so a label means the same thing on every surface.
///
/// An unknown label is an ERROR, not a fallback. It used to return UTF-8 — which
/// reads like leniency and behaves like corruption: `C3 A9` decodes cleanly as `é`
/// in UTF-8 and `Ã©` in cp1252, so a caller who asked for the wrong label got the
/// wrong text and a clean bill of health. Python raised on the same input. The
/// browser's own select only offers UTF-8 / Windows-1252, so the UI cannot trip
/// this; the wasm API is public, and a caller who names a charset we do not know
/// deserves to be told so.
pub(crate) fn resolve_encoding(
    label: Option<&str>,
) -> std::result::Result<&'static encoding_rs::Encoding, Refusal> {
    laterite_ags4_parse::resolve_encoding(label).ok_or_else(|| {
        Kind::InvalidArgument.with(format!("unknown encoding {:?}", label.unwrap_or("")))
    })
}

/// Map a UI dict-version string to a forced edition. `None` / `"auto"`
/// ⇒ `Ok(None)` (auto-detect from `TRAN_AGS`). An unrecognised string is
/// `bad_dict`: an edition names a dictionary, and the facade refuses an
/// unknown one as `BadDictionary` (#1375).
/// The parse is `hostopts` (#923) — one copy per workspace, not per surface.
pub(crate) fn resolve_dict_override(s: Option<&str>) -> Result<Option<DictVersion>, Refusal> {
    laterite_ags4_hostopts::edition(s).map_err(|e| Kind::BadDict.with(e.message))
}

/// Build the runtime custom-dictionary overlay (laterite-dev#568) from browser-supplied bytes.
///
/// The wasm sandbox has no filesystem, so — unlike the CLI/Python/Node twins — this
/// has no path arm: a custom dict always arrives as raw bytes (a `Uint8Array` the UI
/// read from a file). `over` forces a base edition (from `dict_version`),
/// `dict_replace` drops the base entirely, and the two cannot both hold (a forced
/// base contradicts a full replacement). `enc` is the caller's already-resolved
/// source encoding — the same one it hands `CheckOptions`.
///
/// Returns `Ok(None)` when no dict was supplied. Every refusal is `bad_dict`,
/// the kind a bad `dict_version` takes.
pub(crate) fn build_custom_dict(
    dict_bytes: Option<&[u8]>,
    dict_replace: bool,
    over: Option<DictVersion>,
    enc: &'static encoding_rs::Encoding,
) -> std::result::Result<Option<overlay::CustomDict>, Refusal> {
    // The ladder is `hostopts` (#923); this surface has no path arm (the wasm
    // sandbox has no filesystem), so `dict_path` is structurally `None` and a
    // custom dict always arrives as bytes under the neutral advisory label.
    laterite_ags4_hostopts::custom_dict(
        None,
        dict_bytes,
        dict_replace,
        over,
        enc,
        laterite_ags4_hostopts::DictFlags {
            source: "dict",
            replace: "dict_replace",
            version: "dict_version",
        },
    )
    .map_err(|e| Kind::BadDict.with(e.message))
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- encoding resolution + transcode (the cp1252/UTF-8 path) ---
    // This is the bug class behind the web app's mojibake guard + the
    // "applying a fix also normalises encoding" promise; it had zero coverage.

    #[test]
    fn resolve_encoding_maps_the_offered_labels() {
        assert_eq!(resolve_encoding(None).unwrap().name(), "UTF-8");
        assert_eq!(resolve_encoding(Some("")).unwrap().name(), "UTF-8");
        assert_eq!(resolve_encoding(Some("utf-8")).unwrap().name(), "UTF-8");
        for label in ["windows-1252", "CP1252", "latin1", "ISO-8859-1"] {
            assert_eq!(
                resolve_encoding(Some(label)).unwrap().name(),
                "windows-1252",
                "{label}"
            );
        }
    }

    /// An unknown label is an ERROR here, as it always was on Python.
    ///
    /// This assertion used to say the opposite — "an unknown label falls back to
    /// UTF-8 (lossy), not an error" — which is how the bug survived: it was not an
    /// oversight, it was *codified*. But the fallback is not lossy, it is silent:
    /// `C3 A9` decodes cleanly as `é` in UTF-8 and `Ã©` in cp1252, so a caller who
    /// typo'd their label got the wrong text and no error at all. `apply_fixes` would
    /// then rewrite the file from that mis-decode.
    #[test]
    fn an_unknown_encoding_label_is_an_error_not_a_fallback() {
        assert!(resolve_encoding(Some("not-a-charset")).is_err());
        assert!(resolve_encoding(Some("cp1252x")).is_err());
        // ...and the label is named, so the caller can see their typo.
        assert!(
            resolve_encoding(Some("cp1252x"))
                .unwrap_err()
                .message
                .contains("cp1252x")
        );
    }

    #[test]
    fn classify_agrees_with_the_producer_but_for_not_found() {
        // The one divergence from the producer, and the facade's own: `NotFound`
        // is `io` (the producer's `kind()` says "not_found", which no surface
        // throws). Every other variant takes the producer's token and exit code.
        let cases = [
            ValidatorError::NotFound("x".into()),
            ValidatorError::Io {
                path: "x".into(),
                source: std::io::Error::other("x"),
            },
            ValidatorError::NotAgs4("x".into()),
            ValidatorError::WorldCheckRequiresSource,
        ];
        for e in &cases {
            let r = classify(e);
            let want = if e.kind() == "not_found" {
                "io"
            } else {
                e.kind()
            };
            assert_eq!(r.kind.token(), want, "{e:?}");
            assert_eq!(i32::from(r.kind.exit_code()), e.exit_code(), "{e:?}");
            assert_eq!(r.message, e.to_string());
        }
    }

    #[test]
    fn resolve_dict_override_accepts_every_bundled_edition() {
        use laterite_ags4_validator::DictVersion;
        for ed in DictVersion::ALL {
            assert!(
                resolve_dict_override(Some(ed.as_str())).is_ok(),
                "bundled edition {} must resolve",
                ed.as_str()
            );
        }
        assert!(resolve_dict_override(Some("auto")).unwrap().is_none());
        assert!(resolve_dict_override(None).unwrap().is_none());
        // A bogus label errors, and the message lists EVERY bundled edition —
        // proving it derives from `DictVersion::ALL`, not a stale hand-list.
        let err = resolve_dict_override(Some("9.9")).unwrap_err();
        assert_eq!(err.kind, Kind::BadDict);
        for ed in DictVersion::ALL {
            assert!(
                err.message.contains(ed.as_str()),
                "message must list {}",
                ed.as_str()
            );
        }
    }

    #[test]
    fn byte_0xe9_is_replacement_under_utf8_but_e_acute_under_cp1252() {
        let data = [b'a', 0xE9, b'b']; // 0xE9 = 'é' in cp1252, invalid UTF-8
        let (utf8, _, had_errors) = resolve_encoding(Some("utf-8")).unwrap().decode(&data);
        assert!(had_errors, "0xE9 is not valid UTF-8");
        assert!(
            utf8.contains('\u{FFFD}'),
            "lossy decode inserts U+FFFD: {utf8:?}"
        );
        let (cp, _, had) = resolve_encoding(Some("windows-1252"))
            .unwrap()
            .decode(&data);
        assert!(!had);
        assert_eq!(cp, "aéb");
    }

    #[test]
    fn build_custom_dict_is_a_no_op_without_bytes() {
        let none = build_custom_dict(None, false, None, encoding_rs::UTF_8).expect("no dict");
        assert!(
            none.is_none(),
            "no bytes means no overlay, not an empty one"
        );
    }

    /// Every browser door that takes `dict_replace` loads it here: asked with
    /// no `dictionary`, it is refused rather than ignored (#1416).
    #[test]
    fn dict_replace_without_bytes_is_refused() {
        let r = build_custom_dict(None, true, None, encoding_rs::UTF_8).expect_err("refused");
        assert_eq!(r.kind, Kind::BadDict);
        assert_eq!(
            r.message,
            "dict_replace needs dict (a full replacement needs a dictionary to replace the \
             edition with)"
        );
    }

    /// Every browser door that takes a `dictionary` loads it here. A byte the
    /// encoding does not decode was read as U+FFFD (#1385): refused now, utf-8
    /// named or not, and read once the encoding that decodes it is named.
    #[test]
    fn a_dictionary_that_is_not_utf8_is_refused_unless_its_encoding_is_named() {
        let dict: &[u8] =
            include_bytes!("../../laterite-ags4-xcheck/cases/inputs/refuse_dict_cp1252.ags");
        let r =
            build_custom_dict(Some(dict), false, None, encoding_rs::UTF_8).expect_err("refused");
        assert_eq!(r.kind, Kind::BadDict);
        assert!(r.message.contains("not valid UTF-8"), "{}", r.message);
        let named = build_custom_dict(Some(dict), false, None, encoding_rs::WINDOWS_1252)
            .expect("windows-1252 decodes 0xB0");
        assert!(named.is_some());
    }
}
