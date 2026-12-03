//! Kubernetes resource quantities (`500m`, `1.5`, `128Mi`, `2G`, `1e3`).

use std::cmp::Ordering;

use serde_json::Value;

use crate::kube::cel::lib::Quantity;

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

/// The exact decimal quantity, using the CEL parser rather than `f64`.
pub fn parse_exact(value: &Value) -> Option<Quantity> {
    match value {
        Value::String(text) => Quantity::parse(text),
        Value::Number(number) => Quantity::parse(&number.to_string()),
        _ => None,
    }
}

/// Order exact decimal quantities, without overflowing a common scale.
pub fn cmp_exact(left: &Value, right: &Value) -> Option<Ordering> {
    let left = parse_exact(left)?;
    let right = parse_exact(right)?;
    let signs = left.mantissa.signum().cmp(&right.mantissa.signum());
    if signs != Ordering::Equal || left.mantissa == 0 {
        return Some(signs);
    }
    let left_digits = left.mantissa.unsigned_abs().to_string();
    let right_digits = right.mantissa.unsigned_abs().to_string();
    let magnitude = (left_digits.len() as i32 + left.exp)
        .cmp(&(right_digits.len() as i32 + right.exp))
        .then_with(|| {
            let digits = left_digits.len().max(right_digits.len());
            left_digits.bytes().chain(std::iter::repeat(b'0')).take(digits)
                .cmp(right_digits.bytes().chain(std::iter::repeat(b'0')).take(digits))
        });
    Some(if left.mantissa < 0 { magnitude.reverse() } else { magnitude })
}

/// A positive quantity in base units rounded up, as with Kubernetes
/// `Quantity.Value()`. Sizes above 2^53 stay distinct.
pub fn positive_units(value: &Value) -> Option<i64> {
    let quantity = parse_exact(value)?;
    if quantity.mantissa <= 0 {
        return None;
    }
    if quantity.exp >= 0 {
        return quantity.as_integer();
    }
    let Some(divisor) = 10i128.checked_pow(quantity.exp.unsigned_abs()) else {
        return Some(1);
    };
    let rounded = quantity.mantissa / divisor + i128::from(quantity.mantissa % divisor != 0);
    i64::try_from(rounded).ok()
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
        assert_eq!(cmp_exact(&serde_json::json!("1e-40"), &high), Some(Ordering::Less));
        assert_eq!(
            cmp_exact(&serde_json::json!("1Gi"), &serde_json::json!("1024Mi")),
            Some(Ordering::Equal)
        );
    }
}
