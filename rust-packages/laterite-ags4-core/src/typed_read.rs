//! The typed read: a parsed AGS4 file as the standard's parent/child tree,
//! every cell cast to its dictionary type, with a report of what that view
//! leaves out (#1443).
//!
//! The tree is host-neutral on purpose. Python, Node and the Rust crate each
//! build their own classes from it, so the linkage — which row is whose
//! child — exists here and nowhere else. It was Python's alone until then,
//! written in Python; this is a port of it, and that code's behaviour is the
//! contract (see `dec-shared-typed-read` in the wiki):
//!
//! * Cells are cast by the DICTIONARY type, not the file's TYPE row. A
//!   group the dictionary does not know is the exception: it has no
//!   dictionary type, so its TYPE row decides, and it hangs off LOCA.
//! * Groups are built parents first. A child row finds its parent through
//!   the KEY headings the two groups share by name, in the parent's KEY
//!   order; the first parent row with that tuple wins.
//! * Rows whose dictionary cells are identical, as written, are one row: the
//!   first stands, the rest are merged into it.
//! * A row whose declared parent cannot be found stays in the tree with no
//!   parent: an orphan. A group the dictionary gives no parent has none to
//!   find, so its rows are never orphans. The first PROJ row is the root;
//!   any other PROJ row is an orphan.
//! * The graph has more than one root. Beside PROJ, every group the
//!   dictionary gives no parent is a root, with its children under it (LBST
//!   under LBSG), except the groups that describe the file (TRAN, UNIT, TYPE,
//!   ABBR, DICT, FILE), which stay out of it.
//! * A HEADING row that names a heading twice refuses the file, as does a
//!   DATA row with more fields than headings unless truncation is asked for.
//!   A file with no PROJ row has no root and is refused.

use std::collections::{HashMap, HashSet};
use std::fmt;

use laterite_ags4_parse::{ParsedFile, ParsedGroup, repeated_heading};
use laterite_ags4_types::{
    CanonicalType, canonical_type, parse_ags_decimal, parse_ags_integer, parse_bool, parse_datetime,
};

use crate::registry::{GroupDescriptor, registry};

/// Where a group the dictionary does not know hangs. Its KEY headings, if it
/// has any, are not known either, so this decides only where it sits.
const CUSTOM_PARENT: &str = "LOCA";

/// The groups that describe the file rather than the project. The dictionary
/// gives them no parent, as it gives LBSG, PREM and STND none, and cannot tell
/// the two kinds apart, so this list does. These stay out of the typed graph;
/// every other parentless group but PROJ is a root of it ([`root_codes`]).
const FILE_METADATA: [&str; 6] = ["TRAN", "UNIT", "TYPE", "ABBR", "DICT", "FILE"];

/// The groups whose rows are roots of the typed graph beside the PROJ row:
/// every group the dictionary gives no parent, except PROJ and the groups
/// that describe the file. In code order.
#[must_use]
pub fn root_codes() -> Vec<&'static str> {
    let mut codes: Vec<&'static str> = registry()
        .iter()
        .filter(|g| g.parent.is_none())
        .map(|g| g.code.as_str())
        .filter(|&c| c != "PROJ" && !FILE_METADATA.contains(&c))
        .collect();
    codes.sort_unstable();
    codes
}

/// Joins a row's shared-KEY values into one lookup key. A line feed then a
/// NUL cannot occur inside an AGS4 value, so a row missing a KEY cell cannot
/// collide with one that has it.
const KEY_SEP: &str = "\n\0";

/// One cell, cast to its heading's type. `Null` for an empty cell, a cell the
/// row does not reach, and a cell that does not read as its type (which the
/// [`DropReport`] lists).
#[derive(Debug, Clone, PartialEq)]
pub enum TypedCell {
    Null,
    Text(String),
    Integer(i64),
    Decimal(f64),
    Bool(bool),
    /// A `DT` cell, as `YYYY-MM-DDTHH:MM:SS` with a fraction of a second only
    /// when it has one. Text, so no date library reaches this crate's API;
    /// each host turns it into its own date type.
    Datetime(String),
}

