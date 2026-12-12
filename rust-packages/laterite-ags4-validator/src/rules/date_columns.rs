//! `DT` columns judged whole, against the UNIT they declare (O-62, #1241).
//!
//! Rule 8 reports a date one value at a time. That is the right error and the
//! wrong unit of repair: forty values written `dd/mm/yyyy` under a UNIT that
//! says `yyyy-mm-dd` are one disagreement about the column, and a lone odd
//! value among forty good ones is a different thing again. This module reads
//! each `DT` column as a column, and is the single reading both consumers use:
//! the note below (one FYI per column that departs, never one per value) and
//! the date repairs in [`crate::fixes`].
//!
//! The declared UNIT is the reference, whatever format it names. A value is
//! odd exactly when Rule 8 says so ([`dt_conforms`]), and a rewritten value is
//! accepted only when Rule 8 passes it and it reads back as the moment it was
//! written from, so nothing here holds a second opinion on what a UNIT means.
//! A column whose UNIT is empty, carries a timezone, or names no full date is
//! out of scope: nothing is said about it and nothing is offered.

use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike};

// `RULE_8_FYI` is shared with `typed_values`' declared-type advisory: one
// laterite-only label, which python-ags4 never emits and compat withholds (O-59).
use super::typed_values::{RULE_8_FYI, dt_conforms, dt_moment};
use crate::findings::{Location, Severity, Sink, Target, add_at};
use crate::parse::{ParsedFile, ParsedGroup};

/// Which family of layout a loose date parsed as: decides whether reading it
/// is a *guess* (see [`is_ambiguous`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DateLayout {
    /// Numeric day-first (`%d/%m/%y`, `%d-%m-%Y`, `%d.%m.%Y`, …): the ONLY
    /// family whose day and month could have been transposed.
    DayFirstNumeric,
    /// Year-first (`%Y-%m-%d`, `%Y/%m/%d`, `%Y-%m-%dT…`): field order is fixed
    /// by shape, never transposable.
    YearFirst,
    /// Spelled month (`%d-%b-%Y`, `%d %B %Y`): the month is a name, so the day
    /// can never be confused with it.
    TextualMonth,
    /// Numeric month-first (`%m/%d/%Y`, …). Never a reading of one value on
    /// its own: only a whole column is read this way (see [`MONTH_FIRST`]).
    MonthFirstNumeric,
}

/// One written form a date can take other than the declared one.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Form {
    /// What chrono parses it with.
    pattern: &'static str,
    /// How a reader is told about it. For the numeric layouts this is also the
    /// UNIT that declares it.
    pub(crate) name: &'static str,
    pub(crate) layout: DateLayout,
}

use DateLayout::{DayFirstNumeric, MonthFirstNumeric, TextualMonth, YearFirst};

const fn form(pattern: &'static str, name: &'static str, layout: DateLayout) -> Form {
    Form {
        pattern,
        name,
        layout,
    }
}

// Ordering matters: a 2-digit-year (`%y`) layout is tried before the 4-digit
// (`%Y`) one for the same separator, so "18/08/20" matches `%d/%m/%y` (2020)
// rather than being read as year 18 by a greedy `%Y`. chrono requires the
// WHOLE string to match, which is what lets "18/08/2020" fall through to the
// `%Y` variant while "18/08/20" stops at `%y`.
const WITH_TIME: &[Form] = &[
    form("%d/%m/%y %H:%M:%S", "dd/mm/yy hh:mm:ss", DayFirstNumeric),
    form("%d/%m/%y %H:%M", "dd/mm/yy hh:mm", DayFirstNumeric),
    form("%d/%m/%Y %H:%M:%S", "dd/mm/yyyy hh:mm:ss", DayFirstNumeric),
    form("%d/%m/%Y %H:%M", "dd/mm/yyyy hh:mm", DayFirstNumeric),
    form("%d-%m-%Y %H:%M:%S", "dd-mm-yyyy hh:mm:ss", DayFirstNumeric),
    form("%d-%m-%Y %H:%M", "dd-mm-yyyy hh:mm", DayFirstNumeric),
    form("%Y-%m-%dT%H:%M:%S", "yyyy-mm-ddThh:mm:ss", YearFirst),
    form("%Y-%m-%d %H:%M:%S", "yyyy-mm-dd hh:mm:ss", YearFirst),
    form("%Y-%m-%dT%H:%M", "yyyy-mm-ddThh:mm", YearFirst),
    form("%Y-%m-%d %H:%M", "yyyy-mm-dd hh:mm", YearFirst),
];
const DATE_ONLY: &[Form] = &[
    form("%d/%m/%y", "dd/mm/yy", DayFirstNumeric),
    form("%d/%m/%Y", "dd/mm/yyyy", DayFirstNumeric),
    form("%d-%m-%y", "dd-mm-yy", DayFirstNumeric),
    form("%d-%m-%Y", "dd-mm-yyyy", DayFirstNumeric),
    form("%d.%m.%y", "dd.mm.yy", DayFirstNumeric),
    form("%d.%m.%Y", "dd.mm.yyyy", DayFirstNumeric),
    form("%d-%b-%y", "dd-Mon-yy", TextualMonth),
    form("%d-%b-%Y", "dd-Mon-yyyy", TextualMonth),
    form("%d %b %Y", "dd Mon yyyy", TextualMonth),
    form("%d %B %Y", "dd Month yyyy", TextualMonth),
    form("%Y-%m-%d", "yyyy-mm-dd", YearFirst),
    form("%Y/%m/%d", "yyyy/mm/dd", YearFirst),
];

