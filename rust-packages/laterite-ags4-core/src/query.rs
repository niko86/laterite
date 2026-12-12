//! The query builder's rules, shared by every surface that offers one (#1444).
//!
//! A query over a file has two modes. **Fan-out** narrows each related group by
//! the `at()` filters that reach it, one statement per group. **Single result**
//! runs one caller-written base (`query(sql)`), narrowed by `filter()`
//! predicates and `at()` filters and projected by `select()`. Python's
//! `AgsQuery` and Node's `AgsQuery` are thin hosts over this module: each keeps
//! its own engine, loads its own tables, runs the statements built here and
//! turns the results into its own types, and raises its own error and warning
//! kinds. What a value matches, which column a filter narrows, the statements
//! and their parameters, the guard between the two modes and every sentence
//! the builder says are written once, here.
//!
//! Every function is stateless and engine-free. The builder state is the
//! host's, handed in as a [`QueryState`]; the file is the host's handle,
//! borrowed as a [`FileView`].
//!
//! **Why the comparison exists twice.** `at()` is synchronous on Node, and the
//! engine is not, so the not-found check cannot ask the engine which rows a
//! value selects. It reads the file's own cells here, typed as the table the
//! engine loads is typed, and compares a value with them by the same rule the
//! SQL test hands the engine. The two statements of that rule (the Rust
//! comparison in [`FileView::check_at`], and the SQL [`at_test`] writes) are
//! held together by the `query` xcheck case "found if and only if the filter
//! selects a row", which runs every value of a shared list through both on
//! both surfaces.

use std::collections::{HashMap, HashSet};

use laterite_ags4_parse::{ParsedFile, ParsedGroup};
use laterite_ags4_types::{
    CanonicalType, ReadTyping, canonical_type, dt_micros_for_unit, parse_ags_decimal,
    parse_ags_integer, parse_value,
};

/// How many values a not-found sentence names before it counts the rest:
/// which ids are wrong is the point of the message, and a list of thousands is
/// not a message.
pub const NAMES_SHOWN: usize = 10;

/// One value given to `at()`, as it crosses from a host: the closed set every
/// surface maps its own values onto.
///
/// An integer that does not fit 64 bits crosses as a [`Value::Float`], so every
/// surface compares it as Python always has. Anything a host has no other
/// variant for (an object, a list, bytes) is [`Value::NotComparable`]: it
/// matches no row, and is reported not found.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Value {
    /// Python's `None`, JavaScript's `null` and `undefined`.
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    NotComparable,
}

/// What an `at()` filter keys on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The group's `{group}_ID` heading, in every group carrying it.
    Key,
    /// Row identity: the group's own `_id`, and its direct children's
    /// `_parent_id`.
    Id,
}

/// One `at()` filter of a query: the group named, what it keys on, and the
/// values asked for, in the order given.
#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    pub group: String,
    pub by: By,
    pub values: Vec<Value>,
}

/// A query's builder state, as its host holds it.
#[derive(Debug, Clone, Copy, Default)]
pub struct QueryState<'q> {
    /// The `at()` filters, in the order added.
    pub filters: &'q [Filter],
    /// The `query(sql)` base, or `None` for a fan-out query.
    pub base: Option<&'q str>,
    /// The `filter()` predicates, AND-ed.
    pub predicates: &'q [String],
    /// The `select()` columns, or `None` for every column.
    pub projection: Option<&'q [String]>,
}

impl QueryError {
    fn refused(sentence: Sentence<'_>, syntax: Syntax) -> Self {
        QueryError::Refused {
            id: sentence.id(),
            sentence: sentence.render(syntax),
        }
    }
}

impl QueryState<'_> {
    /// Whether anything of the single-result mode has been set.
    fn single_result(&self) -> bool {
        self.base.is_some() || !self.predicates.is_empty() || self.projection.is_some()
    }
}

/// Which surface's syntax a sentence quotes a call in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    Python,
    Node,
}

/// Something the builder says, in words written once (#1444). Each variant
/// carries the parts that change between calls. A host renders a group's name
/// as a literal of its own language (`'LOCA'`, `"LOCA"`) and hands that in as
/// `literal`, as it renders each value it names, so a sentence quotes what the
/// caller typed. [`Sentence::render`] spells the rest of the call in the
/// surface's syntax: `.at('LOCA', …)` and `by="_id"` in Python, `at("LOCA",
/// …)` and `{ by: "_id" }` in Node.
///
/// The sibling of `laterite-ags4-hostopts`' `Refusal`, written the same way:
/// [`Sentence::ALL`], [`Sentence::id`] and [`Sentence::from_id`], so a binding
/// asks for a sentence by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Sentence<'a> {
    /// `at(group, …)` where no group of the file carries `{group}_ID`.
    NoCarrier { group: &'a str, literal: &'a str },
    /// A null among the values of `at(group, …)` keyed on `{group}_ID`.
    NullValue { group: &'a str, literal: &'a str },
    /// `at(group, …, by "_id")` where neither the group nor a direct child of
    /// it is in the file.
    ByIdNothing { group: &'a str, literal: &'a str },
    /// A `by` that is neither `"_id"` nor absent. `literal` is the host's.
    BadBy { literal: &'a str },
    /// Values of `at(group, …)` that matched no row. `shown` is the host's
    /// rendering of the first [`NAMES_SHOWN`] of them.
    NotFound {
        group: &'a str,
        literal: &'a str,
        by: By,
        asked: usize,
        missing: usize,
        shown: &'a [&'a str],
    },
    /// A fan-out read of a group no filter reaches, with a by-identity filter
    /// present.
    NoReach { code: &'a str },
    /// A fan-out accessor on a query carrying single-result state.
    MixedModes,
    /// A single-result terminal with no base.
    NoBase,
    /// A single-result terminal with a by-identity filter.
    ByIdSingleResult,
}

