//! The typed read: an AGS4 file as one struct per group, rooted at its PROJ,
//! with LBSG, PREM and STND as [`Roots`] beside it (`typed` feature, #1443).
//!
//! The tree, its linkage and the [`DropReport`] are the engine's typed read,
//! which Python's `read_typed` and Node's `readTyped` build their classes from
//! too, so the three cannot disagree about which row is whose child. Cells are
//! cast by the heading's **dictionary** type, not the file's TYPE row;
//! [`read`](super::read) follows the TYPE row instead.

use std::path::{Path, PathBuf};

use laterite_ags4_core::typed_read::{self as engine, TypedCell};

use super::{bad_encoding, duplicate_heading_error, validator_kind};
use crate::{Error, ErrorKind};

include!(concat!(env!("OUT_DIR"), "/typed_groups.rs"));

fn text(c: Option<TypedCell>) -> Option<String> {
    match c? {
        TypedCell::Text(s) | TypedCell::Datetime(s) => Some(s),
        _ => None,
    }
}

fn integer(c: Option<TypedCell>) -> Option<i64> {
    match c? {
        TypedCell::Integer(i) => Some(i),
        _ => None,
    }
}

fn decimal(c: Option<TypedCell>) -> Option<f64> {
    match c? {
        TypedCell::Decimal(f) => Some(f),
        _ => None,
    }
}

fn boolean(c: Option<TypedCell>) -> Option<bool> {
    match c? {
        TypedCell::Bool(b) => Some(b),
        _ => None,
    }
}

/// What every group struct, and [`CustomRow`], offers for reading it without
/// naming its type: a generic walk of the graph.
pub trait TypedGroup: std::fmt::Debug {
    /// The group's code, as the file names it.
    fn code(&self) -> &str;
    /// Each heading the group types, in dictionary order (file order for a
    /// [`CustomRow`]), with its cell.
    fn cells(&self) -> Vec<(&str, Option<TypedValue>)>;
    /// The rows under this one: each child group's list in turn, by code,
    /// and for a LOCA row its [`Loca::custom`] rows last.
    fn children(&self) -> Vec<&dyn TypedGroup>;
}

impl TypedGroup for CustomRow {
    fn code(&self) -> &str {
        &self.code
    }

    fn cells(&self) -> Vec<(&str, Option<TypedValue>)> {
        self.cells
            .iter()
            .map(|(h, v)| (h.as_str(), v.clone()))
            .collect()
    }

    fn children(&self) -> Vec<&dyn TypedGroup> {
        Vec::new()
    }
}

/// One cell, as [`TypedGroup::cells`] gives it: for a [`CustomRow`], typed by
/// the file's TYPE row.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum TypedValue {
    Text(String),
    Integer(i64),
    Decimal(f64),
    Bool(bool),
    /// A `DT` cell, as `YYYY-MM-DDTHH:MM:SS`, with a fraction of a second only
    /// when it has one.
    Datetime(String),
}

/// A row of a group the dictionary does not know. It has no struct, so its
/// cells come by heading, each typed by the file's TYPE row; it hangs off
/// LOCA, under [`Loca::custom`].
#[derive(Debug, Clone, PartialEq)]
pub struct CustomRow {
    code: String,
    cells: Vec<(String, Option<TypedValue>)>,
}

impl CustomRow {
    /// The group's code.
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }

    /// Each heading, in file order, with its cell: `None` where the file has
    /// no value or the value does not read as the heading's type.
    #[must_use]
    pub fn cells(&self) -> &[(String, Option<TypedValue>)] {
        &self.cells
    }

    /// The cell under `heading`, or `None` as [`CustomRow::cells`] has it, or
    /// where the group has no such heading.
    #[must_use]
    pub fn get(&self, heading: &str) -> Option<&TypedValue> {
        self.cells
            .iter()
            .find(|(h, _)| h == heading)
            .and_then(|(_, v)| v.as_ref())
    }
}

/// A cell whose text does not read as its heading's type, so is `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NulledCell {
    line: u32,
    heading: String,
    value: String,
}

impl NulledCell {
    /// The file line of its row.
    #[must_use]
    pub fn line(&self) -> u32 {
        self.line
    }
    #[must_use]
    pub fn heading(&self) -> &str {
        &self.heading
    }
    /// The text the file holds.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

/// A row identical, in every heading the group types, to an earlier one,
/// so merged into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergedRow {
    line: u32,
    into: u32,
}

impl MergedRow {
    /// The file line of the merged row.
    #[must_use]
    pub fn line(&self) -> u32 {
        self.line
    }
    /// The file line of the row it was merged into.
    #[must_use]
    pub fn into(&self) -> u32 {
        self.into
    }
}

/// What the typed view of one group leaves out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupDrops {
    code: String,
    headings_not_in_dictionary: Vec<String>,
    nulled_cells: Vec<NulledCell>,
    merged_rows: Vec<MergedRow>,
    orphans: Vec<u32>,
}