// The month-first twins of the numeric day-first forms, in the same order and
// for the same reason. Kept out of `read_loose` on purpose (#1342): one value is
// never read month-first, because each value is judged on its own and the
// common reading of `03/05/2009` is day-first. Only a column whose every value
// reads one of these ways, and none of which could be day-first, is read
// month-first, and only by a risky fix ([`DateColumn::month_first_rewrites`]).
const MONTH_FIRST: &[Form] = &[
    form("%m/%d/%y %H:%M:%S", "mm/dd/yy hh:mm:ss", MonthFirstNumeric),
    form("%m/%d/%y %H:%M", "mm/dd/yy hh:mm", MonthFirstNumeric),
    form(
        "%m/%d/%Y %H:%M:%S",
        "mm/dd/yyyy hh:mm:ss",
        MonthFirstNumeric,
    ),
    form("%m/%d/%Y %H:%M", "mm/dd/yyyy hh:mm", MonthFirstNumeric),
    form(
        "%m-%d-%Y %H:%M:%S",
        "mm-dd-yyyy hh:mm:ss",
        MonthFirstNumeric,
    ),
    form("%m-%d-%Y %H:%M", "mm-dd-yyyy hh:mm", MonthFirstNumeric),
    form("%m/%d/%y", "mm/dd/yy", MonthFirstNumeric),
    form("%m/%d/%Y", "mm/dd/yyyy", MonthFirstNumeric),
    form("%m-%d-%y", "mm-dd-yy", MonthFirstNumeric),
    form("%m-%d-%Y", "mm-dd-yyyy", MonthFirstNumeric),
    form("%m.%d.%y", "mm.dd.yy", MonthFirstNumeric),
    form("%m.%d.%Y", "mm.dd.yyyy", MonthFirstNumeric),
];

/// `s` read through one form, with or without a time as the form has one.
fn read_as(s: &str, f: &Form) -> Option<NaiveDateTime> {
    if f.pattern.contains("%H") {
        NaiveDateTime::parse_from_str(s, f.pattern).ok()
    } else {
        NaiveDate::parse_from_str(s, f.pattern)
            .ok()?
            .and_hms_opt(0, 0, 0)
    }
}

/// `s` read month-first, and the [`MONTH_FIRST`] form that matched.
fn read_month_first(s: &str) -> Option<(NaiveDateTime, &'static Form)> {
    MONTH_FIRST
        .iter()
        .find_map(|f| read_as(s, f).map(|dt| (dt, f)))
}

/// Read a date that failed Rule 8 by trying the common layouts, reporting
/// which [`Form`] matched. A slash, dash or dotted numeric date is read
/// day-first. chrono validates the fields, so an impossible date (month 13,
/// day 32) reads as nothing: no rewrite is ever offered for a value that is no
/// real date.
fn read_loose(s: &str) -> Option<(NaiveDateTime, &'static Form)> {
    for f in WITH_TIME {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, f.pattern) {
            return Some((dt, f));
        }
    }
    for f in DATE_ONLY {
        if let Ok(d) = NaiveDate::parse_from_str(s, f.pattern) {
            return Some((d.and_hms_opt(0, 0, 0)?, f));
        }
    }
    None
}

/// Whether reading this date day-first is a GUESS: it came from a numeric
/// day-first layout, `day <= 12` (the day could equally be a month) and
/// `day != month` (swapping them names a *different* date). A `day > 12`
/// forces day-first; `day == month` is the same date either way; year-first
/// and spelled-month layouts are never transposable.
fn is_ambiguous(layout: DateLayout, day: u32, month: u32) -> bool {
    layout == DateLayout::DayFirstNumeric && day <= 12 && day != month
}

/// `dt` written the way `unit` declares, or `None` when `unit` is not one this
/// module repairs towards: a run of field letters of the wrong length, a
/// timezone part, or no full date (year, month and day).
fn write_as(unit: &str, dt: NaiveDateTime) -> Option<String> {
    use std::fmt::Write;
    let mut out = String::with_capacity(unit.len());
    let mut u = unit.chars().peekable();
    let (mut year, mut month, mut day, mut seen_hh) = (false, false, false, false);
    while let Some(c) = u.next() {
        if !matches!(c, 'y' | 'm' | 'd' | 'h' | 's') {
            if matches!(c, 'Z' | '+') {
                return None;
            }
            out.push(c);
            continue;
        }
        let mut n = 1usize;
        while u.peek() == Some(&c) {
            u.next();
            n += 1;
        }
        // `mm` is the month until an `hh` has been seen and the minute after,
        // as Rule 8's own lexer reads it.
        let v = match (c, n) {
            ('y', 4) => {
                year = true;
                u32::try_from(dt.year()).ok()?
            }
            ('y', 2) => {
                year = true;
                u32::try_from(dt.year().rem_euclid(100)).ok()?
            }
            ('m', 2) if seen_hh => dt.minute(),
            ('m', 2) => {
                month = true;
                dt.month()
            }
            ('d', 2) => {
                day = true;
                dt.day()
            }
            ('h', 2) => {
                seen_hh = true;
                dt.hour()
            }
            ('s', 2) => dt.second(),
            _ => return None,
        };
        // Writing into a String cannot fail.
        let _ = write!(out, "{v:0n$}");
    }
    (year && month && day).then_some(out)
}