impl Sentence<'static> {
    /// Every variant, each changing part written as its name in braces.
    pub const ALL: &'static [Sentence<'static>] = &[
        Sentence::NoCarrier {
            group: "{group}",
            literal: "{literal}",
        },
        Sentence::NullValue {
            group: "{group}",
            literal: "{literal}",
        },
        Sentence::ByIdNothing {
            group: "{group}",
            literal: "{literal}",
        },
        Sentence::BadBy {
            literal: "{literal}",
        },
        Sentence::NotFound {
            group: "{group}",
            literal: "{literal}",
            by: By::Key,
            asked: 0,
            missing: 0,
            shown: &["{shown}"],
        },
        Sentence::NoReach { code: "{code}" },
        Sentence::MixedModes,
        Sentence::NoBase,
        Sentence::ByIdSingleResult,
    ];
}

impl<'a> Sentence<'a> {
    /// The variant's name across the binding boundary: `not_found`.
    #[must_use]
    pub fn id(&self) -> &'static str {
        match self {
            Sentence::NoCarrier { .. } => "no_carrier",
            Sentence::NullValue { .. } => "null_value",
            Sentence::ByIdNothing { .. } => "by_id_nothing",
            Sentence::BadBy { .. } => "bad_by",
            Sentence::NotFound { .. } => "not_found",
            Sentence::NoReach { .. } => "no_reach",
            Sentence::MixedModes => "mixed_modes",
            Sentence::NoBase => "no_base",
            Sentence::ByIdSingleResult => "by_id_single_result",
        }
    }

    /// The variant named `id`, its changing parts taken from `args` in the
    /// order the variant names them. `not_found` takes `group`, `literal`,
    /// `by` (`""` or `"_id"`), `asked`, `missing`, then each shown value.
    /// `None` for an id no variant has, or parts that do not fit it.
    #[must_use]
    pub fn from_id(id: &str, args: &'a [&'a str]) -> Option<Sentence<'a>> {
        let s = match (id, args) {
            ("no_carrier", [group, literal]) => Sentence::NoCarrier { group, literal },
            ("null_value", [group, literal]) => Sentence::NullValue { group, literal },
            ("by_id_nothing", [group, literal]) => Sentence::ByIdNothing { group, literal },
            ("bad_by", [literal]) => Sentence::BadBy { literal },
            ("not_found", [group, literal, by, asked, missing, shown @ ..]) => Sentence::NotFound {
                group,
                literal,
                by: match *by {
                    "" => By::Key,
                    "_id" => By::Id,
                    _ => return None,
                },
                asked: asked.parse().ok()?,
                missing: missing.parse().ok()?,
                shown,
            },
            ("no_reach", [code]) => Sentence::NoReach { code },
            ("mixed_modes", []) => Sentence::MixedModes,
            ("no_base", []) => Sentence::NoBase,
            ("by_id_single_result", []) => Sentence::ByIdSingleResult,
            _ => return None,
        };
        Some(s)
    }

    /// The sentence, quoting calls in `syntax`.
    #[must_use]
    pub fn render(&self, syntax: Syntax) -> String {
        let py = syntax == Syntax::Python;
        // The surface's spelling of each call the sentences quote.
        let at = if py { ".at()" } else { "at()" };
        let by_id = if py { "by=\"_id\"" } else { "{ by: \"_id\" }" };
        let call = |literal: &str, by: By| match (py, by) {
            (true, By::Key) => format!(".at({literal}, …)"),
            (true, By::Id) => format!(".at({literal}, …, by=\"_id\")"),
            (false, By::Key) => format!("at({literal}, …)"),
            (false, By::Id) => format!("at({literal}, …, {{ by: \"_id\" }})"),
        };
        let fanout = if py {
            "q[code]/.frames()"
        } else {
            "table(code)/frames()"
        };
        match self {
            Sentence::NoCarrier { group, literal } => {
                let check = if py {
                    format!("check {literal} in the file first")
                } else {
                    format!("check has({literal}) first")
                };
                format!(
                    "no group in this file carries {group}_ID, so {} would filter nothing — \
                     {check}, or key on row identity with {by_id}",
                    call(literal, By::Key)
                )
            }
            Sentence::NullValue { group, literal } => format!(
                "a {} in {} matches no row: a blank {group}_ID reads as null, which IN never \
                 matches — key on row identity with {by_id} to reach those rows",
                if py { "None" } else { "null" },
                call(literal, By::Key)
            ),
            Sentence::ByIdNothing { group, literal } => format!(
                "neither {group} nor any direct child of it is in this file, so {} would \
                 filter nothing",
                call(literal, By::Id)
            ),
            Sentence::BadBy { literal } => {
                if py {
                    format!(".at() by= takes \"_id\" or None (got {literal})")
                } else {
                    format!("at() by takes \"_id\" or undefined (got {literal})")
                }
            }
            Sentence::NotFound {
                group,
                literal,
                by,
                asked,
                missing,
                shown,
            } => {
                let place = match by {
                    By::Key => format!("in any group carrying {group}_ID"),
                    By::Id => format!("of {group} or of a direct child of it"),
                };
                let mut named = shown.join(", ");
                if *missing > shown.len() {
                    named = format!("{named}, and {} more", missing - shown.len());
                }
                format!(
                    "{}: {missing} of {asked} values matched no row {place}: {named}",
                    call(literal, *by)
                )
            }
            Sentence::NoReach { code } => format!(
                "no {at} filter reaches {code}: a {by_id} filter narrows its group and that \
                 group's direct children only — add an {at} that reaches {code}, or read it \
                 from the file"
            ),
            Sentence::MixedModes => {
                let terminals = if py {
                    ".frame()/.to_polars()/.to_pandas()/.relation()"
                } else {
                    "frame()"
                };
                format!(
                    "filter()/select()/query() build a single-result query — finish with \
                     {terminals}; they don't apply to the multi-group {fanout} accessors. Use \
                     {at} for multi-group key filters."
                )
            }
            Sentence::NoBase => {
                let (base, accessors) = if py {
                    (".query('SELECT … FROM …')", "q[code] / q.frames()")
                } else {
                    ("query(\"SELECT … FROM …\")", "table(code) / frames()")
                };
                format!(
                    "no base to run — start a single-result query with {base}, or use the \
                     multi-group accessors {accessors} after {at}."
                )
            }
            Sentence::ByIdSingleResult => {
                let (call, accessors, query, filter) = if py {
                    (
                        ".at(…, by=\"_id\")",
                        "q[code] / q.frames()",
                        ".query()",
                        ".filter()",
                    )
                } else {
                    (
                        "at(…, { by: \"_id\" })",
                        "table(code) / frames()",
                        "query()",
                        "filter()",
                    )
                };
                format!(
                    "{call} narrows the multi-group {accessors} only — a {query} base names \
                     no group to tell `_id` from `_parent_id` by. Filter the base on _id / \
                     _parent_id with {filter} instead."
                )
            }
        }
    }
}

