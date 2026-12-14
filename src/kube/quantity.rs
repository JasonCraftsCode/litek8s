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

/// Encode a numeric JSON token as a Kubernetes quantity string. A typed
/// ResourceList is rounded to milli precision just as core API defaulting does.
/// Other quantities retain nanounit precision, including HPA targets.
pub(super) fn json_number_wire(text: &str, milli_scale: bool) -> Option<Cow<'_, str>> {
    let parts = QuantityParts::parse(text)?;
    let mut scale = i64::from(parts.exponent) - parts.fraction.len() as i64;
    let minimum = if milli_scale { -3 } else { -9 };
    if parts.digits().all(|digit| digit == 0) {
        return Some(Cow::Borrowed("0"));
    }
    // Kubernetes reuses the original spelling on its small-integer path.
    if scale >= minimum
        && scale % 3 == 0
        && parts.integer.len() + parts.fraction.len() <= 18
        && !parts.integer.starts_with('0')
        && parts.digits().rev().take(3).any(|digit| digit != 0)
    {
        return Some(Cow::Borrowed(text));
    }
    let mut digits = [parts.integer, parts.fraction].concat().into_bytes();
    if scale < minimum {
        let drop = usize::try_from(minimum - scale).unwrap_or(usize::MAX);
        let keep = digits.len().saturating_sub(drop);
        let round_up = digits[keep..].iter().any(|digit| *digit != b'0');
        digits.truncate(keep);
        if round_up {
            if let Some(index) = digits.iter().rposition(|digit| *digit != b'9') {
                digits[index] += 1;
                digits[index + 1..].fill(b'0');
            } else {
                digits.resize(digits.len() + 1, b'0');
                digits.fill(b'0');
                digits[0] = b'1';
            }
        }
        scale = minimum;
    }

    let first = digits
        .iter()
        .position(|digit| *digit != b'0')
        .unwrap_or(digits.len());
    let last = digits
        .iter()
        .rposition(|digit| *digit != b'0')
        .map_or(first, |index| index + 1);
    if first == last {
        return Some(Cow::Borrowed("0"));
    }
    scale += (digits.len() - last) as i64;
    let exponent = scale.div_euclid(3) * 3;
    if i32::try_from(exponent).is_err() {
        // Removing trailing zeros must not make the wire exponent invalid.
        return Some(Cow::Borrowed(text));
    }
    let sign = if parts.negative { "-" } else { "" };
    let mantissa = std::str::from_utf8(&digits[first..last]).expect("quantity digits are ASCII");
    let padding = &"00"[..(scale - exponent) as usize];
    if text.contains(['e', 'E']) && exponent != 0 {
        return Some(Cow::Owned(format!("{sign}{mantissa}{padding}e{exponent}")));
    }
    let suffix = match exponent {
        -9 => "n",
        -6 => "u",
        -3 => "m",
        0 => "",
        3 => "k",
        6 => "M",
        9 => "G",
        12 => "T",
        15 => "P",
        18 => "E",
        // Keep the value if it is larger than the largest DecimalSI unit.
        _ => return Some(Cow::Owned(format!("{sign}{mantissa}{padding}e{exponent}"))),
    };
    Some(Cow::Owned(format!("{sign}{mantissa}{padding}{suffix}")))
}

pub(super) fn is_positive_quantity(value: &Value) -> bool {
    quantity_text(value)
        .as_deref()
        .and_then(|text| QuantityParts::parse(text.trim()))
        .is_some_and(|parts| !parts.negative && parts.digits().any(|digit| digit != 0))
}

/// Kubernetes' MilliValue for non-negative quantities. Round up in exact
/// decimal arithmetic so an integral millicore value stays integral.
pub(super) fn nonnegative_milli_value(value: &Value) -> Option<i64> {
    i64::try_from(nonnegative_scaled_value(value, 3)?).ok()
}

/// Retain sub-milli quantities until the accounting total is converted.
pub(super) fn nonnegative_nano_value(value: &Value) -> Option<i128> {
    nonnegative_scaled_value(value, 9)
}

fn nonnegative_scaled_value(value: &Value, scale: i64) -> Option<i128> {
    let text = quantity_text(value)?;
    let parts = QuantityParts::parse(text.trim())?;
    let digits = parts.digits();
    if digits.clone().all(|digit| digit == 0) {
        return Some(0);
    }
    if parts.negative {
        return None;
    }

    let digit_count = parts.integer.len() + parts.fraction.len();
    let point = parts.integer.len() as i64 + i64::from(parts.exponent) + scale;
    let whole_count = point.clamp(0, digit_count as i64) as usize;
    let whole = digits
        .clone()
        .take(whole_count)
        .fold(0i128, |acc, digit| acc.saturating_mul(10).saturating_add(i128::from(digit)));
    let trailing_zeros = u32::try_from((point - digit_count as i64).max(0)).ok()?;
    let whole = whole
        .saturating_mul(10i128.checked_pow(trailing_zeros).unwrap_or(i128::MAX))
        .saturating_mul(i128::from(parts.factor));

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
    Some(whole.saturating_add(i128::from(fraction)))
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
    fn numeric_quantities_use_kubernetes_wire_spelling() {
        for (token, quantity, resource_list) in [
            ("1.5", "1500m", "1500m"),
            ("1.500", "1.500", "1.500"),
            ("1E+3", "1E+3", "1E+3"),
            ("1.000e-3", "1e-3", "1e-3"),
            ("0.0010000000000000001025", "1000001n", "2m"),
            ("100.000000000000000001E-5", "1000001e-9", "2e-3"),
            ("0.0001", "100u", "1m"),
            ("-0", "0", "0"),
            ("1e-1000", "1e-9", "1e-3"),
            ("-1.00000001", "-1000000010n", "-1001m"),
            ("999.99999999999", "1k", "1k"),
        ] {
            assert_eq!(json_number_wire(token, false).as_deref(), Some(quantity), "{token}");
            assert_eq!(json_number_wire(token, true).as_deref(), Some(resource_list), "{token}");
        }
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