/// `dt` rewritten into `unit`, accepted only when Rule 8 passes the result and
/// it reads back as `dt`. That second half is what refuses a lossy rewrite: a
/// value with a time under a date-only UNIT, or a year a two-digit UNIT would
/// read back as another century.
fn rewritten(unit: &str, dt: NaiveDateTime) -> Option<String> {
    let out = write_as(unit, dt)?;
    (dt_conforms(&out, unit) && dt_moment(&out, unit) == Some(dt)).then_some(out)
}

/// An ISO date or datetime (`2009-02-18`, `2009-02-18T14:30:00`, as Arrow
/// writes a typed temporal cell) written in the layout `unit` declares:
/// `("2009-02-18", "dd/mm/yyyy")` gives `Some("18/02/2009")`.
///
/// `None` when `unit` is not a layout the date repairs write towards, or when
/// the result would lose something: it is accepted only when Rule 8 passes it
/// and it reads back as the same moment, so a real time under a date-only
/// UNIT is refused. A value carrying a timezone is not read.
///
/// The emit path's way into the date repairs' own writer (#1448), so a typed
/// date leaving through a build is spelled by the same layout knowledge, never
/// a second copy of it.
#[must_use]
pub fn iso_dt_in_unit_layout(iso: &str, unit: &str) -> Option<String> {
    let dt = NaiveDateTime::parse_from_str(iso, "%Y-%m-%dT%H:%M:%S%.f")
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(iso, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
        })?;
    rewritten(unit.trim(), dt)
}

/// How one value that fails Rule 8 reads.
#[derive(Debug)]
pub(crate) enum Reading {
    /// A real date in another written form.
    Other {
        form: &'static Form,
        /// Day and month could be swapped and still name a date.
        ambiguous: bool,
        /// The value in the declared format, when that loses nothing.
        rewritten: Option<String>,
    },
    /// No real date in any reading. Never changed, at either tier.
    Unreadable,
}

/// One non-blank value of a `DT` column that fails Rule 8.
#[derive(Debug)]
pub(crate) struct OddDate<'a> {
    pub(crate) line: u32,
    pub(crate) value: &'a str,
    pub(crate) reading: Reading,
}

/// What a column that departs from its UNIT looks like as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    /// Every non-blank value shares one other form. `certain` when none of
    /// them needs day and month guessed.
    Uniform { form: &'static Form, certain: bool },
    /// Every non-blank value reads in one month-first form, and at least one
    /// reads no other way: its second number is above 12, so it cannot be a
    /// month (#1342). `unsure` counts the values whose second number is 12 or
    /// less, any of which could be day-first; the column is read month-first
    /// only when there are none.
    MonthFirst { form: &'static Form, unsure: usize },
    /// Anything else: some values follow the UNIT, or the odd ones differ
    /// among themselves, or one is no date at all.
    Mixed,
}

/// One `DT` column with at least one value that fails Rule 8, under a UNIT
/// this module repairs towards.
pub(crate) struct DateColumn<'a> {
    pub(crate) code: &'a str,
    pub(crate) group: &'a ParsedGroup,
    pub(crate) ci: usize,
    pub(crate) heading: &'a str,
    /// The UNIT cell as written.
    pub(crate) unit: &'a str,
    /// Non-blank values in the column. Blanks are not judged.
    pub(crate) total: usize,
    /// The values that fail Rule 8, in row order.
    pub(crate) odd: Vec<OddDate<'a>>,
    pub(crate) shape: Shape,
}

impl DateColumn<'_> {
    /// Whether every odd value can be written in the declared format.
    pub(crate) fn rewritable(&self) -> bool {
        self.odd.iter().all(|o| {
            matches!(
                o.reading,
                Reading::Other {
                    rewritten: Some(_),
                    ..
                }
            )
        })
    }

    /// The values written as the declared UNIT, in row order, reading each
    /// month-first: only for a month-first column with no value that could be
    /// day-first, and only when every value can be written without loss. No
    /// UNIT is ever offered for these values instead ([`Self::unit_of_values`]):
    /// a typed read does not take a month-first UNIT.
    pub(crate) fn month_first_rewrites(&self) -> Option<Vec<String>> {
        let Shape::MonthFirst { form, unsure: 0 } = self.shape else {
            return None;
        };
        self.odd
            .iter()
            .map(|o| read_as(o.value.trim(), form).and_then(|dt| rewritten(self.unit, dt)))
            .collect()
    }

    /// The UNIT that would declare the values as they stand: only for a
    /// uniform column, in a numeric form, where Rule 8 then passes every value
    /// (a value short of its zero padding reads loosely but would still fail).
    pub(crate) fn unit_of_values(&self) -> Option<&'static str> {
        let Shape::Uniform { form, .. } = self.shape else {
            return None;
        };
        (form.layout != DateLayout::TextualMonth
            && form.name != self.unit.trim()
            && self.odd.iter().all(|o| dt_conforms(o.value, form.name)))
        .then_some(form.name)
    }
}

