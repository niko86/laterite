//! Which KEY TYPEs compare as numbers, and the exact value they compare by.
//!
//! One rule for every place that asks whether two KEY cells are the same
//! value: emit's `row_order = key` sorts by it, merge matches rows by it
//! (#1317) and diff pairs rows by it (#1331). It lives in this leaf, rather
//! than in emit where it started, so diff can share it without taking emit's
//! dependency on the validator; a sort that ties two KEYs and a merge or diff
//! that keeps them apart would disagree about what one record is.
//!
//! The comparison is exact, never through `f64`, whose rounding can tie two
//! distinct values: two KEYs that are different numbers must stay two records.

use std::cmp::Ordering;

/// Whether a KEY declared `t` compares by number: `nDP`, `nSF`, `nSCI` (any
/// precision) and `U`.
#[must_use]
pub fn is_numeric_key_type(t: &str) -> bool {
    let t = t.trim();
    if t == "U" {
        return true;
    }
    ["SCI", "DP", "SF"].iter().any(|suffix| {
        t.strip_suffix(suffix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// A numeric KEY cell's exact value, as text that is equal for two cells
/// exactly when their [`ExactDecimal`]s are (`1.5`, `1.50`, `15E-1`). `None`
/// for a cell that does not parse as a number, which the sort, merge and diff
/// treat as text.
#[must_use]
pub fn numeric_key_value(raw: &str) -> Option<String> {
    let d = ExactDecimal::parse(raw)?;
    if d.digits.is_empty() {
        return Some("0".to_string());
    }
    let digits: String = d.digits.iter().map(|&x| char::from(b'0' + x)).collect();
    let sign = if d.negative { "-" } else { "" };
    Some(format!("{sign}0.{digits}e{}", d.exp))
}

/// An exact decimal: `±0.d₁d₂…dₙ × 10^exp`, with no leading or trailing zero
/// digit, so equal values have one representation (`1.0` and `1.00` and
/// `1E0` are the same). Zero has no digits. Never an `f64`: rounding would
/// let two distinct values tie, or order them by an artefact of the float.
#[derive(Debug, PartialEq, Eq)]
pub struct ExactDecimal {
    negative: bool,
    exp: i64,
    digits: Vec<u8>,
}

impl ExactDecimal {
    /// `[+-]digits[.digits][(e|E)[+-]digits]`, surrounding whitespace allowed,
    /// at least one mantissa digit. Anything else is `None` (unparsable).
    #[must_use]
    pub fn parse(s: &str) -> Option<ExactDecimal> {
        let s = s.trim();
        let (negative, rest) = match s.as_bytes().first()? {
            b'-' => (true, &s[1..]),
            b'+' => (false, &s[1..]),
            _ => (false, s),
        };
        let (mantissa, exponent) = match rest.find(['e', 'E']) {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let all_digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
        if (int.is_empty() && frac.is_empty()) || !all_digits(int) || !all_digits(frac) {
            return None;
        }
        let e10: i64 = match exponent {
            None => 0,
            Some(e) => {
                let unsigned = e.strip_prefix(['+', '-']).unwrap_or(e);
                if unsigned.is_empty() || !all_digits(unsigned) {
                    return None;
                }
                e.parse().ok()?
            }
        };
        let all: Vec<u8> = int.bytes().chain(frac.bytes()).map(|b| b - b'0').collect();
        let Some(lead) = all.iter().position(|&d| d != 0) else {
            return Some(ExactDecimal {
                negative: false,
                exp: 0,
                digits: Vec::new(),
            });
        };
        let tail = all.iter().rposition(|&d| d != 0).map_or(0, |i| i + 1);
        let int_len = i64::try_from(int.len()).ok()?;
        let lead_i = i64::try_from(lead).ok()?;
        Some(ExactDecimal {
            negative,
            exp: int_len.checked_sub(lead_i)?.checked_add(e10)?,
            digits: all[lead..tail].to_vec(),
        })
    }

    fn sign(&self) -> i8 {
        match (self.digits.is_empty(), self.negative) {
            (true, _) => 0,
            (false, true) => -1,
            (false, false) => 1,
        }
    }
}

impl Ord for ExactDecimal {
    fn cmp(&self, other: &Self) -> Ordering {
        self.sign().cmp(&other.sign()).then_with(|| {
            // Same sign: compare magnitudes (a longer digit string with an
            // equal prefix is the larger, which `Vec`'s order already says).
            let magnitude = self
                .exp
                .cmp(&other.exp)
                .then_with(|| self.digits.cmp(&other.digits));
            if self.sign() < 0 {
                magnitude.reverse()
            } else {
                magnitude
            }
        })
    }
}

impl PartialOrd for ExactDecimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(s: &str) -> ExactDecimal {
        ExactDecimal::parse(s).unwrap_or_else(|| panic!("{s:?} should parse"))
    }

    #[test]
    fn decimals_compare_exactly() {
        assert!(dec("10.00") > dec("9.50"));
        assert_eq!(dec("1.0"), dec("1.00"));
        assert_eq!(dec("1E0"), dec("1"));
        assert_eq!(dec("-0.0"), dec("0"));
        assert!(dec("-2") < dec("-1.5"));
        assert!(dec("-0.001") < dec("0"));
        assert!(dec("0.15") < dec("0.151"));
        assert!(dec("1.5E-3") < dec(".0016"));
        assert!(dec("2.0E+3") > dec("1999.999"));
        // Distinct in exact arithmetic, equal once both are an f64.
        assert!(dec("0.10000000000000000001") > dec("0.1"));
        for bad in [
            "", "-", ".", "1,000", "1.2.3", "NaN", "inf", "1e", "1e+", "0x10",
        ] {
            assert!(
                ExactDecimal::parse(bad).is_none(),
                "{bad:?} should not parse"
            );
        }
    }

    #[test]
    fn numeric_key_value_is_equal_exactly_where_the_decimals_are() {
        let v = |s: &str| numeric_key_value(s);
        for (a, b) in [
            ("1.5", "1.50"),
            ("15E-1", " 1.5 "),
            ("-0.0", "0"),
            ("+2", "2.000"),
        ] {
            assert_eq!(v(a), v(b), "{a:?} / {b:?}");
            assert_eq!(dec(a).cmp(&dec(b)), Ordering::Equal);
        }
        for (a, b) in [
            ("1.5", "-1.5"),
            ("0.1", "0.10000000000000000001"),
            ("15", "1.5"),
        ] {
            assert_ne!(v(a), v(b), "{a:?} / {b:?}");
            assert_ne!(dec(a).cmp(&dec(b)), Ordering::Equal);
        }
        assert_eq!(v("0"), Some("0".to_string()));
        assert_eq!(v("-1.5"), Some("-0.15e1".to_string()));
        assert_eq!(v("BH1"), None);
        assert_eq!(v(""), None);
    }

    #[test]
    fn numeric_types_are_recognised() {
        for t in ["2DP", "0DP", "3SF", "2SCI", "U", " 1DP "] {
            assert!(is_numeric_key_type(t), "{t}");
        }
        for t in [
            "X", "ID", "PA", "DT", "T", "RL", "DP", "MC", "XN", "YN", "SCI",
        ] {
            assert!(!is_numeric_key_type(t), "{t}");
        }
    }
}