/// One heading of a group in the tree: the dictionary's, or for a custom
/// group the file's, with the AGS type its cells were cast by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedHeading {
    pub name: String,
    pub ags_type: String,
}

/// One row: its cells (one per [`TypedGroup::headings`]), the file line it
/// came from, and its parent's index among the parent group's rows.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedRow {
    pub line: u32,
    pub parent: Option<usize>,
    pub cells: Vec<TypedCell>,
}

/// One group of the tree.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedGroup {
    pub code: String,
    /// `true` for a group the dictionary does not know.
    pub custom: bool,
    /// The group this one's rows hang off, by code. Set even when the file
    /// holds no such group, in which case every row is an orphan.
    pub parent: Option<String>,
    /// That group's index in [`TypedTree::groups`], when the file holds it.
    pub parent_group: Option<usize>,
    pub headings: Vec<TypedHeading>,
    pub rows: Vec<TypedRow>,
}

/// A cell that held text and became null, because it does not read as its
/// heading's type (`abc` under `2DP`, a date that is not one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NulledCell {
    pub line: u32,
    pub heading: String,
    pub value: String,
}

/// A row merged into an identical earlier one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedRow {
    pub line: u32,
    /// The line of the row it was merged into.
    pub into: u32,
}

/// What the typed view of one group leaves out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GroupDrops {
    pub code: String,
    /// File headings the dictionary does not give this group, in file order.
    /// Their cells are not in the tree.
    pub headings_not_in_dictionary: Vec<String>,
    pub nulled_cells: Vec<NulledCell>,
    pub merged_rows: Vec<MergedRow>,
    /// The lines of rows whose declared parent cannot be found, which the
    /// class graph cannot reach. A group the dictionary gives no parent has
    /// none to find, so its rows are never listed.
    pub orphans: Vec<u32>,
}

impl GroupDrops {
    fn is_empty(&self) -> bool {
        self.headings_not_in_dictionary.is_empty()
            && self.nulled_cells.is_empty()
            && self.merged_rows.is_empty()
            && self.orphans.is_empty()
    }
}

/// What the typed view leaves out, per group, in file order. A group that
/// loses nothing is not listed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DropReport {
    pub groups: Vec<GroupDrops>,
}

/// The typed tree of one file.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedTree {
    /// Parents before children.
    pub groups: Vec<TypedGroup>,
    /// The PROJ group's index in `groups`. Its first row is the root.
    pub root_group: usize,
    /// Each [`root_codes`] group the file holds, by code, with its index in
    /// `groups`: every row of it is a root beside the PROJ row.
    pub roots: Vec<(String, usize)>,
    pub report: DropReport,
}

/// Why a file has no typed tree. Each host words the first two its own way,
/// naming its own option, and they share the class `read` gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypedReadError {
    /// A HEADING row names `heading` twice (AGS4 Rule 7): two cells would
    /// claim one field.
    RepeatedHeading { group: String, heading: String },
    /// A DATA row with more fields than its group has headings, and no
    /// truncation asked for: the extra values belong to no field.
    ExcessFields {
        group: String,
        line: u32,
        found: usize,
        declared: usize,
    },
    /// No PROJ row, so no root.
    NoProj,
}

impl TypedReadError {
    /// The refusal's token, in the vocabulary the Rust crate's `ErrorKind`
    /// shares with every surface: the first two are the ones `read` gives
    /// the same file.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::RepeatedHeading { .. } | Self::ExcessFields { .. } => "error",
            Self::NoProj => "no_proj",
        }
    }

    /// The exit code that goes with [`TypedReadError::kind`]: the file is
    /// unusable as read.
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        6
    }
}

impl fmt::Display for TypedReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RepeatedHeading { group, heading } => write!(
                f,
                "group {group:?} names heading {heading:?} twice (AGS4 Rule 7)"
            ),
            Self::ExcessFields {
                group,
                line,
                found,
                declared,
            } => f.write_str(&laterite_ags4_parse::excess_fields_refusal(
                group,
                *line,
                *found,
                *declared,
                "truncation",
            )),
            Self::NoProj => {
                f.write_str("no PROJ row found in file (every AGS4 transfer must have one)")
            }
        }
    }
}

