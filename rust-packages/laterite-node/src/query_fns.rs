//! The napi side of `laterite_ags4_core::query` (#1444): Node values in, the
//! core's answers out, in Node's syntax.
//!
//! `AgsQuery` keeps its builder state and its engine; every rule it applies
//! (what a value matches, which column a filter narrows, the statements and
//! the sentences) is the core's, asked through the `Reading` methods here.
//! A value crosses as a `[kind, text]` pair the TypeScript side writes (see
//! `ts/query.ts`), so a `bigint` past 64 bits and a `number` past 2^53 cross
//! without a JavaScript conversion of their own.

use laterite_ags4_core::query::{
    By, FileView, Filter, NAMES_SHOWN, Param, Projection, QueryError, QueryState, Sentence,
    Statement, Syntax, Value, single_result_tables,
};
use napi_derive::napi;

use crate::Reading;

/// A value as the TypeScript side tags it: `null`, `bool` (`true`/`false`),
/// `int` (decimal digits, any length), `float` (`String(n)`, or `inf`, `-inf`,
/// `nan`), `text`, or `other`. An `int` past 64 bits crosses as the float it
/// rounds to, as Python's does.
fn value(tagged: &[String]) -> Value {
    match tagged {
        [kind, _] if kind == "null" => Value::Null,
        [kind, text] if kind == "bool" => Value::Bool(text == "true"),
        [kind, text] if kind == "int" => text
            .parse()
            .map(Value::Int)
            .or_else(|_| text.parse().map(Value::Float))
            .unwrap_or(Value::NotComparable),
        [kind, text] if kind == "float" => text.parse().map_or(Value::NotComparable, Value::Float),
        [kind, text] if kind == "text" => Value::Text(text.clone()),
        _ => Value::NotComparable,
    }
}

/// One `at()` filter of a query, as the TypeScript side holds it.
#[napi(object)]
pub struct QueryFilter {
    pub group: String,
    /// `"_id"`, or absent for the `{group}_ID` key.
    pub by: Option<String>,
    /// Each value as `[kind, text]`.
    pub values: Vec<Vec<String>>,
}

/// A query's builder state, as the TypeScript side holds it.
#[napi(object)]
pub struct QueryBuilderState {
    pub filters: Vec<QueryFilter>,
    pub base: Option<String>,
    pub predicates: Vec<String>,
    pub projection: Option<Vec<String>>,
}

struct State {
    filters: Vec<Filter>,
    base: Option<String>,
    predicates: Vec<String>,
    projection: Option<Vec<String>>,
}

impl State {
    fn from_js(js: QueryBuilderState) -> Self {
        State {
            filters: js
                .filters
                .into_iter()
                .map(|f| Filter {
                    group: f.group,
                    by: if f.by.is_some() { By::Id } else { By::Key },
                    values: f.values.iter().map(|v| value(v)).collect(),
                })
                .collect(),
            base: js.base,
            predicates: js.predicates,
            projection: js.projection,
        }
    }

    fn view(&self) -> QueryState<'_> {
        QueryState {
            filters: &self.filters,
            base: self.base.as_deref(),
            predicates: &self.predicates,
            projection: self.projection.as_deref(),
        }
    }
}

/// The read options a handle's query reads under.
#[napi(object)]
pub struct QueryReadOptions {
    pub recover: bool,
    pub truncate: bool,
    pub content_hash: bool,
}

/// Why the core refused: a sentence (`id` names it, so the TypeScript side
/// picks its error class), or a group that is not (`unknown`) or cannot be
/// (`refused`) a table.
#[napi(object)]
pub struct QueryRefusal {
    pub id: Option<String>,
    pub sentence: Option<String>,
    pub refused: Option<String>,
    pub unknown: Option<String>,
}

