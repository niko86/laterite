//! napi wrappers over `laterite_ags4_types` — the AGS4 type system, the Node analog of
//! laterite-py's `ags_types_fns`. The parsing *logic* stays native (one shared
//! engine across hosts); only the data-holder layers (registry, typed-graph) are
//! TS-generated. napi camelCases: `canonical_type` → `canonicalType`, etc.

use napi_derive::napi;

/// AGS spec type code → canonical category label (`"string"`, `"integer"`,
/// `"decimal"`, `"datetime"`, `"date"`, `"time"`, `"bool"`, `"enum"`), or `null`
/// for unknown codes (the TS wrapper re-raises as an error).
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn canonical_type(ags_type: String) -> Option<String> {
    laterite_ags4_types::canonical_type(&ags_type).map(|c| c.as_str().to_string())
}

/// Presentation hint for a numeric AGS type: `"2DP"` → `"%.2f"`, `"3SF"` →
/// `"%.3g"`, `"1SCI"` → `"%.1e"`; `null` for non-numeric / unknown codes.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn display_hint(ags_type: String) -> Option<String> {
    laterite_ags4_types::display_hint(&ags_type)
}

/// Parse an AGS4-shaped raw string into its canonical value — the same engine
/// the read path uses. Permissive: empty / unparseable → `null`. Returns native
/// JS: integer/decimal → number, bool → boolean, string/enum → string,
/// **datetime/date/time → the canonical string** (`"YYYY-MM-DD HH:MM:SS"` /
/// `"YYYY-MM-DD"` / `"HH:MM:SS"`), unknown code → the trimmed input.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn parse_value(raw: Option<String>, ags_type: String) -> serde_json::Value {
    laterite_ags4_types::parse_value(raw.as_deref(), &ags_type)
}

/// The value a `DT` cell `s` under UNIT `unit` holds once typed, in
/// microseconds: since midnight under a time-of-day UNIT, else since the epoch.
/// `null` where it types as null. A `bigint`, as the engine's `BIGINT` is: a
/// date late enough is more microseconds than a JS number holds exactly.
/// `at()` reads a requested date or time through this, the one reading of a
/// `DT` cell (#1314).
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn dt_micros_for_unit(s: String, unit: String) -> Option<napi::bindgen_prelude::BigInt> {
    laterite_ags4_types::dt_micros_for_unit(&s, &unit).map(napi::bindgen_prelude::BigInt::from)
}

/// The field type each typed-class generator gives one AGS type, from the
/// types leaf's one table (#1443). `tools/generate-typed-graph.mjs` reads the
/// `typescript` column; the other three are the Rust and Python generators'.
#[napi(object)]
pub struct FieldType {
    pub rust: String,
    pub pyo3: String,
    pub python: String,
    pub typescript: String,
}

/// [`FieldType`] for `ags_type`; a code the type system does not know is text.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn field_type(ags_type: String) -> FieldType {
    let t = laterite_ags4_types::field_type(&ags_type);
    FieldType {
        rust: t.rust.into(),
        pyo3: t.pyo3.into(),
        python: t.python.into(),
        typescript: t.typescript.into(),
    }
}

// These `#[napi]` fns live in a private module, so in a `cargo test` build —
// where the napi registration glue that references them isn't emitted — the
// dead_code lint flags them. Exercising them here both clears that noise and
// pins the napi-layer behaviour (the parsing logic itself is covered in
// laterite-ags4-types; this guards the Node binding).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_type_known_and_unknown() {
        assert_eq!(
            canonical_type("2DP".to_string()).as_deref(),
            Some("decimal")
        );
        assert_eq!(canonical_type("YN".to_string()).as_deref(), Some("bool"));
        assert!(canonical_type("NOT_A_TYPE".to_string()).is_none());
    }

    #[test]
    fn display_hint_numeric_only() {
        assert_eq!(display_hint("2DP".to_string()).as_deref(), Some("%.2f"));
        assert!(display_hint("X".to_string()).is_none());
    }

    #[test]
    fn parse_value_typed_and_permissive() {
        // decimal → number
        assert_eq!(
            parse_value(Some("12.50".to_string()), "2DP".to_string()).as_f64(),
            Some(12.5)
        );
        // empty / None → null (permissive)
        assert!(parse_value(Some(String::new()), "2DP".to_string()).is_null());
        assert!(parse_value(None, "2DP".to_string()).is_null());
    }

    #[test]
    fn field_type_is_the_leaf_table_row() {
        // A record link is text in every generator's column (#1443).
        let rl = field_type("RL".to_string());
        assert_eq!(
            (rl.rust, rl.pyo3, rl.python, rl.typescript),
            (
                "String".into(),
                "String".into(),
                "str".into(),
                "string".into()
            )
        );
        assert_eq!(field_type("DT".to_string()).typescript, "Date");
    }

    #[test]
    fn dt_micros_for_unit_reads_as_the_typed_column() {
        let micros = |s: &str, unit: &str| {
            dt_micros_for_unit(s.to_string(), unit.to_string()).map(|b| b.get_i64().0)
        };
        assert_eq!(micros("10:30", "hh:mm"), Some(37_800_000_000));
        assert_eq!(micros("1970-01-02", "yyyy-mm-dd"), Some(86_400_000_000));
        assert!(micros("not a date", "yyyy-mm-dd").is_none());
    }
}