/// Why the builder cannot do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum QueryError {
    /// A call the builder refuses: the sentence's [`Sentence::id`], which a
    /// host picks its error class by, and its words.
    Refused { id: &'static str, sentence: String },
    /// A group the file holds that cannot be a table (a repeated heading, a
    /// DATA row wider than its headings). The host raises its own refusal for
    /// it, the one every other accessor of the group raises.
    GroupRefused(String),
    /// A group the file does not hold.
    UnknownGroup(String),
}

/// The outcome of checking one `at()` call against the file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AtCheck {
    /// The null-value warning, when a value is null under the default `by`.
    pub null_warning: Option<String>,
    /// How many distinct non-null values were asked for, counted by Python's
    /// rule: `1`, `1.0` and `true` are one value.
    pub asked: usize,
    /// The position, in the values given, of each distinct value no row
    /// matched, in the order given.
    pub missing: Vec<usize>,
    /// The groups whose cells the check read, in order: the group named
    /// first, then the others only while a value was still unaccounted for.
    pub read: Vec<String>,
    /// A group the check had to read that cannot be a table: the host raises
    /// that group's refusal after the null-value warning.
    pub refused: Option<String>,
}

/// One parameter of a built statement, typed so each host binds it as its
/// client needs: a number goes over as text where a client picks a number's
/// type from its size, and the statement casts it back.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Param {
    Text(String),
    Bool(bool),
    /// Bound inside `CAST(? AS BIGINT)`.
    BigInt(i64),
    /// Bound inside `CAST(? AS DOUBLE)`.
    Double(f64),
    /// A value for a column type this module has no rule for, left to the
    /// engine's own comparison.
    Engine(Value),
}

/// A statement and the parameters its `?` marks take, in order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Statement {
    pub sql: String,
    pub params: Vec<Param>,
}

/// What a fan-out read shows of the synthetic row identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Projection {
    /// Every column.
    All,
    /// Every column but `_id` and `_parent_id`, where the group has them.
    WithoutIds,
}

/// A host's file handle, borrowed: the parse, the names each group is read
/// under, the groups the handle shows, and how it types and refuses.
#[derive(Debug, Clone, Copy)]
pub struct FileView<'a> {
    parsed: &'a ParsedFile,
    names: &'a HashMap<String, Vec<String>>,
    only: Option<&'a [String]>,
    typing: ReadTyping,
    recover: bool,
    truncate: bool,
    content_hash: bool,
}

impl<'a> FileView<'a> {
    /// A view of `parsed` as a handle shows it. `names` are the headings a
    /// group is read under where they are not its HEADING row (trimmed, or
    /// renamed by the repeated-heading recovery); `only` the groups the handle
    /// keeps, or `None` for all; `typing` its `xn` / `u`. `recover` and
    /// `truncate` are the handle's read options, which decide which groups
    /// cannot be tables, and `content_hash` whether its tables carry
    /// `_content_hash`.
    #[must_use]
    pub fn new(
        parsed: &'a ParsedFile,
        names: &'a HashMap<String, Vec<String>>,
        only: Option<&'a [String]>,
        typing: ReadTyping,
    ) -> Self {
        FileView {
            parsed,
            names,
            only,
            typing,
            recover: false,
            truncate: false,
            content_hash: false,
        }
    }

    /// This view under the handle's read options.
    #[must_use]
    pub fn with_options(self, recover: bool, truncate: bool, content_hash: bool) -> Self {
        FileView {
            recover,
            truncate,
            content_hash,
            ..self
        }
    }

