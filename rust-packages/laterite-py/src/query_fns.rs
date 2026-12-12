//! The PyO3 side of `laterite_ags4_core::query` (#1444): Python values in,
//! the core's answers out, in Python's syntax.
//!
//! `AgsQuery` keeps its builder state and its engine; every rule it applies
//! (what a value matches, which column a filter narrows, the statements and
//! the sentences) is the core's, asked through the `Reading` methods that
//! call these. Each answer crosses as a `(kind, payload)` pair so the Python
//! side raises its own error class for each kind: `"error"` a sentence to
//! raise, `"refused"` a group whose own refusal to raise, `"unknown"` a group
//! the file does not hold.

use laterite_ags4_core::query::{
    By, Filter, Param, QueryError, QueryState, Sentence, Statement, Syntax, Value,
};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyFloat, PyInt, PyString};

/// A Python value as the core takes it. `bool` before `int`, which it
/// subclasses. An `int` past 64 bits crosses as the float it rounds to, and
/// one past every float as a value that is not comparable, as Python's own
/// `float()` overflows on it.
pub(crate) fn value(obj: &Bound<'_, PyAny>) -> Value {
    if obj.is_none() {
        return Value::Null;
    }
    if obj.is_instance_of::<PyBool>() {
        return obj.extract().map_or(Value::NotComparable, Value::Bool);
    }
    if obj.is_instance_of::<PyInt>() {
        if let Ok(i) = obj.extract::<i64>() {
            return Value::Int(i);
        }
        return obj
            .extract::<f64>()
            .map_or(Value::NotComparable, Value::Float);
    }
    if obj.is_instance_of::<PyFloat>() {
        return obj.extract().map_or(Value::NotComparable, Value::Float);
    }
    if obj.is_instance_of::<PyString>() {
        return obj.extract().map_or(Value::NotComparable, Value::Text);
    }
    Value::NotComparable
}

/// The `[(group, by, values)]` an `AgsQuery` holds, as the core's filters.
/// `by` is `None` or `"_id"`: `.at()` refused any other before keeping it.
pub(crate) fn filters(items: &Bound<'_, PyAny>) -> PyResult<Vec<Filter>> {
    let mut out = Vec::new();
    for item in items.try_iter()? {
        let (group, by, values): (String, Option<String>, Bound<'_, PyAny>) = item?.extract()?;
        let values = values
            .try_iter()?
            .map(|v| v.map(|v| value(&v)))
            .collect::<PyResult<_>>()?;
        out.push(Filter {
            group,
            by: if by.is_some() { By::Id } else { By::Key },
            values,
        });
    }
    Ok(out)
}

/// A parameter as Python's DuckDB client binds it.
pub(crate) fn param<'py>(py: Python<'py>, p: &Param) -> PyResult<Bound<'py, PyAny>> {
    Ok(match p {
        Param::Text(s) | Param::Engine(Value::Text(s)) => s.into_pyobject(py)?.into_any(),
        Param::Bool(b) | Param::Engine(Value::Bool(b)) => {
            b.into_pyobject(py)?.to_owned().into_any()
        }
        Param::BigInt(i) | Param::Engine(Value::Int(i)) => i.into_pyobject(py)?.into_any(),
        Param::Double(f) | Param::Engine(Value::Float(f)) => f.into_pyobject(py)?.into_any(),
        // A null, a value that is not comparable, or (`Param` is
        // non-exhaustive) a kind this binding does not know: bound as
        // nothing rather than as a wrong value.
        _ => py.None().into_bound(py),
    })
}

/// A built statement as `("ok", (sql, params))`, or the error's kind and
/// payload.
pub(crate) fn statement(
    py: Python<'_>,
    built: Result<Statement, QueryError>,
) -> PyResult<(&'static str, Bound<'_, PyAny>)> {
    match built {
        Ok(s) => {
            let params = s
                .params
                .iter()
                .map(|p| param(py, p))
                .collect::<PyResult<Vec<_>>>()?;
            Ok(("ok", (s.sql, params).into_pyobject(py)?.into_any()))
        }
        Err(e) => error(py, e),
    }
}

/// A query error as its kind and payload: `("error", (id, sentence))`,
/// `("refused", code)` or `("unknown", code)`.
pub(crate) fn error(py: Python<'_>, e: QueryError) -> PyResult<(&'static str, Bound<'_, PyAny>)> {
    Ok(match e {
        QueryError::Refused { id, sentence } => {
            ("error", (id, sentence).into_pyobject(py)?.into_any())
        }
        QueryError::GroupRefused(code) => ("refused", code.into_pyobject(py)?.into_any()),
        QueryError::UnknownGroup(code) => ("unknown", code.into_pyobject(py)?.into_any()),
        // Non-exhaustive: an error this binding does not know, in its own words.
        other => (
            "error",
            ("", format!("{other:?}")).into_pyobject(py)?.into_any(),
        ),
    })
}

/// The builder state Python holds, as the core's.
pub(crate) struct State {
    pub filters: Vec<Filter>,
    pub base: Option<String>,
    pub predicates: Vec<String>,
    pub projection: Option<Vec<String>>,
}

impl State {
    pub(crate) fn extract(state: &Bound<'_, PyAny>) -> PyResult<Self> {
        let (f, base, predicates, projection): (
            Bound<'_, PyAny>,
            Option<String>,
            Vec<String>,
            Option<Vec<String>>,
        ) = state.extract()?;
        Ok(State {
            filters: filters(&f)?,
            base,
            predicates,
            projection,
        })
    }

    pub(crate) fn view(&self) -> QueryState<'_> {
        QueryState {
            filters: &self.filters,
            base: self.base.as_deref(),
            predicates: &self.predicates,
            projection: self.projection.as_deref(),
        }
    }
}

/// One of the query builder's sentences, by its id (`not_found`) and the
/// parts of it that change, in Python's syntax: the one copy is the core's
/// `Sentence` (#1444). `ValueError` for an id no sentence has, or parts that
/// do not fit it.
#[pyfunction]
#[allow(clippy::needless_pass_by_value)] // PyO3 boundary: owns the extracted list
fn query_sentence(id: &str, args: Vec<String>) -> PyResult<String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    Sentence::from_id(id, &args)
        .map(|s| s.render(Syntax::Python))
        .ok_or_else(|| {
            PyValueError::new_err(format!("no sentence {id:?} takes {} part(s)", args.len()))
        })
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(query_sentence, m)?)?;
    Ok(())
}