impl GroupDrops {
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }
    /// File headings the dictionary does not give the group, in file order.
    /// Their cells are not read.
    #[must_use]
    pub fn headings_not_in_dictionary(&self) -> &[String] {
        &self.headings_not_in_dictionary
    }
    #[must_use]
    pub fn nulled_cells(&self) -> &[NulledCell] {
        &self.nulled_cells
    }
    #[must_use]
    pub fn merged_rows(&self) -> &[MergedRow] {
        &self.merged_rows
    }
    /// The file lines of rows whose declared parent could not be found. The
    /// struct graph cannot reach them. Never the rows of a group the
    /// dictionary gives no parent.
    #[must_use]
    pub fn orphans(&self) -> &[u32] {
        &self.orphans
    }
}

/// What the typed view leaves out, per group, in file order. A group that
/// loses nothing is not listed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DropReport {
    groups: Vec<GroupDrops>,
}

impl DropReport {
    #[must_use]
    pub fn groups(&self) -> &[GroupDrops] {
        &self.groups
    }
    /// The entry for `code`, or `None` where that group loses nothing.
    #[must_use]
    pub fn group(&self, code: &str) -> Option<&GroupDrops> {
        self.groups.iter().find(|g| g.code == code)
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
}

/// The roots of the typed graph beside the PROJ row: the rows of every group
/// the dictionary gives no parent, other than PROJ and the groups that
/// describe the file (TRAN, UNIT, TYPE, ABBR, DICT, FILE), each with its
/// children. A list is empty when the file holds no such group.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Roots {
    pub lbsg: Vec<Lbsg>,
    pub prem: Vec<Prem>,
    pub stnd: Vec<Stnd>,
}

/// A typed read: the [`Proj`] graph, the other roots, and what the typed
/// view leaves out.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedRead {
    root: Proj,
    roots: Roots,
    report: DropReport,
}

impl TypedRead {
    /// The roots beside the PROJ row: LBSG, PREM and STND, each with its
    /// children.
    #[must_use]
    pub fn roots(&self) -> &Roots {
        &self.roots
    }
    /// The file's PROJ row, every group under its parent.
    #[must_use]
    pub fn root(&self) -> &Proj {
        &self.root
    }
    /// The root, owned.
    #[must_use]
    pub fn into_root(self) -> Proj {
        self.root
    }
    /// What the typed view left out.
    #[must_use]
    pub fn report(&self) -> &DropReport {
        &self.report
    }
}

enum Source {
    Path(PathBuf),
    Bytes(Vec<u8>),
    Text(String),
}

/// A pending typed read. Configure it, then [`ReadTyped::run`].
pub struct ReadTyped {
    source: Source,
    encoding: Option<String>,
    truncate_excess_fields: bool,
}

/// Read an AGS4 file from disk as typed structs.
pub fn read_typed(path: impl AsRef<Path>) -> ReadTyped {
    ReadTyped::new(Source::Path(path.as_ref().to_path_buf()))
}

/// [`read_typed`] from bytes already in memory.
pub fn read_typed_bytes(bytes: impl Into<Vec<u8>>) -> ReadTyped {
    ReadTyped::new(Source::Bytes(bytes.into()))
}

/// [`read_typed`] from text already decoded. [`ReadTyped::encoding`] does not
/// apply to it.
pub fn read_typed_str(text: impl Into<String>) -> ReadTyped {
    ReadTyped::new(Source::Text(text.into()))
}

impl ReadTyped {
    fn new(source: Source) -> ReadTyped {
        ReadTyped {
            source,
            encoding: None,
            truncate_excess_fields: false,
        }
    }

    /// Decode a path or bytes with this WHATWG encoding label instead of
    /// UTF-8. A byte it does not decode refuses the read, as
    /// [`Read::encoding`](super::Read::encoding) does.
    #[must_use]
    pub fn encoding(mut self, label: impl Into<String>) -> ReadTyped {
        self.encoding = Some(label.into());
        self
    }

    /// Read a DATA row with more fields than its group has headings without
    /// the extra values, instead of refusing the file, as
    /// [`Read::truncate_excess_fields`](super::Read::truncate_excess_fields)
    /// does.
    #[must_use]
    pub fn truncate_excess_fields(mut self, yes: bool) -> ReadTyped {
        self.truncate_excess_fields = yes;
        self
    }

