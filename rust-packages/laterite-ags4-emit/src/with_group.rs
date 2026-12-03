//! Replace one group of an AGS4 file and keep every other byte (#1244).
//!
//! The by-hand cleaning path: read a file, change one group as a frame, and
//! get the whole file back. Rebuilding every group through the build door
//! does that, but it rewrites the groups nobody touched (headings move to
//! dictionary order, cells are reformatted) and fills a blank UNIT the file
//! left blank. Here the untouched groups are copied from the source bytes as
//! they are, and only the edited group is written — through the build door's
//! own cell formatting and heading order, against the file's own UNIT and TYPE
//! rows unless the caller asks otherwise.
//!
//! Nothing is judged. The result is a file for the caller to validate, as a
//! file read from disk is.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;

use arrow::datatypes::SchemaRef;
use arrow::record_batch::RecordBatch;
use laterite_ags4_parse::{ParsedFile, ParsedGroup};
use laterite_ags4_validator::{Dictionary, ValidatorError};

use crate::arrow_in::{ArrowGroup, owned_group_from_arrow, resolved_group_from_arrow};
use crate::emit::{EmitStream, OwnedGroup, resolved_meta_parts, unchecked_opts};
use crate::error::EmitError;

/// Where the edited group's UNIT or TYPE row comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Declarations {
    /// The source group's own row, cell for cell, a blank kept blank. A
    /// heading the source group does not have is filled as `Dictionary`
    /// fills a blank: the file declares nothing for it to keep.
    #[default]
    Source,
    /// The source group's own row with each blank filled as a build fills
    /// it: the standard dictionary, else the file's DICT row, else nothing
    /// (`""` for a UNIT, `X` for a TYPE).
    Dictionary,
    /// The named headings take the given value, a blank kept blank; every
    /// other heading is as under `Source`.
    Set(HashMap<String, String>),
}

/// One group's replacement: the code of a group the file has, its rows as
/// Arrow (the field names are the headings), and where its UNIT and TYPE rows
/// come from.
pub struct GroupEdit {
    pub code: String,
    pub schema: SchemaRef,
    pub batches: Vec<RecordBatch>,
    pub units: Declarations,
    pub types: Declarations,
}

/// Why [`with_group`] refused.
#[derive(Debug)]
#[non_exhaustive]
pub enum WithGroupError {
    /// The source could not be read as AGS4 in its encoding.
    Source(String),
    /// The file has no group by this code. Adding one is not an edit: where
    /// it would go, and under which parent, are decisions this does not make.
    NoSuchGroup(String),
    /// A `Set` names a heading the edited group does not have. `row` is
    /// `"units"` or `"types"`.
    UnknownHeading { row: &'static str, heading: String },
    /// A value of the edited group has no representation in the file's
    /// encoding, so the group cannot be written into it.
    Unencodable { encoding: &'static str },
    /// Writing the edited group failed: a value holding a line break, which
    /// AGS4 cannot carry in a field.
    Emit(EmitError),
}

impl fmt::Display for WithGroupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WithGroupError::Source(m) => write!(f, "with_group: cannot read the source: {m}"),
            WithGroupError::NoSuchGroup(code) => write!(
                f,
                "with_group: the file has no group {code:?}; with_group replaces a group \
                 the file has and does not add one"
            ),
            WithGroupError::UnknownHeading { row, heading } => write!(
                f,
                "with_group {row}=: the edited group has no heading {heading:?}"
            ),
            WithGroupError::Unencodable { encoding } => write!(
                f,
                "with_group: a value in the edited group cannot be written in the file's \
                 encoding ({encoding})"
            ),
            WithGroupError::Emit(e) => write!(f, "with_group: {e}"),
        }
    }
}

impl std::error::Error for WithGroupError {}

impl From<EmitError> for WithGroupError {
    fn from(e: EmitError) -> Self {
        WithGroupError::Emit(e)
    }
}

