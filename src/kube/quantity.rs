//! Kubernetes resource quantities (`500m`, `1.5`, `128Mi`, `2G`, `1e3`).

use std::borrow::Cow;
use std::cmp::Ordering;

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
        Value::String(text) => Some(Cow::Borrowed(text)),
        Value::Number(number) => Some(Cow::Owned(number.to_string())),
        _ => None,
    }
}

/// Decimal units represented by the exact coefficient and power of ten.
struct ExactQuantity {
    negative: bool,
    digits: Vec<u8>,
    exponent: i64,
}

impl ExactQuantity {
    fn parse(value: &Value) -> Option<Self> {
        let text = quantity_text(value)?;
        let parts = QuantityParts::parse(&text)?;
        let exponent = i64::from(parts.exponent) - parts.fraction.len() as i64;
        let mut carry = 0;
        let mut digits: Vec<u8> = parts.digits().rev().map(|digit| {
            let product = parts.factor * digit + carry;
            carry = product / 10;
            (product % 10) as u8
        }).collect();
        while carry != 0 {
            digits.push((carry % 10) as u8);
            carry /= 10;
        }
        while digits.last() == Some(&0) {
            digits.pop();
        }
        digits.reverse();
        let negative = parts.negative && !digits.is_empty();
        Some(Self { negative, digits, exponent })
    }

    fn point(&self) -> i64 {
        self.digits.len() as i64 + self.exponent
    }

    fn sign(&self) -> i8 {
        if self.negative { -1 } else { i8::from(!self.digits.is_empty()) }
    }
}

/// Order exact quantities without converting through a floating-point value.
pub(super) fn cmp_exact(left: &Value, right: &Value) -> Option<Ordering> {
    let left = ExactQuantity::parse(left)?;
    let right = ExactQuantity::parse(right)?;
    let signs = left.sign().cmp(&right.sign());
    if signs != Ordering::Equal || left.digits.is_empty() {
        return Some(signs);
    }
    let magnitude = left.point().cmp(&right.point()).then_with(|| {
        let count = left.digits.len().max(right.digits.len());
        left.digits.iter().copied().chain(std::iter::repeat(0)).take(count)
            .cmp(right.digits.iter().copied().chain(std::iter::repeat(0)).take(count))
    });
    Some(if left.negative { magnitude.reverse() } else { magnitude })
}

/// A positive quantity in base units rounded up, as with Kubernetes
/// Quantity.Value(). The CSI RPC represents bytes in a signed 64-bit field.
pub(super) fn positive_units(value: &Value) -> Option<i64> {
    let quantity = ExactQuantity::parse(value)?;
    if quantity.sign() != 1 || quantity.point() > 19 {
        return None;
    }
    let point = quantity.point().max(0) as usize;
    let whole = quantity.digits.iter().copied().chain(std::iter::repeat(0)).take(point)
        .try_fold(0i64, |value, digit| value.checked_mul(10)?.checked_add(i64::from(digit)))?;
    let fractional = quantity.digits.get(point..).is_some_and(|digits| digits.iter().any(|digit| *digit != 0));
    whole.checked_add(i64::from(fractional))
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
    fn compares_integers_above_the_f64_mantissa() {
        let low = serde_json::json!("9007199254740992");
        let high = serde_json::json!("9007199254740993");
        assert_eq!(cmp_exact(&low, &high), Some(Ordering::Less));
        assert_ne!(positive_units(&low), positive_units(&high));
        assert_eq!(positive_units(&low), Some(9_007_199_254_740_992));
        assert_eq!(positive_units(&serde_json::json!("128Mi")), Some(128 * 1024 * 1024));
        assert_eq!(positive_units(&serde_json::json!("1.1")), Some(2));
        let padded = serde_json::json!("1.0000000000000000000000000000000Gi");
        assert_eq!(cmp_exact(&padded, &serde_json::json!("1Gi")), Some(Ordering::Equal));
        assert_eq!(positive_units(&padded), Some(1 << 30));
        assert_eq!(positive_units(&serde_json::json!("1e-2100")), Some(1));
        assert_eq!(positive_units(&serde_json::json!("8Ei")), None);
        assert_eq!(positive_units(&serde_json::json!(" 1Gi ")), None);
        assert_eq!(cmp_exact(&serde_json::json!("1e-40"), &high), Some(Ordering::Less));
        assert_eq!(
            cmp_exact(&serde_json::json!("1Gi"), &serde_json::json!("1024Mi")),
            Some(Ordering::Equal)
        );
    }
}