impl std::error::Error for TypedReadError {}

/// The typed tree of `pf`, or why it has none. `truncate_excess_fields` reads
/// a DATA row wider than its headings without the extra values.
///
/// # Errors
/// [`TypedReadError`], checked in its variants' order across the whole file.
pub fn read_typed(
    pf: &ParsedFile,
    truncate_excess_fields: bool,
) -> Result<TypedTree, TypedReadError> {
    let order = file_order(pf);
    // Trimmed as `read` trims them, before the repeat test, so a padded name
    // binds its dictionary heading and is one name with a plain one (#1423).
    let headings: HashMap<&str, Vec<String>> = order
        .iter()
        .map(|&code| {
            let g = &pf.groups[code];
            (
                code,
                g.headings.iter().map(|h| h.trim().to_string()).collect(),
            )
        })
        .collect();
    for &code in &order {
        if let Some(heading) = repeated_heading(&headings[code]) {
            return Err(TypedReadError::RepeatedHeading {
                group: code.to_string(),
                heading: heading.to_string(),
            });
        }
    }
    if !truncate_excess_fields {
        for &code in &order {
            let declared = headings[code].len();
            if let Some(row) = pf.groups[code].excess_row(declared) {
                return Err(TypedReadError::ExcessFields {
                    group: code.to_string(),
                    line: row.line,
                    found: row.n_values(),
                    declared,
                });
            }
        }
    }

    let descriptors: HashMap<&str, Descriptor> = order
        .iter()
        .map(|&code| (code, descriptor(code, &headings[code], &pf.groups[code])))
        .collect();
    let topo = topo_order(&order, &descriptors);
    let position: HashMap<&str, usize> = topo.iter().enumerate().map(|(i, &c)| (c, i)).collect();

    // (parent code, child code, shared tuple) -> the parent row's index.
    // Filled as each parent row is built; parents come first.
    let mut lookup: HashMap<(&str, &str, String), usize> = HashMap::new();
    let mut groups: Vec<TypedGroup> = Vec::with_capacity(topo.len());
    let mut drops: HashMap<&str, GroupDrops> = HashMap::new();
    let mut root: Option<usize> = None;

    for &code in &topo {
        let desc = &descriptors[code];
        let g = &pf.groups[code];
        let file_headings = &headings[code];
        let column: HashMap<&str, usize> = file_headings
            .iter()
            .enumerate()
            .map(|(i, h)| (h.as_str(), i))
            .collect();
        let mut drop = GroupDrops {
            code: code.to_string(),
            ..GroupDrops::default()
        };
        if !desc.custom {
            let known: HashSet<&str> = desc.headings.iter().map(|h| h.name.as_str()).collect();
            drop.headings_not_in_dictionary = file_headings
                .iter()
                .filter(|h| !known.contains(h.as_str()))
                .cloned()
                .collect();
        }
        // The cells a row is compared on to merge it: every heading the
        // group types, by sorted name, as written.
        let mut by_name: Vec<&str> = desc.headings.iter().map(|h| h.name.as_str()).collect();
        by_name.sort_unstable();
        // Each present child group, with the headings its rows find a row of
        // this group by.
        let children: Vec<(&str, Vec<&str>)> = order
            .iter()
            .filter(|&&c| descriptors[c].parent.as_deref() == Some(code))
            .map(|&c| (c, shared_keys(desc, &descriptors[c])))
            .collect();
        let parent_code = desc.parent.as_deref();
        // A parent group the file does not hold indexed no row, so nothing
        // can be found under it: every row is an orphan.
        let parent_shared: Vec<&str> = parent_code
            .and_then(|p| descriptors.get(p))
            .map(|pd| shared_keys(pd, desc))
            .unwrap_or_default();

        let mut seen: HashMap<Vec<&str>, usize> = HashMap::new();
        let mut rows: Vec<TypedRow> = Vec::with_capacity(g.rows.len());
        for data_row in &g.rows {
            let values = g.row_spans(data_row);
            let text = g.text();
            let cell = |name: &str| -> Option<&str> {
                column
                    .get(name)
                    .and_then(|&i| values.get(i))
                    .map(|s| s.slice(text))
            };
            let content: Vec<&str> = by_name.iter().map(|n| cell(n).unwrap_or("")).collect();
            if let Some(&first) = seen.get(&content) {
                // Still indexed, so a descendant resolves to the row it merged
                // into, as the Python read did.
                index(&mut lookup, code, &children, &cell, first);
                drop.merged_rows.push(MergedRow {
                    line: data_row.line,
                    into: rows[first].line,
                });
                continue;
            }
            let at = rows.len();
            seen.insert(content, at);

            let mut cells = Vec::with_capacity(desc.headings.len());
            for h in &desc.headings {
                let raw = cell(&h.name);
                let typed = cast(raw, &h.ags_type);
                if typed == TypedCell::Null
                    && let Some(r) = raw
                    && !r.trim().is_empty()
                {
                    drop.nulled_cells.push(NulledCell {
                        line: data_row.line,
                        heading: h.name.clone(),
                        value: r.to_string(),
                    });
                }
                cells.push(typed);
            }

            let parent = parent_code.and_then(|p| {
                let tuple = encode(&parent_shared, &cell);
                lookup.get(&(p, code, tuple)).copied()
            });
            // An orphan is a row whose declared parent cannot be found. A
            // group the dictionary gives no parent has none to find, except
            // that a PROJ row after the first is not the root.
            if parent.is_none() {
                if code == "PROJ" && root.is_none() {
                    root = Some(position[code]);
                } else if code == "PROJ" || parent_code.is_some() {
                    drop.orphans.push(data_row.line);
                }
            }
            index(&mut lookup, code, &children, &cell, at);
            rows.push(TypedRow {
                line: data_row.line,
                parent,
                cells,
            });
        }

        groups.push(TypedGroup {
            code: code.to_string(),
            custom: desc.custom,
            parent: desc.parent.clone(),
            parent_group: parent_code.and_then(|p| position.get(p).copied()),
            headings: desc
                .headings
                .iter()
                .map(|h| TypedHeading {
                    name: h.name.clone(),
                    ags_type: h.ags_type.clone(),
                })
                .collect(),
            rows,
        });
        drops.insert(code, drop);
    }

    let root_group = root.ok_or(TypedReadError::NoProj)?;
    let roots = root_codes()
        .into_iter()
        .filter_map(|c| position.get(c).map(|&i| (c.to_string(), i)))
        .collect();
    let report = DropReport {
        groups: order
            .iter()
            .filter_map(|c| drops.remove(c))
            .filter(|d| !d.is_empty())
            .collect(),
    };
    Ok(TypedTree {
        groups,
        root_group,
        roots,
        report,
    })
}