/// `source` with group `edit.code` replaced by `edit`'s rows, in `source`'s
/// own encoding.
///
/// - **Every other group** is copied from `source` byte for byte, along with
///   whatever precedes the first group (a BOM included) and the blank lines
///   after each group.
/// - **The edited group** is written as a build writes it: the edition's
///   standard headings in dictionary order, then the headings the file's DICT
///   declares for it in DICT order, each cell formatted to its TYPE. Its UNIT
///   and TYPE rows are the file's own unless `edit.units` / `edit.types` say
///   otherwise ([`Declarations`]). Its lines end CRLF, as AGS4 requires; the
///   blank lines after it are the source's.
/// - A group declared more than once is replaced where it is first declared,
///   and its later declarations go: a read gathers every declaration's rows
///   under the first, so they are all in `edit`.
///
/// The edition is the one `source`'s `TRAN_AGS` names, resolved as
/// validation resolves it. Editing the DICT reorders nothing else: every
/// other group is copied, not written.
///
/// # Errors
///
/// [`WithGroupError`]; nothing is returned in part.
pub fn with_group(
    source: &[u8],
    encoding: &'static encoding_rs::Encoding,
    edit: GroupEdit,
) -> Result<Vec<u8>, WithGroupError> {
    if !encoding.is_ascii_compatible() {
        // The splice works in the source's bytes; an encoding whose GROUP
        // records are not ASCII bytes has no offsets this could cut at.
        return Err(WithGroupError::Source(format!(
            "{} is not an encoding an AGS4 file is read in",
            encoding.name()
        )));
    }
    let parsed = laterite_ags4_parse::parse_bytes_lossless(source, encoding)
        .map_err(|e| WithGroupError::Source(ValidatorError::from(e).to_string()))?;
    let Some(old) = parsed.groups.get(&edit.code) else {
        return Err(WithGroupError::NoSuchGroup(edit.code));
    };
    let section = edited_section(&parsed, old, &edit)?;
    let section = section.strip_suffix(b"\r\n").unwrap_or(&section);
    let encoded: Cow<'_, [u8]> = if encoding == encoding_rs::UTF_8 {
        Cow::Borrowed(section)
    } else {
        // The emitter writes UTF-8; the file is not.
        let text = std::str::from_utf8(section).map_err(|e| {
            WithGroupError::Emit(EmitError::Write(format!("emitted group is not UTF-8: {e}")))
        })?;
        let (bytes, _, unmappable) = encoding.encode(text);
        if unmappable {
            return Err(WithGroupError::Unencodable {
                encoding: encoding.name(),
            });
        }
        Cow::Owned(bytes.into_owned())
    };
    Ok(splice(source, &parsed, &edit.code, &encoded))
}

impl GroupEdit {
    /// The rows as an [`ArrowGroup`] with no overrides: the batches are
    /// refcounted, so this copies no cells.
    fn clone_shallow(&self) -> ArrowGroup {
        ArrowGroup {
            code: self.code.clone(),
            schema: self.schema.clone(),
            batches: self.batches.clone(),
            units: None,
            types: None,
        }
    }
}

/// The edited group's section as the emitter writes it, CRLF-terminated.
fn edited_section(
    parsed: &ParsedFile,
    old: &ParsedGroup,
    edit: &GroupEdit,
) -> Result<Vec<u8>, WithGroupError> {
    let tran_ags = laterite_ags4_validator::tran_ags_of(parsed);
    let edition = laterite_ags4_validator::resolve_dict_version(None, tran_ags.as_deref())
        .map_or(laterite_ags4_validator::dict::FALLBACK, |(v, _)| v);
    let dict = Dictionary::bundled(edition);
    let opts = unchecked_opts(edition);
    let mut stream = EmitStream::new(&opts, &dict);
    // Every UNIT and TYPE cell is decided below, a blank one included.
    stream.keep_blank_types();
    // The DICT that places the group's user-defined headings: the edited one
    // when the DICT is the group edited, else the file's.
    if edit.code == "DICT" {
        stream.look_ahead(&owned_group_from_arrow(edit.clone_shallow(), &dict, None));
    } else if let Some(file_dict) = parsed.groups.get("DICT") {
        stream.look_ahead(&group_as_written(file_dict));
    }

    let headings: Vec<String> = edit
        .schema
        .fields()
        .iter()
        .map(|f| f.name().clone())
        .collect();
    let in_source = |row: &[String]| -> Vec<Option<String>> {
        headings
            .iter()
            .map(|h| {
                let i = old.headings.iter().position(|o| o == h)?;
                // A UNIT or TYPE row shorter than its headings declares
                // nothing for the headings past its end.
                Some(row.get(i).cloned().unwrap_or_default())
            })
            .collect()
    };
    let (src_units, src_types) = (in_source(&old.units), in_source(&old.types));
    let given = |v: &[Option<String>]| -> Vec<String> {
        v.iter().map(|o| o.clone().unwrap_or_default()).collect()
    };
    // What a build writes when handed the file's own rows: each blank filled.
    let (filled_units, filled_types) = resolved_meta_parts(
        &edit.code,
        &headings,
        Some(&given(&src_units)),
        Some(&given(&src_types)),
        &dict,
        stream.declared(),
        false,
    );
    let units = choose(&edit.units, "units", &headings, &src_units, filled_units)?;
    let types = choose(&edit.types, "types", &headings, &src_types, filled_types)?;
    let group = resolved_group_from_arrow(
        edit.code.clone(),
        headings,
        units,
        types,
        &edit.schema,
        &edit.batches,
    );
    stream.push(group)?;
    Ok(stream.finish_unchecked()?)
}

