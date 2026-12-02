//! Kubernetes resource quantities (`500m`, `1.5`, `128Mi`, `2G`, `1e3`).

use std::borrow::Cow;

use serde_json::Value;

/// Parse a quantity into its value in base units, scaled by 1000 so CPU
/// millicores survive (`"500m"` → 500, `"2"` → 2000, `"1Ki"` → 1_024_000).
pub fn parse_milli(raw: &str) -> Option<i128> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let split = raw
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '+' || c == '-'))
        .unwrap_or(raw.len());
    let (number, suffix) = raw.split_at(split);
    let value: f64 = number.parse().ok()?;
    let factor: f64 = match suffix {
        "" => 1.0,
        "m" => 1e-3,
        "u" => 1e-6,
        "n" => 1e-9,
        "k" => 1e3,
        "M" => 1e6,
        "G" => 1e9,
        "T" => 1e12,
        "P" => 1e15,
        "E" => 1e18,
        "Ki" => 1024.0,
        "Mi" => 1024f64.powi(2),
        "Gi" => 1024f64.powi(3),
        "Ti" => 1024f64.powi(4),
        "Pi" => 1024f64.powi(5),
        "Ei" => 1024f64.powi(6),
        s if s.starts_with('e') || s.starts_with('E') => 10f64.powi(s[1..].parse().ok()?),
        _ => return None,
    };
    Some((value * factor * 1000.0).round() as i128)
}

/// A quantity as an integer number of base units (bytes, cores rounded up).
pub fn parse_units(raw: &str) -> Option<i128> {
    parse_milli(raw).map(|m| (m + 999).div_euclid(1000))
}

/// A quantity from a JSON value, which may be a string or a number.
pub fn milli_of(value: &serde_json::Value) -> Option<i128> {
    match value {
        serde_json::Value::String(s) => parse_milli(s),
        serde_json::Value::Number(n) => n.as_f64().map(|f| (f * 1000.0).round() as i128),
        _ => None,
    }
}

/// Shared quantity syntax. CEL applies its own bounds to the parsed parts.
pub(super) struct QuantityParts<'a> {
    pub(super) negative: bool,
    pub(super) integer: &'a str,
    pub(super) fraction: &'a str,
    pub(super) factor: u64,
    pub(super) exponent: i32,
}

impl<'a> QuantityParts<'a> {
    pub(super) fn parse(text: &'a str) -> Option<Self> {
        let negative = text.starts_with('-');
        let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
        let (integer, rest) = split_digits(unsigned);
        let (fraction, suffix) = rest.strip_prefix('.').map_or(("", rest), split_digits);
        if integer.is_empty() && fraction.is_empty() {
            return None;
        }
        let (factor, exponent) = match suffix {
            "" => (1, 0),
            "n" => (1, -9),
            "u" => (1, -6),
            "m" => (1, -3),
            "k" => (1, 3),
            "M" => (1, 6),
            "G" => (1, 9),
            "T" => (1, 12),
            "P" => (1, 15),
            "E" => (1, 18),
            "Ki" => (1 << 10, 0),
            "Mi" => (1 << 20, 0),
            "Gi" => (1 << 30, 0),
            "Ti" => (1 << 40, 0),
            "Pi" => (1 << 50, 0),
            "Ei" => (1 << 60, 0),
            e if e.starts_with(['e', 'E']) => (1, e[1..].parse().ok()?),
            _ => return None,
        };
        Some(Self {
            negative,
            integer,
            fraction,
            factor,
            exponent,
        })
    }

    fn digits(&self) -> impl DoubleEndedIterator<Item = u64> + Clone + '_ {
        self.integer
            .bytes()
            .chain(self.fraction.bytes())
            .map(|digit| u64::from(digit - b'0'))
    }
}

fn split_digits(text: &str) -> (&str, &str) {
    let end = text
        .bytes()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(text.len());
    text.split_at(end)
}

fn quantity_text(value: &Value) -> Option<Cow<'_, str>> {
    match value {
        Value::String(text) => Some(Cow::Borrowed(text.trim())),
        Value::Number(number) => Some(Cow::Owned(number.to_string())),
        _ => None,
    }
}

pub(super) fn is_positive_quantity(value: &Value) -> bool {
    quantity_text(value)
        .as_deref()
        .and_then(QuantityParts::parse)
        .is_some_and(|parts| !parts.negative && parts.digits().any(|digit| digit != 0))
}

/// Kubernetes' MilliValue for non-negative quantities. Round up in exact
/// decimal arithmetic so an integral millicore value stays integral.
pub(super) fn nonnegative_milli_value(value: &Value) -> Option<i64> {
    let text = quantity_text(value)?;
    let parts = QuantityParts::parse(&text)?;
    let digits = parts.digits();
    if digits.clone().all(|digit| digit == 0) {
        return Some(0);
    }
    if parts.negative {
        return None;
    }

    let digit_count = parts.integer.len() + parts.fraction.len();
    let point = parts.integer.len() as i64 + i64::from(parts.exponent) + 3;
    let whole_count = point.clamp(0, digit_count as i64) as usize;
    let whole = digits
        .clone()
        .take(whole_count)
        .try_fold(0u64, |acc, digit| acc.checked_mul(10)?.checked_add(digit))?;
    let trailing_zeros = u32::try_from((point - digit_count as i64).max(0)).ok()?;
    let whole = whole
        .checked_mul(10u64.checked_pow(trailing_zeros)?)?
        .checked_mul(parts.factor)?;

    // Multiply the fractional digits from right to left. Rounding the carry up
    // at each step gives the same ceiling as doing it once at the end.
    let fraction = digits
        .rev()
        .take(digit_count - whole_count)
        .fold(0, |carry, digit| {
            (parts.factor * digit + carry).div_ceil(10)
        });
    let leading_zeros = u32::try_from((-point).max(0)).ok()?;
    // A divisor larger than u64 has the same effect on this bounded carry.
    let fraction = fraction.div_ceil(10u64.checked_pow(leading_zeros).unwrap_or(u64::MAX));
    i64::try_from(whole.checked_add(fraction)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_forms() {
        assert_eq!(parse_milli("500m"), Some(500));
        assert_eq!(parse_milli("2"), Some(2000));
        assert_eq!(parse_milli("1.5"), Some(1500));
        assert_eq!(parse_units("128Mi"), Some(128 * 1024 * 1024));
        assert_eq!(parse_units("1G"), Some(1_000_000_000));
        assert_eq!(parse_units("1e3"), Some(1000));
        assert_eq!(parse_milli("x"), None);
    }

    #[test]
    fn exact_milli_rounds_after_scaling_and_checks_range() {
        for (text, milli) in [
            ("0.0000009765625000000000000000000000000Ki", Some(1)),
            ("0.0000009765625000000000000000000000001Ki", Some(2)),
            ("1e-1000", Some(1)),
            ("-0.000", Some(0)),
            ("-1e-1000", None),
            ("9223372036854775.807", Some(i64::MAX)),
            ("9223372036854775.8070000000000000000001", None),
            ("1e1000", None),
            ("1e+", None),
        ] {
            assert_eq!(nonnegative_milli_value(&Value::from(text)), milli, "{text}");
        }
    }
}