/// A heading as the tree types it.
struct DescHeading {
    name: String,
    ags_type: String,
    key: bool,
}

/// A group as the tree builds it: the dictionary's entry, or one made from
/// the file for a group the dictionary does not know.
struct Descriptor {
    custom: bool,
    parent: Option<String>,
    headings: Vec<DescHeading>,
}

/// The group codes `pf` holds, in file order, each once.
fn file_order(pf: &ParsedFile) -> Vec<&str> {
    let mut seen = HashSet::new();
    pf.group_order
        .iter()
        .map(String::as_str)
        .filter(|c| pf.groups.contains_key(*c) && seen.insert(*c))
        .collect()
}

fn descriptor(code: &str, headings: &[String], g: &ParsedGroup) -> Descriptor {
    if let Some(d) = registry().get(code) {
        return standard(d);
    }
    // Every file heading, typed by the file's TYPE row; a missing or empty
    // TYPE cell reads as `X`, so a short TYPE row drops no heading.
    Descriptor {
        custom: true,
        parent: Some(CUSTOM_PARENT.to_string()),
        headings: headings
            .iter()
            .enumerate()
            .map(|(i, name)| DescHeading {
                name: name.clone(),
                ags_type: g
                    .types
                    .get(i)
                    .filter(|t| !t.is_empty())
                    .map_or_else(|| "X".to_string(), Clone::clone),
                key: false,
            })
            .collect(),
    }
}