/// One row of the edited group under `choice`. `source` is the file's own
/// cell per heading (`None` where the source group lacks the heading);
/// `filled` is that row with every blank filled.
fn choose(
    choice: &Declarations,
    row: &'static str,
    headings: &[String],
    source: &[Option<String>],
    filled: Vec<String>,
) -> Result<Vec<String>, WithGroupError> {
    if let Declarations::Set(map) = choice {
        let mut unknown: Vec<&String> = map.keys().filter(|h| !headings.contains(h)).collect();
        unknown.sort();
        if let Some(heading) = unknown.first() {
            return Err(WithGroupError::UnknownHeading {
                row,
                heading: (*heading).clone(),
            });
        }
    }
    Ok(headings
        .iter()
        .zip(source)
        .zip(filled)
        .map(|((h, src), fill)| match choice {
            Declarations::Dictionary => fill,
            Declarations::Source => src.clone().unwrap_or(fill),
            Declarations::Set(map) => map.get(h).or(src.as_ref()).cloned().unwrap_or(fill),
        })
        .collect())
}

/// A parsed group's cells as strings — the shape the DICT look-ahead reads.
fn group_as_written(g: &ParsedGroup) -> OwnedGroup {
    let width = g.headings.len();
    OwnedGroup {
        code: g.code.clone(),
        headings: g.headings.clone(),
        units: g.units.clone(),
        types: g.types.clone(),
        rows: (0..g.rows.len())
            .map(|r| {
                (0..width)
                    .map(|c| g.cell(c, r).unwrap_or_default().to_string())
                    .collect()
            })
            .collect(),
    }
}