    /// Do it.
    ///
    /// # Errors
    /// [`ErrorKind::Io`] for a path that cannot be read;
    /// [`ErrorKind::NotAgs4`] for input that is not AGS4 or holds a byte the
    /// encoding does not decode; [`ErrorKind::UnsupportedEdition`] for AGS3;
    /// [`ErrorKind::InvalidArgument`] for an encoding label nothing
    /// recognises; [`ErrorKind::Other`] for a HEADING row that names a heading
    /// twice, or a DATA row wider than its headings without truncation, as
    /// [`read`](super::read) refuses both; [`ErrorKind::NoProj`] for a file
    /// with no PROJ row.
    pub fn run(self) -> Result<TypedRead, Error> {
        let parsed = match &self.source {
            Source::Text(t) => laterite_ags4_parse::parse_str(t),
            source => {
                let raw = match source {
                    Source::Path(p) => std::fs::read(p).map_err(|e| {
                        Error::with_source(ErrorKind::Io, format!("cannot read {}", p.display()), e)
                    })?,
                    Source::Bytes(b) => b.clone(),
                    Source::Text(_) => unreachable!("matched above"),
                };
                let label = self.encoding.as_deref().unwrap_or("utf-8");
                let enc = laterite_ags4_parse::resolve_encoding(Some(label))
                    .ok_or_else(|| bad_encoding(label))?;
                laterite_ags4_parse::parse_bytes_lossless(&raw, enc)
            }
        }
        .map_err(|e| {
            let e = laterite_ags4_validator::ValidatorError::from(e);
            // A byte the encoding does not decode is not AGS4 to read, as
            // `read` refuses it (#1377).
            let kind = match e.kind() {
                "not_utf8" => ErrorKind::NotAgs4,
                token => validator_kind(token),
            };
            Error::with_source(kind, "cannot read as AGS4", e)
        })?;

        let tree =
            engine::read_typed(&parsed, self.truncate_excess_fields).map_err(|e| match e {
                engine::TypedReadError::RepeatedHeading { group, heading } => {
                    duplicate_heading_error(&group, &heading)
                }
                engine::TypedReadError::ExcessFields {
                    group,
                    line,
                    found,
                    declared,
                } => Error::with_source(
                    ErrorKind::Other,
                    "cannot read as AGS4",
                    laterite_ags4_parse::excess_fields_refusal(
                        &group,
                        line,
                        found,
                        declared,
                        "truncate_excess_fields(true)",
                    ),
                ),
                engine::TypedReadError::NoProj => Error::new(ErrorKind::NoProj, e.to_string()),
            })?;
        Ok(build(tree))
    }
}

/// The struct graph from the engine's tree: children before parents, so each
/// row is whole, with its own children, when it is pushed onto its parent.
/// A row with no parent, other than the root and the other roots, is left
/// out, as it is on every surface.
fn build(tree: engine::TypedTree) -> TypedRead {
    let root_groups: Vec<usize> = tree.roots.iter().map(|&(_, i)| i).collect();
    let mut roots = Roots::default();
    let report = DropReport {
        groups: tree
            .report
            .groups
            .into_iter()
            .map(|g| GroupDrops {
                code: g.code,
                headings_not_in_dictionary: g.headings_not_in_dictionary,
                nulled_cells: g
                    .nulled_cells
                    .into_iter()
                    .map(|c| NulledCell {
                        line: c.line,
                        heading: c.heading,
                        value: c.value,
                    })
                    .collect(),
                merged_rows: g
                    .merged_rows
                    .into_iter()
                    .map(|m| MergedRow {
                        line: m.line,
                        into: m.into,
                    })
                    .collect(),
                orphans: g.orphans,
            })
            .collect(),
    };

    // Per group, per row, the children waiting for it, in row order.
    let mut waiting: Vec<Vec<Vec<AnyGroup>>> = tree
        .groups
        .iter()
        .map(|g| (0..g.rows.len()).map(|_| Vec::new()).collect())
        .collect();
    let mut root = None;
    for (gi, group) in tree.groups.into_iter().enumerate().rev() {
        let headings: Vec<String> = group.headings.into_iter().map(|h| h.name).collect();
        for (ri, row) in group.rows.into_iter().enumerate() {
            let built = if group.custom {
                Some(AnyGroup::Custom(CustomRow {
                    code: group.code.clone(),
                    cells: headings
                        .iter()
                        .cloned()
                        .zip(row.cells.into_iter().map(|c| match c {
                            TypedCell::Null => None,
                            TypedCell::Text(s) => Some(TypedValue::Text(s)),
                            TypedCell::Integer(i) => Some(TypedValue::Integer(i)),
                            TypedCell::Decimal(f) => Some(TypedValue::Decimal(f)),
                            TypedCell::Bool(b) => Some(TypedValue::Bool(b)),
                            TypedCell::Datetime(s) => Some(TypedValue::Datetime(s)),
                        }))
                        .collect(),
                }))
            } else {
                AnyGroup::build(&group.code, row.cells)
            };
            let Some(mut built) = built else { continue };
            for child in std::mem::take(&mut waiting[gi][ri]) {
                built.attach(child);
            }
            match (group.parent_group, row.parent) {
                (Some(pg), Some(pr)) => waiting[pg][pr].push(built),
                _ if gi == tree.root_group && ri == 0 => root = Some(built),
                _ if root_groups.contains(&gi) => match built {
                    AnyGroup::Lbsg(g) => roots.lbsg.push(g),
                    AnyGroup::Prem(g) => roots.prem.push(g),
                    AnyGroup::Stnd(g) => roots.stnd.push(g),
                    _ => {}
                },
                _ => {}
            }
        }
    }
    let Some(AnyGroup::Proj(root)) = root else {
        unreachable!("the engine's root is the first row of its PROJ group")
    };
    TypedRead {
        root,
        roots,
        report,
    }
}