fn refusal(e: QueryError) -> QueryRefusal {
    let mut r = QueryRefusal {
        id: None,
        sentence: None,
        refused: None,
        unknown: None,
    };
    match e {
        QueryError::GroupRefused(code) => r.refused = Some(code),
        QueryError::UnknownGroup(code) => r.unknown = Some(code),
        QueryError::Refused { id, sentence } => {
            r.id = Some(id.to_string());
            r.sentence = Some(sentence);
        }
        // Non-exhaustive: an error this binding does not know, in its own words.
        other => r.sentence = Some(format!("{other:?}")),
    }
    r
}

/// One parameter of a statement: `kind` is `text`, `bool`, `bigint`,
/// `double`, or `engine-` and the value's own kind; `value` its text. A
/// number goes over as text and the statement casts it back, because the
/// client picks a number's type from its size.
#[napi(object)]
pub struct QueryParam {
    pub kind: String,
    pub value: String,
}

fn param(p: &Param) -> QueryParam {
    let (kind, value) = match p {
        Param::Text(s) => ("text", s.clone()),
        Param::Bool(b) => ("bool", b.to_string()),
        Param::BigInt(i) => ("bigint", i.to_string()),
        Param::Double(f) => ("double", format!("{f:?}")),
        Param::Engine(Value::Text(s)) => ("engine-text", s.clone()),
        Param::Engine(Value::Bool(b)) => ("engine-bool", b.to_string()),
        Param::Engine(Value::Int(i)) => ("engine-int", i.to_string()),
        Param::Engine(Value::Float(f)) => ("engine-float", format!("{f:?}")),
        // A null, a value that is not comparable, or (non-exhaustive) a kind
        // this binding does not know: bound as nothing.
        _ => ("null", String::new()),
    };
    QueryParam {
        kind: kind.to_string(),
        value,
    }
}

/// A built statement, or why it was refused.
#[napi(object)]
pub struct QueryStatement {
    pub sql: Option<String>,
    pub params: Vec<QueryParam>,
    pub error: Option<QueryRefusal>,
}

fn statement(built: std::result::Result<Statement, QueryError>) -> QueryStatement {
    match built {
        Ok(s) => QueryStatement {
            sql: Some(s.sql),
            params: s.params.iter().map(param).collect(),
            error: None,
        },
        Err(e) => QueryStatement {
            sql: None,
            params: Vec::new(),
            error: Some(refusal(e)),
        },
    }
}

/// The outcome of checking one `at()` call against the file.
#[napi(object)]
pub struct QueryAtCheck {
    pub error: Option<QueryRefusal>,
    pub null_warning: Option<String>,
    /// A group the check had to read that cannot be a table.
    pub refused: Option<String>,
    pub asked: u32,
    pub missing: u32,
    /// The positions of the first missing values a warning names.
    pub shown: Vec<u32>,
    /// The groups whose cells the check read.
    pub read: Vec<String>,
}

/// The related groups of a fan-out query, or why it was refused.
#[napi(object)]
pub struct QueryGroups {
    pub groups: Vec<String>,
    pub error: Option<QueryRefusal>,
}

/// The statement naming the groups a single-result query reads, or why it
/// was refused.
#[napi(object)]
pub struct QueryTables {
    pub sql: Option<String>,
    pub error: Option<QueryRefusal>,
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl Reading {
    fn query_view(&self, opts: &QueryReadOptions) -> FileView<'_> {
        FileView::new(
            &self.parsed,
            &self.recovered,
            self.only.as_deref(),
            self.typing,
        )
        .with_options(opts.recover, opts.truncate, opts.content_hash)
    }
}