    fn groups(&self) -> &'a [String] {
        self.only.unwrap_or(&self.parsed.group_order)
    }

    fn group(&self, code: &str) -> Option<&'a ParsedGroup> {
        if !self.groups().iter().any(|c| c == code) {
            return None;
        }
        self.parsed.groups.get(code)
    }

    fn headings(&self, code: &str, g: &'a ParsedGroup) -> &'a [String] {
        self.names.get(code).map_or(&g.headings, Vec::as_slice)
    }

    fn carries(&self, code: &str, heading: &str) -> bool {
        self.group(code)
            .is_some_and(|g| self.headings(code, g).iter().any(|h| h == heading))
    }

    /// The group `code`'s `_parent_id` hashes into: the registry's parent for
    /// a standard group, the file's own `DICT_PGRP` for a declared one.
    fn parent_of(&self, code: &str) -> Option<String> {
        let parent = match crate::registry::registry().get(code) {
            Some(desc) => desc.parent.clone(),
            None => crate::effective_dict::FileDict::from_parsed(self.parsed)
                .parent(code)
                .map(str::to_string),
        };
        parent.filter(|p| !p.is_empty() && p != "-")
    }

    /// Whether `code` cannot be a table under this view's options: a heading
    /// named twice (that the recovery, when asked, cannot name apart), or a
    /// DATA row wider than the headings, unless truncation was asked.
    fn refused(&self, g: &ParsedGroup) -> bool {
        let trimmed = laterite_ags4_parse::trimmed_headings(&g.headings);
        let names = trimmed.as_deref().unwrap_or(&g.headings);
        let repeated = crate::ags4_codec::repeated_heading(names).is_some()
            && (!self.recover
                || crate::ags4_codec::repeated_heading(
                    &laterite_ags4_parse::suffix_repeated_headings(names),
                )
                .is_some());
        repeated || (!self.truncate && g.excess_row(g.headings.len()).is_some())
    }

    /// Whether `code`'s table carries `_id` and `_parent_id`: a standard
    /// group always does, and a declared one when the file declares its KEY
    /// headings and it has rows, as the table build mints them.
    fn keyed(&self, code: &str, g: &ParsedGroup) -> bool {
        crate::registry::registry().get(code).is_some()
            || (!g.rows.is_empty()
                && crate::effective_dict::FileDict::from_parsed(self.parsed)
                    .key_headings(code)
                    .next()
                    .is_some())
    }

    /// The columns of `code`'s table, each with the engine type it loads as:
    /// the synthetic ids where the group is keyed, the headings, and
    /// `_content_hash` where the handle builds one. The same columns and types
    /// both surfaces load, so neither asks its engine.
    fn columns(&self, code: &str, g: &'a ParsedGroup) -> Vec<(String, &'static str)> {
        let mut out = Vec::new();
        if self.keyed(code, g) {
            out.push(("_id".to_string(), "VARCHAR"));
            out.push(("_parent_id".to_string(), "VARCHAR"));
        }
        for (i, h) in self.headings(code, g).iter().enumerate() {
            let ags_type = g.types.get(i).map_or("X", String::as_str);
            let unit = g.units.get(i).map_or("", String::as_str);
            out.push((h.clone(), self.typing.sql_type_for_unit(ags_type, unit)));
        }
        if self.content_hash {
            out.push(("_content_hash".to_string(), "VARCHAR"));
        }
        out
    }

    /// The UNIT of `column` of `code`, `""` for a column that is no heading.
    fn unit(&self, code: &str, column: &str) -> &'a str {
        let Some(g) = self.group(code) else {
            return "";
        };
        self.headings(code, g)
            .iter()
            .position(|h| h == column)
            .and_then(|i| g.units.get(i))
            .map_or("", String::as_str)
    }

    /// The column one filter narrows `code` on, or `None` where it passes
    /// through. A by-identity filter reaches `code` by parentage, not by the
    /// columns present: a related group carrying no ids is still reached, and
    /// none of its rows can be "at" an id.
    fn key_column(
        &self,
        f: &Filter,
        code: Option<&str>,
        has: impl Fn(&str) -> bool,
    ) -> Option<String> {
        match f.by {
            By::Key => {
                let key = format!("{}_ID", f.group);
                has(&key).then_some(key)
            }
            By::Id => match code {
                Some(c) if c == f.group => Some("_id".to_string()),
                Some(c) if self.parent_of(c).as_deref() == Some(f.group.as_str()) => {
                    Some("_parent_id".to_string())
                }
                _ => None,
            },
        }
    }

    /// Check one `at(group, values, by)` call against the file: refuse a call
    /// that would filter nothing, warn of a null, and find the values no row
    /// matches. `literal` is the host's rendering of `group`.
    ///
    /// A value is found when a cell of a column the filter narrows on equals
    /// it as [`at_test`] compares them. The check reads the file, never the
    /// query so far. One column of one group is read at a time, the group
    /// named first, and the walk stops once every value is accounted for, so a
    /// list of valid ids costs a single read.
    ///
    /// # Errors
    ///
    /// [`QueryError::Refused`] when no group carries `{group}_ID`, or with
    /// [`By::Id`] when neither the group nor a direct child of it is in the
    /// file.
    pub fn check_at(
        &self,
        group: &str,
        literal: &str,
        by: By,
        values: &[Value],
        syntax: Syntax,
    ) -> Result<AtCheck, QueryError> {
        let mut out = AtCheck::default();
        let key = format!("{group}_ID");
        let sources: Vec<(&'a str, String)> = match by {
            By::Key => {
                let mut carrying: Vec<&'a str> = self
                    .groups()
                    .iter()
                    .map(String::as_str)
                    .filter(|g| self.carries(g, &key))
                    .collect();
                if carrying.is_empty() {
                    return Err(QueryError::refused(
                        Sentence::NoCarrier { group, literal },
                        syntax,
                    ));
                }
                if values.contains(&Value::Null) {
                    out.null_warning = Some(Sentence::NullValue { group, literal }.render(syntax));
                }
                // The group named first; the rest in file order.
                carrying.sort_by_key(|g| *g != group);
                carrying.into_iter().map(|g| (g, key.clone())).collect()
            }
            By::Id => {
                let mut sources: Vec<(&'a str, String)> = Vec::new();
                for g in self.groups() {
                    if g == group {
                        sources.insert(0, (g.as_str(), "_id".to_string()));
                    } else if self.parent_of(g).as_deref() == Some(group) {
                        sources.push((g.as_str(), "_parent_id".to_string()));
                    }
                }
                if sources.is_empty() {
                    return Err(QueryError::refused(
                        Sentence::ByIdNothing { group, literal },
                        syntax,
                    ));
                }
                sources
            }
        };
        let mut pending = distinct(values);
        out.asked = pending.len();
        for (code, column) in sources {
            if pending.is_empty() {
                break;
            }
            let Some(g) = self.group(code) else { continue };
            out.read.push(code.to_string());
            if self.refused(g) {
                out.refused = Some(code.to_string());
                return Ok(out);
            }
            let cells = self.cells(code, g, &column);
            let Some(cells) = cells else { continue };
            let unit = self.unit(code, &column);
            pending = cells.unmatched(values, &pending, unit);
        }
        out.missing = pending;
        Ok(out)
    }

    /// The cells of `column` of `code`, typed as its table column is, or
    /// `None` where the table has no such column (a keyless group's ids).
    fn cells(&self, code: &str, g: &'a ParsedGroup, column: &str) -> Option<Cells<'a>> {
        if column == "_id" || column == "_parent_id" {
            if !self.keyed(code, g) {
                return None;
            }
            let ids = self.row_ids(code, g);
            let cells = ids
                .into_iter()
                .map(|(id, parent)| if column == "_id" { Some(id) } else { parent })
                .map(|c| c.map_or(TypedCell::Null, TypedCell::Owned))
                .collect();
            return Some(Cells {
                sql_type: "VARCHAR",
                cells,
            });
        }
        let headings = self.headings(code, g);
        let col = headings.iter().position(|h| h == column)?;
        let ags_type = g.types.get(col).map_or("X", String::as_str);
        let unit = g.units.get(col).map_or("", String::as_str);
        Some(Cells {
            sql_type: self.typing.sql_type_for_unit(ags_type, unit),
            cells: (0..g.rows.len())
                .map(|row| typed_cell(g.cell(col, row), ags_type, unit, self.typing))
                .collect(),
        })
    }

    /// The `(_id, _parent_id)` of each row of `code`, minted as its table's
    /// are: from the registry for a standard group, from the file's declared
    /// KEY headings for a declared one.
    fn row_ids(&self, code: &str, g: &ParsedGroup) -> Vec<(String, Option<String>)> {
        let reg = crate::registry::registry();
        let headings = self.headings(code, g);
        if reg.get(code).is_some() {
            return crate::keychain::group_row_ids(reg, code, headings, g.rows.len(), |c, r| {
                g.cell(c, r)
            });
        }
        let fd = crate::effective_dict::FileDict::from_parsed(self.parsed);
        crate::keychain::group_row_ids_effective(reg, &fd, code, headings, g.rows.len(), |c, r| {
            g.cell(c, r)
        })
    }

    /// The related groups of a fan-out query: those at least one filter
    /// reaches with a column to filter on. A by-identity child that carries no
    /// ids is left out.
    ///
    /// # Errors
    ///
    /// [`QueryError::Refused`] for a query carrying single-result state, and
    /// [`QueryError::GroupRefused`] for a reached group that cannot be a table.
    pub fn related_groups(
        &self,
        state: &QueryState<'_>,
        syntax: Syntax,
    ) -> Result<Vec<String>, QueryError> {
        guard_fanout(state, syntax)?;
        let mut out = Vec::new();
        for code in self.groups() {
            let Some(g) = self.group(code) else { continue };
            let headings = self.headings(code, g);
            for f in state.filters {
                let Some(key) = self.key_column(f, Some(code), |k| headings.iter().any(|h| h == k))
                else {
                    continue;
                };
                if f.by == By::Id {
                    if self.refused(g) {
                        return Err(QueryError::GroupRefused(code.clone()));
                    }
                    if !self.columns(code, g).iter().any(|(c, _)| *c == key) {
                        continue;
                    }
                }
                out.push(code.clone());
                break;
            }
        }
        Ok(out)
    }

    /// The statement reading group `code` of a fan-out query: every filter
    /// that reaches it AND-ed, an empty value list matching nothing, a group
    /// no filter reaches passing through whole unless a by-identity filter is
    /// present.
    ///
    /// # Errors
    ///
    /// [`QueryError::Refused`] for a query carrying single-result state, or
    /// for a group no filter reaches beside a by-identity filter;
    /// [`QueryError::UnknownGroup`] and [`QueryError::GroupRefused`] for a
    /// group that is not, or cannot be, a table.
    pub fn fanout(
        &self,
        code: &str,
        state: &QueryState<'_>,
        projection: Projection,
        syntax: Syntax,
    ) -> Result<Statement, QueryError> {
        guard_fanout(state, syntax)?;
        let Some(g) = self.group(code) else {
            return Err(QueryError::UnknownGroup(code.to_string()));
        };
        if self.refused(g) {
            return Err(QueryError::GroupRefused(code.to_string()));
        }
        let cols = self.columns(code, g);
        let has = |k: &str| cols.iter().any(|(c, _)| c == k);
        let reached: Vec<Option<String>> = state
            .filters
            .iter()
            .map(|f| self.key_column(f, Some(code), has))
            .collect();
        // A heading filter's pass-through is old, tested behaviour (PROJ after
        // `at("LOCA", …)`). An identity filter asks for the rows at one
        // entity, so a group it cannot reach handed back whole would mix every
        // borehole's rows into the answer (#1093).
        if reached.iter().all(Option::is_none) && state.filters.iter().any(|f| f.by == By::Id) {
            return Err(QueryError::refused(Sentence::NoReach { code }, syntax));
        }
        let mut params = Vec::new();
        let mut clauses = Vec::new();
        for (f, key) in state.filters.iter().zip(&reached) {
            let Some(key) = key else { continue };
            match cols.iter().find(|(c, _)| c == key) {
                Some((_, sql_type)) if !f.values.is_empty() => {
                    let (test, bound) = at_test(key, sql_type, &f.values, self.unit(code, key));
                    clauses.push(test);
                    params.extend(bound);
                }
                // An empty selection matches nothing.
                _ => clauses.push("FALSE".to_string()),
            }
        }
        let select = if projection == Projection::WithoutIds && has("_id") {
            "* EXCLUDE (_id, _parent_id)"
        } else {
            "*"
        };
        let filter = if clauses.is_empty() {
            "TRUE".to_string()
        } else {
            clauses.join(" AND ")
        };
        Ok(Statement {
            sql: format!("SELECT {select} FROM {} WHERE {filter}", quote_id(code)),
            params,
        })
    }

    /// The statement a single-result query runs over its base: the base's
    /// rows narrowed by each heading filter that names one of the base's
    /// columns and by every predicate, then projected. `columns` are the
    /// base's result columns with their engine types, which only the host's
    /// engine can say for a caller-written base. A filter's UNIT is read from
    /// the group it names.
    ///
    /// # Errors
    ///
    /// [`QueryError::Refused`] as [`single_result_tables`] refuses.
    pub fn single_result(
        &self,
        state: &QueryState<'_>,
        columns: &[(String, String)],
        syntax: Syntax,
    ) -> Result<Statement, QueryError> {
        let base = single_result_base(state, syntax)?;
        let mut params = Vec::new();
        let mut clauses = Vec::new();
        for f in state.filters {
            let Some(key) = self.key_column(f, None, |k| columns.iter().any(|(c, _)| c == k))
            else {
                continue;
            };
            match columns.iter().find(|(c, _)| *c == key) {
                Some((_, sql_type)) if !f.values.is_empty() => {
                    let (test, bound) =
                        at_test(&key, sql_type, &f.values, self.unit(&f.group, &key));
                    clauses.push(test);
                    params.extend(bound);
                }
                _ => clauses.push("FALSE".to_string()),
            }
        }
        clauses.extend(state.predicates.iter().map(|p| format!("({p})")));
        let filter = if clauses.is_empty() {
            "TRUE".to_string()
        } else {
            clauses.join(" AND ")
        };
        let select = match state.projection {
            Some(cols) if !cols.is_empty() => cols
                .iter()
                .map(|c| quote_id(c))
                .collect::<Vec<_>>()
                .join(", "),
            _ => "*".to_string(),
        };
        Ok(Statement {
            sql: format!("SELECT {select} FROM ({base}) AS _q WHERE {filter}"),
            params,
        })
    }
}

/// Refuse a fan-out accessor on a query carrying single-result state.
fn guard_fanout(state: &QueryState<'_>, syntax: Syntax) -> Result<(), QueryError> {
    if state.single_result() {
        return Err(QueryError::refused(Sentence::MixedModes, syntax));
    }
    Ok(())
}

/// The base of a single-result query, refusing one with none and one with a
/// by-identity filter.
fn single_result_base<'q>(state: &QueryState<'q>, syntax: Syntax) -> Result<&'q str, QueryError> {
    let Some(base) = state.base else {
        return Err(QueryError::refused(Sentence::NoBase, syntax));
    };
    if state.filters.iter().any(|f| f.by == By::Id) {
        return Err(QueryError::refused(Sentence::ByIdSingleResult, syntax));
    }
    Ok(base)
}