/// Every `DT` column of `parsed` that departs from its declared UNIT, in file
/// order. A column Rule 8 passes whole is not returned, and neither is one
/// whose UNIT is out of scope (see the module doc).
pub(crate) fn date_columns(parsed: &ParsedFile) -> Vec<DateColumn<'_>> {
    // Any real date at midnight: a UNIT that cannot carry it back unchanged
    // names no full date, or is one Rule 8 itself does not recognise.
    let probe = NaiveDate::from_ymd_opt(2001, 2, 13).and_then(|d| d.and_hms_opt(0, 0, 0));
    let mut out = Vec::new();
    for code in &parsed.group_order {
        let g = &parsed.groups[code];
        if g.type_line.is_none() {
            continue;
        }
        for (ci, ty) in g.types.iter().enumerate() {
            if ty.trim() != "DT" {
                continue;
            }
            let unit = g.units.get(ci).map_or("", String::as_str);
            if unit.is_empty() || probe.and_then(|p| rewritten(unit, p)).is_none() {
                continue;
            }
            let mut total = 0usize;
            let mut odd = Vec::new();
            for row in &g.rows {
                let Some(v) = g.value_at(row, ci) else {
                    continue;
                };
                if v.is_empty() {
                    continue;
                }
                total += 1;
                if dt_conforms(v, unit) {
                    continue;
                }
                let reading = match read_loose(v.trim()) {
                    Some((dt, form)) => Reading::Other {
                        form,
                        ambiguous: is_ambiguous(form.layout, dt.day(), dt.month()),
                        rewritten: rewritten(unit, dt),
                    },
                    None => Reading::Unreadable,
                };
                odd.push(OddDate {
                    line: row.line,
                    value: v,
                    reading,
                });
            }
            let Some(first) = odd.first() else {
                continue;
            };
            let shape = match first.reading {
                Reading::Other { form, .. }
                    if odd.len() == total
                        && odd.iter().all(
                            |o| matches!(o.reading, Reading::Other { form: f, .. } if f == form),
                        ) =>
                {
                    Shape::Uniform {
                        form,
                        certain: !odd.iter().any(|o| {
                            matches!(
                                o.reading,
                                Reading::Other {
                                    ambiguous: true,
                                    ..
                                }
                            )
                        }),
                    }
                }
                _ if odd.len() == total => month_first(&odd).unwrap_or(Shape::Mixed),
                _ => Shape::Mixed,
            };
            out.push(DateColumn {
                code,
                group: g,
                ci,
                heading: g.headings.get(ci).map_or("", String::as_str),
                unit,
                total,
                odd,
                shape,
            });
        }
    }
    out
}