fn standard(d: &GroupDescriptor) -> Descriptor {
    Descriptor {
        custom: false,
        parent: d.parent.clone(),
        headings: d
            .headings
            .iter()
            .map(|h| DescHeading {
                name: h.name.clone(),
                ags_type: h.ags_type.clone(),
                key: h.is_key(),
            })
            .collect(),
    }
}

/// Present groups, each after its parent (depth first up the parent chain).
fn topo_order<'a>(order: &[&'a str], descriptors: &HashMap<&str, Descriptor>) -> Vec<&'a str> {
    fn visit<'a>(
        code: &'a str,
        order: &[&'a str],
        descriptors: &HashMap<&str, Descriptor>,
        visited: &mut HashSet<&'a str>,
        out: &mut Vec<&'a str>,
    ) {
        if visited.contains(code) || !descriptors.contains_key(code) {
            return;
        }
        if let Some(parent) = descriptors[code].parent.as_deref()
            && let Some(&p) = order.iter().find(|&&c| c == parent)
        {
            visit(p, order, descriptors, visited, out);
        }
        visited.insert(code);
        out.push(code);
    }
    let mut visited = HashSet::new();
    let mut out = Vec::with_capacity(order.len());
    for &code in order {
        visit(code, order, descriptors, &mut visited, &mut out);
    }
    out
}

/// The parent's KEY headings the child also KEYs on, in the parent's KEY
/// order. By name, so a heading the two layers name differently simply falls
/// out, and PROJ, whose KEY no LOCA heading shares, gives every LOCA row the
/// empty tuple.
fn shared_keys<'a>(parent: &'a Descriptor, child: &Descriptor) -> Vec<&'a str> {
    let child_keys: HashSet<&str> = child
        .headings
        .iter()
        .filter(|h| h.key)
        .map(|h| h.name.as_str())
        .collect();
    parent
        .headings
        .iter()
        .filter(|h| h.key && child_keys.contains(h.name.as_str()))
        .map(|h| h.name.as_str())
        .collect()
}

fn encode<'c>(headings: &[&str], cell: &impl Fn(&str) -> Option<&'c str>) -> String {
    headings
        .iter()
        .map(|h| cell(h).unwrap_or(""))
        .collect::<Vec<_>>()
        .join(KEY_SEP)
}

/// Index row `at` of `code` under each child group's shared tuple, the first
/// row with a tuple keeping it.
fn index<'a, 'c>(
    lookup: &mut HashMap<(&'a str, &'a str, String), usize>,
    code: &'a str,
    children: &[(&'a str, Vec<&str>)],
    cell: &impl Fn(&str) -> Option<&'c str>,
    at: usize,
) {
    for (child, shared) in children {
        lookup
            .entry((code, child, encode(shared, cell)))
            .or_insert(at);
    }
}

/// `raw` cast to `ags_type`, as the types leaf's `parse_value` reads it.
fn cast(raw: Option<&str>, ags_type: &str) -> TypedCell {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return TypedCell::Null;
    };
    match canonical_type(ags_type) {
        // No AGS code is a date or a time alone (`DT` carries both), so those
        // two never arise; one would read as written.
        None
        | Some(
            CanonicalType::String | CanonicalType::Enum | CanonicalType::Date | CanonicalType::Time,
        ) => TypedCell::Text(s.to_string()),
        Some(CanonicalType::Integer) => {
            parse_ags_integer(s).map_or(TypedCell::Null, TypedCell::Integer)
        }
        Some(CanonicalType::Decimal) => {
            parse_ags_decimal(s).map_or(TypedCell::Null, TypedCell::Decimal)
        }
        Some(CanonicalType::Bool) => parse_bool(s).map_or(TypedCell::Null, TypedCell::Bool),
        Some(CanonicalType::Datetime) => parse_datetime(s).map_or(TypedCell::Null, |dt| {
            TypedCell::Datetime(dt.format("%Y-%m-%dT%H:%M:%S%.f").to_string())
        }),
    }
}