#[napi]
impl Reading {
    /// Check one `at(group, values, { by })` call against the file (the
    /// core's rules). `literal` and `byLiteral` are the group and `by` as
    /// Node writes them; `by` is `undefined`, `"_id"`, or anything else,
    /// which is refused.
    #[napi]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    #[allow(clippy::too_many_arguments)] // napi boundary: one positional per JS value
    pub fn query_at(
        &self,
        group: String,
        literal: String,
        by: Option<String>,
        by_defined: bool,
        by_literal: String,
        values: Vec<Vec<String>>,
        opts: QueryReadOptions,
    ) -> QueryAtCheck {
        let mut out = QueryAtCheck {
            error: None,
            null_warning: None,
            refused: None,
            asked: 0,
            missing: 0,
            shown: Vec::new(),
            read: Vec::new(),
        };
        let by = match (by_defined, by.as_deref()) {
            (false, _) => By::Key,
            (true, Some("_id")) => By::Id,
            _ => {
                let s = Sentence::BadBy {
                    literal: &by_literal,
                };
                out.error = Some(QueryRefusal {
                    id: Some(s.id().to_string()),
                    sentence: Some(s.render(Syntax::Node)),
                    refused: None,
                    unknown: None,
                });
                return out;
            }
        };
        let values: Vec<Value> = values.iter().map(|v| value(v)).collect();
        match self
            .query_view(&opts)
            .check_at(&group, &literal, by, &values, Syntax::Node)
        {
            Ok(c) => {
                out.null_warning = c.null_warning;
                out.refused = c.refused;
                out.asked = count(c.asked);
                out.missing = count(c.missing.len());
                out.shown = c
                    .missing
                    .iter()
                    .take(NAMES_SHOWN)
                    .map(|&i| count(i))
                    .collect();
                out.read = c.read;
            }
            Err(e) => out.error = Some(refusal(e)),
        }
        out
    }

    /// The related groups of a fan-out query.
    #[napi]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    pub fn query_groups(&self, state: QueryBuilderState, opts: QueryReadOptions) -> QueryGroups {
        let state = State::from_js(state);
        match self
            .query_view(&opts)
            .related_groups(&state.view(), Syntax::Node)
        {
            Ok(groups) => QueryGroups {
                groups,
                error: None,
            },
            Err(e) => QueryGroups {
                groups: Vec::new(),
                error: Some(refusal(e)),
            },
        }
    }

    /// The statement reading `code` of a fan-out query, without its
    /// `_id` / `_parent_id`.
    #[napi]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    pub fn query_fanout(
        &self,
        code: String,
        state: QueryBuilderState,
        opts: QueryReadOptions,
    ) -> QueryStatement {
        let state = State::from_js(state);
        statement(self.query_view(&opts).fanout(
            &code,
            &state.view(),
            Projection::WithoutIds,
            Syntax::Node,
        ))
    }

    /// The statement naming the groups a single-result query reads, for the
    /// client's table-name extraction.
    #[napi]
    pub fn query_tables(&self, state: QueryBuilderState) -> QueryTables {
        let state = State::from_js(state);
        match single_result_tables(&state.view(), Syntax::Node) {
            Ok(sql) => QueryTables {
                sql: Some(sql),
                error: None,
            },
            Err(e) => QueryTables {
                sql: None,
                error: Some(refusal(e)),
            },
        }
    }

    /// The statement a single-result query runs. `columns` are the base's
    /// `[name, engine type]`.
    #[napi]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    pub fn query_single(
        &self,
        state: QueryBuilderState,
        columns: Vec<Vec<String>>,
        opts: QueryReadOptions,
    ) -> QueryStatement {
        let state = State::from_js(state);
        let columns: Vec<(String, String)> = columns
            .into_iter()
            .filter_map(|c| match <[String; 2]>::try_from(c) {
                Ok([name, sql_type]) => Some((name, sql_type)),
                Err(_) => None,
            })
            .collect();
        statement(
            self.query_view(&opts)
                .single_result(&state.view(), &columns, Syntax::Node),
        )
    }
}

/// One of the query builder's sentences, by its id (`not_found`) and the
/// parts of it that change, in Node's syntax: the one copy is the core's
/// `Sentence` (#1444). Throws for an id no sentence has, or parts that do not
/// fit it.
// Called only from JS: in the `lib test` build the napi registration glue is
// not emitted, so dead_code would flag it there (as in `transport_fns.rs`).
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn query_sentence(id: String, args: Vec<String>) -> napi::Result<String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    Sentence::from_id(&id, &args)
        .map(|s| s.render(Syntax::Node))
        .ok_or_else(|| {
            napi::Error::from_reason(format!("no sentence {id:?} takes {} part(s)", args.len()))
        })
}