/// `source` with `code`'s first section's records swapped for `section` and
/// its later sections dropped. A section runs from its GROUP record to the
/// next one; the line breaks that end it (the blank line before the next
/// group, or the file's last line ending) are kept.
fn splice(source: &[u8], parsed: &ParsedFile, code: &str, section: &[u8]) -> Vec<u8> {
    // The first record's offset is 0 when the file opens with a BOM: the BOM
    // belongs before the first group, not to it.
    let floor = if parsed.has_bom { 3 } else { 0 };
    let starts: Vec<usize> = parsed
        .group_records
        .iter()
        .map(|r| usize::try_from(r.byte_offset).map_or(source.len(), |o| o.max(floor)))
        .collect();
    let mut out = Vec::with_capacity(source.len() + section.len());
    out.extend_from_slice(&source[..starts.first().copied().unwrap_or(source.len())]);
    let mut placed = false;
    for (i, rec) in parsed.group_records.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(source.len());
        let bytes = &source[starts[i]..end];
        if rec.code != code {
            out.extend_from_slice(bytes);
            continue;
        }
        if placed {
            continue;
        }
        let breaks = bytes
            .iter()
            .rev()
            .take_while(|b| matches!(b, b'\r' | b'\n'))
            .count();
        out.extend_from_slice(section);
        out.extend_from_slice(&bytes[bytes.len() - breaks..]);
        placed = true;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::{ArrayRef, Float64Array, StringArray};
    use arrow::datatypes::{DataType, Field, Schema};
    use std::sync::Arc;

    const SOURCE: &str = "\"GROUP\",\"PROJ\"\r\n\
        \"HEADING\",\"PROJ_ID\"\r\n\
        \"UNIT\",\"\"\r\n\
        \"TYPE\",\"ID\"\r\n\
        \"DATA\",\"P1\"\r\n\
        \r\n\
        \"GROUP\",\"ISPT\"\r\n\
        \"HEADING\",\"LOCA_ID\",\"ISPT_TOP\",\"ISPT_NPEN\"\r\n\
        \"UNIT\",\"\",\"m\",\"\"\r\n\
        \"TYPE\",\"ID\",\"2DP\",\"0DP\"\r\n\
        \"DATA\",\"BH01\",\"1.50\",\"300\"\r\n\
        \r\n\
        \"GROUP\",\"LOCA\"\r\n\
        \"HEADING\",\"LOCA_ID\",\"LOCA_GL\",\"LOCA_TYPE\"\r\n\
        \"UNIT\",\"\",\"m\",\"\"\r\n\
        \"TYPE\",\"ID\",\"1DP\",\"PA\"\r\n\
        \"DATA\",\"BH01\",\"23.7\",\"CP\"\r\n";

    /// LOCA's three columns as `(heading, values)`, in the order given.
    fn loca(cols: &[(&str, ArrayRef)]) -> GroupEdit {
        let schema = Arc::new(Schema::new(
            cols.iter()
                .map(|(h, a)| Field::new(*h, a.data_type().clone(), true))
                .collect::<Vec<_>>(),
        ));
        let batch = RecordBatch::try_new(
            schema.clone(),
            cols.iter().map(|(_, a)| a.clone()).collect(),
        )
        .expect("batch");
        GroupEdit {
            code: "LOCA".into(),
            schema,
            batches: vec![batch],
            units: Declarations::Source,
            types: Declarations::Source,
        }
    }

    fn strings(v: &[&str]) -> ArrayRef {
        Arc::new(StringArray::from(v.to_vec()))
    }

    fn standard_loca() -> GroupEdit {
        loca(&[
            ("LOCA_ID", strings(&["BH01"])),
            ("LOCA_GL", Arc::new(Float64Array::from(vec![24.1]))),
            ("LOCA_TYPE", strings(&["RC"])),
        ])
    }

    fn run(edit: GroupEdit) -> String {
        String::from_utf8(with_group(SOURCE.as_bytes(), encoding_rs::UTF_8, edit).unwrap()).unwrap()
    }

    #[test]
    fn the_untouched_groups_are_the_source_bytes() {
        let out = run(standard_loca());
        let cut = SOURCE.find("\"GROUP\",\"LOCA\"").unwrap();
        assert_eq!(&out[..cut], &SOURCE[..cut]);
    }

    #[test]
    fn the_edited_group_is_written_in_dictionary_order_against_its_own_rows() {
        let out = run(standard_loca());
        let loca = &out[out.find("\"GROUP\",\"LOCA\"").unwrap()..];
        assert_eq!(
            loca,
            "\"GROUP\",\"LOCA\"\r\n\
             \"HEADING\",\"LOCA_ID\",\"LOCA_TYPE\",\"LOCA_GL\"\r\n\
             \"UNIT\",\"\",\"\",\"m\"\r\n\
             \"TYPE\",\"ID\",\"PA\",\"1DP\"\r\n\
             \"DATA\",\"BH01\",\"RC\",\"24.1\"\r\n"
        );
    }

    /// `ISPT_NPEN`'s blank UNIT is the case the build door fills with `mm`.
    fn ispt(units: Declarations) -> String {
        let schema = Arc::new(Schema::new(vec![
            Field::new("LOCA_ID", DataType::Utf8, true),
            Field::new("ISPT_TOP", DataType::Float64, true),
            Field::new("ISPT_NPEN", DataType::Float64, true),
        ]));
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                strings(&["BH01"]),
                Arc::new(Float64Array::from(vec![1.5])),
                Arc::new(Float64Array::from(vec![300.0])),
            ],
        )
        .unwrap();
        let out = run(GroupEdit {
            code: "ISPT".into(),
            schema,
            batches: vec![batch],
            units,
            types: Declarations::Source,
        });
        let at = out.find("\"GROUP\",\"ISPT\"").unwrap();
        out[at..].lines().nth(2).unwrap().to_string()
    }

    #[test]
    fn a_blank_unit_stays_blank_unless_asked() {
        assert_eq!(ispt(Declarations::Source), "\"UNIT\",\"\",\"m\",\"\"");
        assert_eq!(ispt(Declarations::Dictionary), "\"UNIT\",\"\",\"m\",\"mm\"");
        let by_hand = Declarations::Set(HashMap::from([("ISPT_NPEN".into(), "blows".into())]));
        assert_eq!(ispt(by_hand), "\"UNIT\",\"\",\"m\",\"blows\"");
    }

    #[test]
    fn a_group_the_file_lacks_is_refused() {
        let mut edit = standard_loca();
        edit.code = "SAMP".into();
        let err = with_group(SOURCE.as_bytes(), encoding_rs::UTF_8, edit).unwrap_err();
        assert!(
            matches!(err, WithGroupError::NoSuchGroup(ref c) if c == "SAMP"),
            "{err}"
        );
    }

    #[test]
    fn a_setting_for_a_heading_the_group_lacks_is_refused() {
        let mut edit = standard_loca();
        edit.types = Declarations::Set(HashMap::from([("LOCA_NOPE".into(), "X".into())]));
        let err = with_group(SOURCE.as_bytes(), encoding_rs::UTF_8, edit).unwrap_err();
        assert!(
            matches!(err, WithGroupError::UnknownHeading { row: "types", ref heading } if heading == "LOCA_NOPE"),
            "{err}"
        );
    }

    #[test]
    fn a_new_column_is_filled_and_a_dropped_one_is_gone() {
        let out = run(loca(&[
            ("LOCA_ID", strings(&["BH01"])),
            ("LOCA_NATE", Arc::new(Float64Array::from(vec![451_105.8]))),
        ]));
        let loca = &out[out.find("\"GROUP\",\"LOCA\"").unwrap()..];
        assert!(
            loca.contains("\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\"\r\n"),
            "{loca}"
        );
        // LOCA_NATE is new: the dictionary's 2DP, its value padded to match.
        assert!(loca.contains("\"TYPE\",\"ID\",\"2DP\"\r\n"), "{loca}");
        assert!(loca.contains("\"DATA\",\"BH01\",\"451105.80\""), "{loca}");
    }

    #[test]
    fn a_bom_and_a_legacy_encoding_survive() {
        // PROJ_ID holds a byte cp1252 reads as e-acute; the edited LOCA writes
        // one too, and both must come back as the single cp1252 byte.
        let text = SOURCE.replace("\"P1\"", "\"P\u{e9}\"");
        let cp1252 = encoding_rs::WINDOWS_1252.encode(&text);
        let mut source = vec![0xEF, 0xBB, 0xBF];
        source.extend_from_slice(&cp1252.0);
        let edit = loca(&[
            ("LOCA_ID", strings(&["B\u{e9}"])),
            ("LOCA_GL", Arc::new(Float64Array::from(vec![24.1]))),
            ("LOCA_TYPE", strings(&["RC"])),
        ]);
        let out = with_group(&source, encoding_rs::WINDOWS_1252, edit).unwrap();
        let cut = source
            .windows(14)
            .position(|w| w == b"\"GROUP\",\"LOCA\"")
            .unwrap();
        assert_eq!(&out[..cut], &source[..cut]);
        assert!(out.windows(5).any(|w| w == b"\"B\xE9\","));
    }

    #[test]
    fn a_value_the_encoding_cannot_hold_is_refused() {
        let edit = loca(&[
            ("LOCA_ID", strings(&["BH\u{4e00}"])),
            ("LOCA_GL", Arc::new(Float64Array::from(vec![24.1]))),
            ("LOCA_TYPE", strings(&["RC"])),
        ]);
        let err = with_group(SOURCE.as_bytes(), encoding_rs::WINDOWS_1252, edit).unwrap_err();
        assert!(matches!(err, WithGroupError::Unencodable { .. }), "{err}");
    }

    #[test]
    fn a_redeclared_group_is_replaced_once() {
        let twice = format!(
            "{SOURCE}\r\n\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_GL\",\"LOCA_TYPE\"\r\n\
             \"UNIT\",\"\",\"m\",\"\"\r\n\"TYPE\",\"ID\",\"1DP\",\"PA\"\r\n\"DATA\",\"BH02\",\"1.0\",\"CP\"\r\n"
        );
        let out = String::from_utf8(
            with_group(twice.as_bytes(), encoding_rs::UTF_8, standard_loca()).unwrap(),
        )
        .unwrap();
        assert_eq!(out.matches("\"GROUP\",\"LOCA\"").count(), 1, "{out}");
        assert!(!out.contains("BH02"), "{out}");
    }
}