/// [`Shape::MonthFirst`] for a column whose every value is odd, when each
/// reads in one month-first form and at least one could be nothing else.
fn month_first(odd: &[OddDate<'_>]) -> Option<Shape> {
    let mut form = None;
    let mut unsure = 0usize;
    for o in odd {
        let (dt, f) = read_month_first(o.value.trim())?;
        if *form.get_or_insert(f) != f {
            return None;
        }
        unsure += usize::from(dt.day() <= 12);
    }
    let form = form?;
    (unsure < odd.len()).then_some(Shape::MonthFirst { form, unsure })
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// FYI: one note per `DT` column that departs from its declared UNIT, saying
/// what the column looks like and what a fix would do about it (O-62).
///
/// Four variants, by [`Shape`]: every value shares another form and reads
/// with certainty; every value shares another form but day and month cannot
/// be told apart; the column looks month-first; some values are off. Rule 8's own errors, one per value, are
/// untouched: this adds the reading of the column they do not give. Laterite
/// only, and an FYI, so it moves no verdict and no error count.
// `ci` is a column index within one group, bounded far below u32::MAX.
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn note(parsed: &ParsedFile, include_fyi: bool, found: &mut impl Sink) {
    if !include_fyi {
        return;
    }
    for col in date_columns(parsed) {
        let (code, heading, unit) = (col.code, col.heading, col.unit);
        let n = col.total;
        let all = if n == 1 {
            "its 1 value is".to_string()
        } else {
            format!("all {n} values are")
        };
        let desc = match col.shape {
            Shape::Uniform { form, certain } => {
                let name = form.name;
                let flip = col.unit_of_values().map(|to| {
                    // The option is named in words, not in one surface's spelling:
                    // this text is shown by Python, Node, the CLI and the browser.
                    format!(
                        "a risky fix with the date-mismatch option set to \"unit\" changes the \
                         UNIT to {to}"
                    )
                });
                if certain {
                    let routes = match (col.rewritable(), flip) {
                        (true, Some(f)) => {
                            format!("A fix rewrites the values as {unit}; {f} instead.")
                        }
                        (true, None) => format!("A fix rewrites the values as {unit}."),
                        (false, Some(f)) => {
                            format!("The values cannot be written as {unit} without loss; {f}.")
                        }
                        (false, None) => "Left for review.".to_string(),
                    };
                    format!(
                        "{code}.{heading}: {all} written as {name} but the UNIT declares {unit}. \
                         {routes}"
                    )
                } else {
                    let unsure = col
                        .odd
                        .iter()
                        .filter(|o| {
                            matches!(
                                o.reading,
                                Reading::Other {
                                    ambiguous: true,
                                    ..
                                }
                            )
                        })
                        .count();
                    let routes = match (col.rewritable(), flip) {
                        (true, Some(f)) => format!(
                            "A risky fix rewrites the values as {unit}, reading each day-first; \
                             {f} instead."
                        ),
                        (true, None) => format!(
                            "A risky fix rewrites the values as {unit}, reading each day-first."
                        ),
                        (false, Some(f)) => {
                            let mut f = f;
                            f[..1].make_ascii_uppercase();
                            format!("{f}.")
                        }
                        (false, None) => "Left for review.".to_string(),
                    };
                    format!(
                        "{code}.{heading}: {all} written as {name} but the UNIT declares {unit}, \
                         and day and month cannot be told apart in {unsure} of them, so a plain \
                         fix leaves them. {routes}"
                    )
                }
            }
            Shape::MonthFirst { form, unsure } => {
                // The one case read from the column rather than from each
                // value, so the note says what the column looks like and that
                // only a risky fix acts on it (#1342).
                let route = if unsure > 0 {
                    format!(
                        "The column looks month-first, but {unsure} of them could be read \
                         day-first, so no fix reads it month-first. Left for review."
                    )
                } else if col.month_first_rewrites().is_some() {
                    format!(
                        "The column looks month-first: no value can be read day-first. A plain \
                         fix leaves them; a risky fix rewrites the values as {unit}, reading \
                         each month-first."
                    )
                } else {
                    format!(
                        "The column looks month-first: no value can be read day-first. The \
                         values cannot be written as {unit} without loss. Left for review."
                    )
                };
                format!(
                    "{code}.{heading}: {all} written as {} but the UNIT declares {unit}. {route}",
                    form.name
                )
            }
            Shape::Mixed => {
                // Counted per form in first-seen order; a column has a handful
                // of forms at most, so a list beats a map here.
                let mut forms: Vec<(&str, usize)> = Vec::new();
                let (mut unreadable, mut readable) = (0usize, 0usize);
                for o in &col.odd {
                    match &o.reading {
                        Reading::Other {
                            form, rewritten, ..
                        } => {
                            readable += usize::from(rewritten.is_some());
                            match forms.iter_mut().find(|(name, _)| *name == form.name) {
                                Some((_, k)) => *k += 1,
                                None => forms.push((form.name, 1)),
                            }
                        }
                        Reading::Unreadable => unreadable += 1,
                    }
                }
                let mut parts: Vec<String> = forms
                    .iter()
                    .map(|(name, k)| format!("{k} written as {name}"))
                    .collect();
                if unreadable > 0 {
                    parts.push(format!("{unreadable} not readable as a date"));
                }
                let k = col.odd.len();
                let route = if readable == 0 {
                    "Left for review.".to_string()
                } else {
                    format!(
                        "Left for review; a risky fix rewrites the {readable} it can write as \
                         {unit}."
                    )
                };
                format!(
                    "{code}.{heading}: {k} of {n} value{} do{} not follow the declared UNIT \
                     {unit} ({}). {route}",
                    plural(n),
                    if k == 1 { "es" } else { "" },
                    parts.join(", "),
                )
            }
        };
        add_at(
            found,
            RULE_8_FYI,
            col.group.unit_line,
            code,
            desc,
            Location {
                target: Target::Heading,
                field_index: Some(col.ci as u32),
                heading: Some(heading.to_string()),
                ..Default::default()
            },
            Severity::Fyi,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CheckOptions;
    use crate::dict::{Dictionary, FALLBACK};
    use crate::parse::parse_str;

    fn at(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(year, month, day)
            .and_then(|d| d.and_hms_opt(hour, min, sec))
            .expect("a real moment")
    }

    /// One group, one `DT` column under `unit`, one DATA row per value.
    fn column(unit: &str, values: &[&str]) -> String {
        let mut s = format!(
            "\"GROUP\",\"TEST\"\r\n\"HEADING\",\"TEST_DATE\"\r\n\"UNIT\",\"{unit}\"\r\n\
             \"TYPE\",\"DT\"\r\n"
        );
        for v in values {
            // Writing into a String cannot fail.
            let _ = std::fmt::Write::write_fmt(&mut s, format_args!("\"DATA\",\"{v}\"\r\n"));
        }
        s
    }

    fn notes(src: &str) -> Vec<String> {
        let parsed = parse_str(src).expect("fixture parses");
        let dict = Dictionary::bundled(FALLBACK);
        let opts = CheckOptions {
            include_fyi: true,
            ..Default::default()
        };
        let mut found = crate::findings::Collector::new(None);
        crate::rules::run_all(&parsed, &dict, &opts, &mut found);
        found
            .finish()
            .findings
            .get(RULE_8_FYI)
            .map(|v| v.iter().map(|f| f.desc.clone()).collect())
            .unwrap_or_default()
    }

    fn shape_of(src: &str) -> Option<Shape> {
        let parsed = parse_str(src).expect("fixture parses");
        date_columns(&parsed).first().map(|c| c.shape)
    }

    #[test]
    fn a_date_is_written_the_way_any_full_date_unit_declares() {
        let dt = at(2009, 2, 18, 13, 45, 7);
        let day = at(2009, 2, 18, 0, 0, 0);
        assert_eq!(rewritten("yyyy-mm-dd", day).as_deref(), Some("2009-02-18"));
        assert_eq!(rewritten("dd/mm/yyyy", day).as_deref(), Some("18/02/2009"));
        assert_eq!(rewritten("mm/dd/yyyy", day).as_deref(), Some("02/18/2009"));
        assert_eq!(rewritten("dd.mm.yy", day).as_deref(), Some("18.02.09"));
        // `mm` after `hh` is the minute, as Rule 8's lexer reads it.
        assert_eq!(
            rewritten("yyyy-mm-ddThh:mm:ss", dt).as_deref(),
            Some("2009-02-18T13:45:07")
        );
        assert_eq!(
            rewritten("yyyy-mm-ddThh:mm", at(2009, 2, 18, 13, 45, 0)).as_deref(),
            Some("2009-02-18T13:45")
        );
        // A date with no time under a UNIT that has one is written at midnight.
        assert_eq!(
            rewritten("yyyy-mm-ddThh:mm", day).as_deref(),
            Some("2009-02-18T00:00")
        );
    }

    #[test]
    fn a_rewrite_that_would_lose_something_is_refused() {
        // A time under a date-only UNIT.
        assert_eq!(rewritten("yyyy-mm-dd", at(2009, 2, 18, 13, 45, 0)), None);
        // Seconds under a UNIT that stops at minutes.
        assert_eq!(
            rewritten("yyyy-mm-ddThh:mm", at(2009, 2, 18, 13, 45, 7)),
            None
        );
        // 1965 under `yy` reads back as 2065.
        assert_eq!(rewritten("dd/mm/yy", at(1965, 2, 18, 0, 0, 0)), None);
    }

    #[test]
    fn units_out_of_scope_are_never_written() {
        let day = at(2009, 2, 18, 0, 0, 0);
        for unit in [
            "",
            "yyyy",
            "yyyy-mm",
            "hh:mm",
            "hh:mm:ss",
            "yyyy-mm-ddThh:mmZ(+hh:mm)",
            "yyy-mm-dd",
            "yyyy-m-dd",
            "notaunit",
        ] {
            assert_eq!(rewritten(unit, day), None, "{unit:?}");
        }
        // And such a column is not reported on at all.
        assert!(shape_of(&column("yyyy-mm", &["18/02/2009"])).is_none());
        assert!(shape_of(&column("", &["18/02/2009"])).is_none());
        assert!(notes(&column("yyyy-mm", &["18/02/2009"])).is_empty());
    }

    #[test]
    fn loose_reading_names_the_form_and_refuses_what_is_no_date() {
        let name = |s: &str| read_loose(s).map(|(_, f)| f.name);
        assert_eq!(name("18/08/2020"), Some("dd/mm/yyyy"));
        assert_eq!(name("18/08/20"), Some("dd/mm/yy"));
        assert_eq!(name("1-Feb-2020"), Some("dd-Mon-yyyy"));
        assert_eq!(name("18/08/2020 13:45:00"), Some("dd/mm/yyyy hh:mm:ss"));
        assert_eq!(name("2020-08-18"), Some("yyyy-mm-dd"));
        assert_eq!(name("2009-18-02"), None);
        assert_eq!(name("32/01/2020"), None);
        assert_eq!(name("notadate"), None);
        assert_eq!(name(""), None);
        assert_eq!(
            read_loose("18/08/20").map(|(d, _)| d),
            Some(at(2020, 8, 18, 0, 0, 0))
        );
    }

    #[test]
    fn is_ambiguous_predicate() {
        assert!(is_ambiguous(DayFirstNumeric, 5, 6)); // both ≤12, differ
        assert!(is_ambiguous(DayFirstNumeric, 1, 2));
        assert!(!is_ambiguous(DayFirstNumeric, 18, 8)); // day > 12 → forced
        assert!(!is_ambiguous(DayFirstNumeric, 5, 5)); // day == month → same date
        assert!(!is_ambiguous(YearFirst, 1, 8)); // year-first never transposable
        assert!(!is_ambiguous(TextualMonth, 1, 2)); // spelled month never
    }

    #[test]
    fn a_column_is_uniform_only_when_every_value_shares_one_other_form() {
        let uniform = |certain| {
            Some(Shape::Uniform {
                form: &DATE_ONLY[1],
                certain,
            })
        };
        // Each day above 12: certain.
        assert_eq!(
            shape_of(&column("yyyy-mm-dd", &["18/02/2009", "25/12/2010"])),
            uniform(true)
        );
        // Blanks are not judged.
        assert_eq!(
            shape_of(&column("yyyy-mm-dd", &["18/02/2009", "", "25/12/2010"])),
            uniform(true)
        );
        // No day above 12 anywhere, and the in-between column: not certain.
        assert_eq!(
            shape_of(&column("yyyy-mm-dd", &["05/06/2009", "01/02/2010"])),
            uniform(false)
        );
        assert_eq!(
            shape_of(&column("yyyy-mm-dd", &["18/02/2009", "01/02/2010"])),
            uniform(false)
        );
        // One value follows the UNIT, two forms, or one value is no date: mixed.
        for values in [
            &["2009-02-18", "18/02/2009"][..],
            &["18/02/2009", "18-02-2009"],
            &["18/02/2009", "2009-18-02"],
        ] {
            assert_eq!(
                shape_of(&column("yyyy-mm-dd", values)),
                Some(Shape::Mixed),
                "{values:?}"
            );
        }
        // A column Rule 8 passes whole is not returned.
        assert_eq!(shape_of(&column("yyyy-mm-dd", &["2009-02-18", ""])), None);
    }

    #[test]
    fn a_column_looks_month_first_only_when_every_value_reads_so_and_one_must() {
        let month_first = |unsure| {
            Some(Shape::MonthFirst {
                form: &MONTH_FIRST[7],
                unsure,
            })
        };
        // Every second number above 12.
        assert_eq!(
            shape_of(&column("yyyy-mm-dd", &["02/18/2009", "", "03/25/2009"])),
            month_first(0)
        );
        // One value could be day-first.
        assert_eq!(
            shape_of(&column("yyyy-mm-dd", &["02/18/2009", "03/05/2009"])),
            month_first(1)
        );
        // No value needs month-first: that is the day-first column, unchanged.
        assert_eq!(
            shape_of(&column("yyyy-mm-dd", &["03/05/2009", "01/02/2010"])),
            Some(Shape::Uniform {
                form: &DATE_ONLY[1],
                certain: false
            })
        );
        // A value follows the UNIT, a value is day-first only, or two forms.
        for values in [
            &["2009-03-01", "02/18/2009"][..],
            &["18/02/2009", "02/18/2009"],
            &["02/18/2009", "03-25-2009"],
        ] {
            assert_eq!(
                shape_of(&column("yyyy-mm-dd", values)),
                Some(Shape::Mixed),
                "{values:?}"
            );
        }
        // One value on its own is never read month-first.
        assert_eq!(read_loose("02/18/2009"), None);
    }

    #[test]
    fn the_month_first_note_says_what_the_column_looks_like() {
        assert_eq!(
            notes(&column("yyyy-mm-dd", &["02/18/2009", "03/25/2009"])),
            [
                "TEST.TEST_DATE: all 2 values are written as mm/dd/yyyy but the UNIT declares \
                 yyyy-mm-dd. The column looks month-first: no value can be read day-first. A \
                 plain fix leaves them; a risky fix rewrites the values as yyyy-mm-dd, reading \
                 each month-first."
            ]
        );
        assert_eq!(
            notes(&column(
                "yyyy-mm-dd",
                &["02/18/2009", "03/25/2009", "03/05/2009"]
            )),
            [
                "TEST.TEST_DATE: all 3 values are written as mm/dd/yyyy but the UNIT declares \
                 yyyy-mm-dd. The column looks month-first, but 1 of them could be read \
                 day-first, so no fix reads it month-first. Left for review."
            ]
        );
        assert_eq!(
            notes(&column("yyyy-mm-dd", &["02/18/2009 13:45"])),
            [
                "TEST.TEST_DATE: its 1 value is written as mm/dd/yyyy hh:mm but the UNIT \
                 declares yyyy-mm-dd. The column looks month-first: no value can be read \
                 day-first. The values cannot be written as yyyy-mm-dd without loss. Left for \
                 review."
            ]
        );
        // Mixed with values that follow the UNIT: the mixed note, unchanged.
        assert_eq!(
            notes(&column("yyyy-mm-dd", &["2009-03-01", "02/18/2009"])),
            [
                "TEST.TEST_DATE: 1 of 2 values does not follow the declared UNIT yyyy-mm-dd \
                 (1 not readable as a date). Left for review."
            ]
        );
    }

    #[test]
    fn a_month_first_column_moves_no_rule_8_error() {
        for values in [
            &["02/18/2009", "", "03/25/2009"][..],
            &["02/18/2009", "03/05/2009"],
        ] {
            let src = column("yyyy-mm-dd", values);
            let parsed = parse_str(&src).expect("fixture parses");
            let dict = Dictionary::bundled(FALLBACK);
            let run = |fyi: bool| {
                let opts = CheckOptions {
                    include_fyi: fyi,
                    ..Default::default()
                };
                let mut found = crate::findings::Collector::new(None);
                crate::rules::run_all(&parsed, &dict, &opts, &mut found);
                found.finish().findings
            };
            let (with, without) = (run(true), run(false));
            assert_eq!(with.get(RULE_8_FYI).map(Vec::len), Some(1), "{values:?}");
            assert_eq!(
                with.get("AGS Format Rule 8").map(Vec::len),
                Some(2),
                "{values:?}"
            );
            assert_eq!(
                without.get("AGS Format Rule 8").map(Vec::len),
                Some(2),
                "{values:?}"
            );
        }
    }

    #[test]
    fn the_unit_of_the_values_is_offered_only_when_rule_8_would_then_pass() {
        let unit_of = |unit: &str, values: &[&str]| {
            let src = column(unit, values);
            let parsed = parse_str(&src).expect("fixture parses");
            date_columns(&parsed)
                .first()
                .and_then(DateColumn::unit_of_values)
        };
        assert_eq!(
            unit_of("yyyy-mm-dd", &["18/02/2009", "05/06/2010"]),
            Some("dd/mm/yyyy")
        );
        assert_eq!(
            unit_of("dd/mm/yyyy", &["2009-02-18T10:30"]),
            Some("yyyy-mm-ddThh:mm")
        );
        // A spelled month has no UNIT that declares it.
        assert_eq!(unit_of("yyyy-mm-dd", &["1-Feb-2020"]), None);
        // Read loosely, but short of the zero padding the UNIT would demand.
        assert_eq!(unit_of("yyyy-mm-dd", &["8/2/2009"]), None);
        // Mixed.
        assert_eq!(unit_of("yyyy-mm-dd", &["2009-02-18", "18/02/2009"]), None);
    }

    #[test]
    fn each_note_appears_once_per_column_in_its_case_and_never_on_a_clean_one() {
        // Clean.
        assert!(notes(&column("yyyy-mm-dd", &["2009-02-18", "", "2010-12-25"])).is_empty());

        // (a) every value shares another form and reads with certainty.
        let a = notes(&column("yyyy-mm-dd", &["18/02/2009", "25/12/2010"]));
        assert_eq!(
            a,
            [
                "TEST.TEST_DATE: all 2 values are written as dd/mm/yyyy but the UNIT declares \
              yyyy-mm-dd. A fix rewrites the values as yyyy-mm-dd; a risky fix with \
              the date-mismatch option set to \"unit\" changes the UNIT to dd/mm/yyyy instead."
            ]
        );

        // (b) day and month cannot be told apart.
        let b = notes(&column("yyyy-mm-dd", &["05/06/2009", "18/02/2010"]));
        assert_eq!(
            b,
            [
                "TEST.TEST_DATE: all 2 values are written as dd/mm/yyyy but the UNIT declares \
              yyyy-mm-dd, and day and month cannot be told apart in 1 of them, so a plain fix \
              leaves them. A risky fix rewrites the values as yyyy-mm-dd, reading each \
              day-first; a risky fix with the date-mismatch option set to \"unit\" changes the UNIT to \
              dd/mm/yyyy instead."
            ]
        );

        // (c) some values are off: how many, which forms, left for review.
        let c = notes(&column(
            "yyyy-mm-dd",
            &[
                "2009-02-18",
                "18/02/2009",
                "19/02/2009",
                "2009-18-02",
                "1-Feb-2020",
            ],
        ));
        assert_eq!(
            c,
            [
                "TEST.TEST_DATE: 4 of 5 values do not follow the declared UNIT yyyy-mm-dd \
              (2 written as dd/mm/yyyy, 1 written as dd-Mon-yyyy, 1 not readable as a date). \
              Left for review; a risky fix rewrites the 3 it can write as yyyy-mm-dd."
            ]
        );
    }

    #[test]
    fn the_note_says_only_what_a_fix_can_do() {
        // A single value, in a form no UNIT declares: no unit route.
        assert_eq!(
            notes(&column("yyyy-mm-dd", &["1-Feb-2020"])),
            [
                "TEST.TEST_DATE: its 1 value is written as dd-Mon-yyyy but the UNIT declares \
              yyyy-mm-dd. A fix rewrites the values as yyyy-mm-dd."
            ]
        );
        // Times under a date-only UNIT: the values cannot move, the UNIT can.
        assert_eq!(
            notes(&column("yyyy-mm-dd", &["2009-02-18T10:30"])),
            [
                "TEST.TEST_DATE: its 1 value is written as yyyy-mm-ddThh:mm but the UNIT declares \
              yyyy-mm-dd. The values cannot be written as yyyy-mm-dd without loss; a risky fix \
              with the date-mismatch option set to \"unit\" changes the UNIT to yyyy-mm-ddThh:mm."
            ]
        );
        // Nothing readable among the odd values: review only.
        assert_eq!(
            notes(&column("yyyy-mm-dd", &["2009-02-18", "2009-18-02"])),
            [
                "TEST.TEST_DATE: 1 of 2 values does not follow the declared UNIT yyyy-mm-dd \
              (1 not readable as a date). Left for review."
            ]
        );
    }

    #[test]
    fn the_note_is_an_fyi_on_the_unit_row_and_off_without_fyi() {
        let src = column("yyyy-mm-dd", &["18/02/2009"]);
        let parsed = parse_str(&src).expect("fixture parses");
        let dict = Dictionary::bundled(FALLBACK);
        let run = |fyi: bool| {
            let opts = CheckOptions {
                include_fyi: fyi,
                ..Default::default()
            };
            let mut found = crate::findings::Collector::new(None);
            crate::rules::run_all(&parsed, &dict, &opts, &mut found);
            found.finish().findings
        };
        let with = run(true);
        let f = &with.get(RULE_8_FYI).expect("the note")[0];
        assert_eq!(f.line, Some(3));
        assert_eq!(f.location.target, Target::Heading);
        assert_eq!(f.location.heading.as_deref(), Some("TEST_DATE"));
        assert_eq!(f.severity, Severity::Fyi);
        // Rule 8's own error is there either way, one per value.
        let without = run(false);
        assert!(!without.contains_key(RULE_8_FYI));
        assert_eq!(
            with.get("AGS Format Rule 8").map(Vec::len),
            without.get("AGS Format Rule 8").map(Vec::len)
        );
        assert_eq!(without.get("AGS Format Rule 8").map(Vec::len), Some(1));
    }
}