/// The statement whose table names say which groups a single-result query
/// reads: the base and the predicates, and no `at()` clause, whose `?` marks
/// make a client's table-name extraction refuse the statement. A host loads
/// the groups this names before it asks its engine for the base's columns.
///
/// # Errors
///
/// [`QueryError::Refused`] for a query with no base, or with a by-identity
/// filter, which a base names no group to tell `_id` from `_parent_id` by.
pub fn single_result_tables(state: &QueryState<'_>, syntax: Syntax) -> Result<String, QueryError> {
    let base = single_result_base(state, syntax)?;
    let preds: Vec<String> = state.predicates.iter().map(|p| format!("({p})")).collect();
    let filter = if preds.is_empty() {
        "TRUE".to_string()
    } else {
        preds.join(" AND ")
    };
    Ok(format!("SELECT * FROM ({base}) AS _q WHERE {filter}"))
}

/// Quote an identifier, doubling an embedded quote.
fn quote_id(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Tests OR-ed. Nested as a balanced tree, not a chain, so a long value list
/// stays inside the engine's limit on how deep an expression may go.
fn any_of(tests: &[String]) -> String {
    match tests {
        [] => "FALSE".to_string(),
        [one] => one.clone(),
        _ => {
            let half = tests.len() / 2;
            format!("({} OR {})", any_of(&tests[..half]), any_of(&tests[half..]))
        }
    }
}

/// Text that reads as a plain decimal number, with or without an exponent:
/// `^ *[+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)? *$`. The engine's
/// own cast accepts more (`inf`, `nan`, digit separators) and rounds a
/// fraction given for a whole number; a match has to be an equality, so a
/// number is read from text only inside this.
const NUMBER: &str = r"^ *[+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)? *$";

/// Whether `s` is [`NUMBER`]: the matcher the SQL's `regexp_full_match`
/// runs, written out.
fn is_number(s: &str) -> bool {
    let b = s.trim_matches(' ').as_bytes();
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let whole = digits(i);
    i += whole;
    let mut fraction = 0;
    if b.get(i) == Some(&b'.') {
        i += 1;
        fraction = digits(i);
        i += fraction;
    }
    if whole == 0 && fraction == 0 {
        return false;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        i += usize::from(matches!(b.get(i), Some(b'+' | b'-')));
        let exp = digits(i);
        if exp == 0 {
            return false;
        }
        i += exp;
    }
    i == b.len()
}

/// Whether `s` is digits alone, signed and space-padded: `^ *[+-]?[0-9]+ *$`.
fn is_whole(s: &str) -> bool {
    let t = s.trim_matches(' ');
    let t = t.strip_prefix(['+', '-']).unwrap_or(t);
    !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit())
}

/// What one value is compared as against a column of an engine type: the
/// value converted, once, to the column's own type, so the engine only ever
/// compares like with like and nothing is rounded. `None` where it cannot be
/// compared, and so matches no row.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Comparand<'v> {
    Text(&'v str),
    Double(f64),
    BigInt(i64),
    Boolean(bool),
    /// A date or time, as the microseconds the typed column holds.
    Micros(i64),
    /// A column type this module has no rule for, which no AGS4 column is
    /// read as: left to the engine's own comparison.
    Engine(&'v Value),
}

impl Comparand<'_> {
    /// The order the kinds are first met in decides the statement's layout.
    fn kind(&self) -> u8 {
        match self {
            Comparand::Text(_) => 0,
            Comparand::Double(_) => 1,
            Comparand::BigInt(_) => 2,
            Comparand::Boolean(_) => 3,
            Comparand::Micros(_) => 4,
            Comparand::Engine(_) => 5,
        }
    }
}

fn double<'v>(n: f64) -> Option<Comparand<'v>> {
    n.is_finite().then_some(Comparand::Double(n))
}

/// A whole double as an `i64`, where it is one.
#[allow(clippy::cast_possible_truncation)]
fn whole_i64(n: f64) -> Option<i64> {
    // 2^63 exactly: a double at or past it is no i64.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    (n.fract() == 0.0 && (-LIMIT..LIMIT).contains(&n)).then_some(n as i64)
}

/// How `value` is compared with a column of engine type `sql_type` declaring
/// `unit` (Python's `_comparand`, the contract):
///
/// - A text column compares text as text, and a number with each cell that
///   reads as a number: `101` finds `"101"`.
/// - A `DOUBLE` or `BIGINT` column compares a number, or text that reads as
///   one, as a number: `"7"` finds `7`. `7.5` is no whole number, so no
///   `BIGINT` cell.
/// - A `BOOLEAN` column compares a boolean.
/// - A `TIMESTAMP` or `TIME` column (a `DT` heading) compares text read as a
///   cell of that column is, as the microseconds the column holds.
/// - Anything else is compared with nothing.
#[allow(clippy::cast_precision_loss)]
fn comparand<'v>(sql_type: &str, value: &'v Value, unit: &str) -> Option<Comparand<'v>> {
    let number = |s: &str| s.trim_matches(' ').parse::<f64>().ok();
    match (sql_type, value) {
        ("VARCHAR", Value::Text(s)) => Some(Comparand::Text(s)),
        ("VARCHAR" | "DOUBLE", Value::Int(i)) => double(*i as f64),
        ("VARCHAR" | "DOUBLE", Value::Float(f)) => double(*f),
        ("DOUBLE", Value::Text(s)) => is_number(s).then(|| number(s)).flatten().and_then(double),
        ("BIGINT", Value::Int(i)) => Some(Comparand::BigInt(*i)),
        // Digits alone are read exactly, however many; any other spelling
        // goes through a double, which is exact for every whole number it can
        // spell.
        ("BIGINT", Value::Text(s)) if is_whole(s) => {
            let t = s.trim_matches(' ');
            t.strip_prefix('+')
                .unwrap_or(t)
                .parse()
                .ok()
                .map(Comparand::BigInt)
        }
        ("BIGINT", Value::Text(s)) => is_number(s)
            .then(|| number(s))
            .flatten()
            .and_then(whole_i64)
            .map(Comparand::BigInt),
        ("BIGINT", Value::Float(f)) => whole_i64(*f).map(Comparand::BigInt),
        ("BOOLEAN", Value::Bool(b)) => Some(Comparand::Boolean(*b)),
        ("TIMESTAMP" | "TIME", Value::Text(s)) => {
            dt_micros_for_unit(s, unit).map(Comparand::Micros)
        }
        (_, Value::Null | Value::NotComparable)
        | ("VARCHAR" | "DOUBLE" | "BIGINT", Value::Bool(_))
        | ("BOOLEAN" | "TIMESTAMP" | "TIME", _) => None,
        (_, v) => Some(Comparand::Engine(v)),
    }
}

/// The SQL test an `at()` narrows column `key` (of engine type `sql_type`,
/// declaring `unit`) to `values` with, and its parameters: [`comparand`] for
/// each value, as the engine is to make it. A value with no comparand is left
/// out, and a list of none is `FALSE`.
fn at_test(key: &str, sql_type: &str, values: &[Value], unit: &str) -> (String, Vec<Param>) {
    let column = quote_id(key);
    let mut kinds: Vec<(u8, Vec<Comparand<'_>>)> = Vec::new();
    for value in values {
        let Some(c) = comparand(sql_type, value, unit) else {
            continue;
        };
        match kinds.iter_mut().find(|(k, _)| *k == c.kind()) {
            Some((_, same)) => same.push(c),
            None => kinds.push((c.kind(), vec![c])),
        }
    }
    let mut tests = Vec::new();
    let mut params = Vec::new();
    for (_, same) in &kinds {
        let marks = |mark: &str| vec![mark; same.len()].join(", ");
        match same[0] {
            Comparand::Text(_) | Comparand::Boolean(_) => {
                tests.push(format!("{column} IN ({})", marks("?")));
            }
            Comparand::BigInt(_) => {
                tests.push(format!("{column} IN ({})", marks("CAST(? AS BIGINT)")));
            }
            Comparand::Micros(_) => {
                tests.push(format!(
                    "epoch_us({column}) IN ({})",
                    marks("CAST(? AS BIGINT)")
                ));
            }
            Comparand::Double(_) if sql_type == "DOUBLE" => {
                tests.push(format!("{column} IN ({})", marks("CAST(? AS DOUBLE)")));
            }
            // A text column: only a cell NUMBER passes is read as a number.
            Comparand::Double(_) => tests.push(format!(
                "(regexp_full_match({column}, '{NUMBER}') AND TRY_CAST({column} AS DOUBLE) \
                 IN ({}))",
                marks("CAST(? AS DOUBLE)")
            )),
            // No rule of ours: the engine's own comparison, one value at a
            // time and guarded, so a value it cannot convert is no match, not
            // an error.
            Comparand::Engine(_) => {
                tests.extend(same.iter().map(|_| format!("TRY({column} IN (?))")));
            }
        }
        params.extend(same.iter().map(|c| match c {
            Comparand::Text(s) => Param::Text((*s).to_string()),
            Comparand::Boolean(b) => Param::Bool(*b),
            Comparand::BigInt(i) | Comparand::Micros(i) => Param::BigInt(*i),
            Comparand::Double(f) => Param::Double(*f),
            Comparand::Engine(v) => Param::Engine((*v).clone()),
        }));
    }
    (any_of(&tests), params)
}

/// The positions of the distinct non-null values of `values`, first
/// occurrence first, counted by Python's rule: a boolean, an integer and a
/// float that are numerically equal are one value; texts are equal by their
/// characters; a value that is not comparable, or NaN, equals nothing.
fn distinct(values: &[Value]) -> Vec<usize> {
    #[derive(Hash, PartialEq, Eq)]
    enum Key<'v> {
        Int(i64),
        Float(u64),
        Text(&'v str),
        Unique(usize),
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (i, v) in values.iter().enumerate() {
        let key = match v {
            Value::Null => continue,
            Value::Bool(b) => Key::Int(i64::from(*b)),
            Value::Int(n) => Key::Int(*n),
            Value::Float(f) if f.is_nan() => Key::Unique(i),
            Value::Float(f) => whole_i64(*f).map_or(Key::Float(f.to_bits()), Key::Int),
            Value::Text(s) => Key::Text(s),
            Value::NotComparable => Key::Unique(i),
        };
        if seen.insert(key) {
            out.push(i);
        }
    }
    out
}

/// One cell as its table column holds it.
#[derive(Debug, Clone, PartialEq)]
enum TypedCell<'c> {
    Null,
    Text(&'c str),
    Owned(String),
    Double(f64),
    Int(i64),
    Bool(bool),
    Micros(i64),
}

/// The cell `raw` of a column declaring `ags_type` and `unit`, typed as the
/// typed Arrow table types it under `typing`
/// (`laterite_ags4_types::arrow_cols::build_column_with`), the table each
/// host loads into its engine. The `query` xcheck case "found if and only if
/// the filter selects a row" holds the two equal.
fn typed_cell<'c>(
    raw: Option<&'c str>,
    ags_type: &str,
    unit: &str,
    typing: ReadTyping,
) -> TypedCell<'c> {
    let trimmed = || raw.map(str::trim).filter(|s| !s.is_empty());
    let cell = if typing.reads_as_number(ags_type) {
        trimmed().and_then(parse_ags_decimal).map(TypedCell::Double)
    } else {
        match canonical_type(ags_type) {
            Some(CanonicalType::Datetime) => raw
                .and_then(|s| dt_micros_for_unit(s, unit))
                .map(TypedCell::Micros),
            Some(CanonicalType::Integer) => {
                trimmed().and_then(parse_ags_integer).map(TypedCell::Int)
            }
            Some(CanonicalType::Decimal) => {
                trimmed().and_then(parse_ags_decimal).map(TypedCell::Double)
            }
            Some(CanonicalType::Bool) => match parse_value(raw, ags_type) {
                serde_json::Value::Bool(b) => Some(TypedCell::Bool(b)),
                _ => None,
            },
            _ => trimmed().map(TypedCell::Text),
        }
    };
    cell.unwrap_or(TypedCell::Null)
}

/// One column's cells, typed, and the engine type they load as.
struct Cells<'c> {
    sql_type: &'static str,
    cells: Vec<TypedCell<'c>>,
}

impl Cells<'_> {
    /// Those of `wanted` (positions in `values`) no cell equals as
    /// [`at_test`] compares them, in order. The cells are indexed once per
    /// kind a value is compared as, so a long list costs one pass.
    fn unmatched(&self, values: &[Value], wanted: &[usize], unit: &str) -> Vec<usize> {
        #[derive(Hash, PartialEq, Eq)]
        enum Key<'k> {
            Text(&'k str),
            Double(u64),
            Int(i64),
            Bool(bool),
            Micros(i64),
        }
        // -0.0 equals 0.0, so one key stands for both.
        let bits = |f: f64| if f == 0.0 { 0 } else { f.to_bits() };
        let comparands: Vec<(usize, Option<Comparand<'_>>)> = wanted
            .iter()
            .map(|&i| (i, comparand(self.sql_type, &values[i], unit)))
            .collect();
        let numbers = comparands
            .iter()
            .any(|(_, c)| matches!(c, Some(Comparand::Double(_))));
        let mut present: HashSet<Key<'_>> = HashSet::new();
        for cell in &self.cells {
            let text = match cell {
                TypedCell::Text(s) => Some(*s),
                TypedCell::Owned(s) => Some(s.as_str()),
                _ => None,
            };
            if let Some(s) = text {
                present.insert(Key::Text(s));
                // A text cell is also the number it reads as, for a number.
                if numbers
                    && is_number(s)
                    && let Ok(n) = s.trim_matches(' ').parse::<f64>()
                {
                    present.insert(Key::Double(bits(n)));
                }
                continue;
            }
            match cell {
                TypedCell::Double(n) => present.insert(Key::Double(bits(*n))),
                TypedCell::Int(n) => present.insert(Key::Int(*n)),
                TypedCell::Bool(b) => present.insert(Key::Bool(*b)),
                TypedCell::Micros(m) => present.insert(Key::Micros(*m)),
                _ => false,
            };
        }
        comparands
            .into_iter()
            .filter(|(_, c)| {
                let key = match c {
                    Some(Comparand::Text(v)) => Key::Text(v),
                    Some(Comparand::Double(v)) => Key::Double(bits(*v)),
                    Some(Comparand::BigInt(v)) => Key::Int(*v),
                    Some(Comparand::Boolean(v)) => Key::Bool(*v),
                    Some(Comparand::Micros(v)) => Key::Micros(*v),
                    // No AGS4 column is read as a type without a rule here.
                    Some(Comparand::Engine(_)) | None => return true,
                };
                !present.contains(&key)
            })
            .map(|(i, _)| i)
            .collect()
    }
}
