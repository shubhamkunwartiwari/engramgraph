//! JavaScript `Number` semantics: `Number#toString` and `Number#toFixed`.

/// Equivalent of JavaScript `String(x)` / `Number.prototype.toString()` for an f64.
///
/// Uses the shortest round-trip digits (the same digits V8 prints) and JS's exponent thresholds
/// (plain notation for 1e-7 < |x| < 1e21).
pub fn to_js_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".to_string();
    }
    if x == 0.0 {
        // covers -0, which JS prints as "0"
        return "0".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    let mut out = String::new();
    if x < 0.0 {
        out.push('-');
    }
    let (digits, exp) = shortest_digits(x.abs());
    let k = digits.len() as i32;
    let n = exp + 1;
    if k <= n && n <= 21 {
        out.push_str(&digits);
        for _ in 0..(n - k) {
            out.push('0');
        }
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        for _ in 0..(-n) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        let e = n - 1;
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if e < 0 { '-' } else { '+' });
        out.push_str(&e.abs().to_string());
    }
    out
}

/// Shortest round-trip significant digits of a positive finite `a`, and the decimal exponent of
/// the first digit. Rust's `{:e}` picks the upper candidate when the shortest digits are an exact
/// tie between two of them; ECMAScript (Number::toString) requires the even one, so ties are
/// resolved here from the exact decimal expansion of `a`.
fn shortest_digits(a: f64) -> (String, i32) {
    let sci = format!("{:e}", a);
    let (mant, exp) = sci.split_once('e').expect("LowerExp output");
    let exp: i32 = exp.parse().expect("LowerExp exponent");
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let k = digits.len();

    // Exact expansion of `a`: every f64 has at most 767 significant decimal digits.
    let exact = format!("{:.1100e}", a);
    let (exact_mant, exact_exp) = exact.split_once('e').expect("LowerExp output");
    let exact_exp: i32 = exact_exp.parse().expect("LowerExp exponent");
    let mut exact_digits: String = exact_mant.chars().filter(|c| *c != '.').collect();
    while exact_digits.len() > 1 && exact_digits.ends_with('0') {
        exact_digits.pop();
    }
    let is_tie = exact_digits.len() == k + 1 && exact_digits.ends_with('5');
    if !is_tie {
        return (digits, exp);
    }
    // `lo` = truncation to k digits, `hi` = lo + 1 in the last place; both are equally close to `a`.
    let lo = exact_digits[..k].to_string();
    let last = lo.as_bytes()[k - 1] - b'0';
    if last % 2 == 0 {
        return (trim_zeros(lo), exact_exp);
    }
    let mut hi: Vec<u8> = lo.into_bytes();
    let mut i = hi.len();
    let mut carry = true;
    while carry && i > 0 {
        i -= 1;
        if hi[i] == b'9' {
            hi[i] = b'0';
        } else {
            hi[i] += 1;
            carry = false;
        }
    }
    if carry {
        hi.insert(0, b'1');
        let hi = String::from_utf8(hi).expect("ascii digits");
        return (trim_zeros(hi[..k].to_string()), exact_exp + 1);
    }
    (trim_zeros(String::from_utf8(hi).expect("ascii digits")), exact_exp)
}

fn trim_zeros(mut s: String) -> String {
    while s.len() > 1 && s.ends_with('0') {
        s.pop();
    }
    s
}

/// Equivalent of JavaScript `Number.prototype.toFixed(digits)`.
///
/// JS rounds exact binary ties away from zero (for example `(0.25).toFixed(1) === "0.3"`), whereas
/// Rust's `format!("{:.1}")` rounds ties to even. This expands the f64 exactly and rounds half-up
/// on the magnitude, which is what the spec's "pick the larger n" rule does for both signs.
pub fn to_fixed(x: f64, digits: usize) -> String {
    if !x.is_finite() || x.abs() >= 1e21 {
        return to_js_string(x);
    }
    let neg = x < 0.0;
    let mag = x.abs();
    // Every finite f64 has a finite decimal expansion with at most 1074 fractional digits, so
    // this precision makes the expansion exact.
    let exact = format!("{:.1100}", mag);
    let (int_part, frac_part) = exact.split_once('.').expect("fixed-point output");
    let mut kept: Vec<u8> = int_part.bytes().collect();
    let frac = frac_part.as_bytes();
    kept.extend_from_slice(&frac[..digits]);
    let round_up = frac[digits] >= b'5';
    if round_up {
        // propagate carry through the kept digits
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, b'1');
                break;
            }
            i -= 1;
            if kept[i] == b'9' {
                kept[i] = b'0';
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    let int_len = kept.len() - digits;
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    out.push_str(std::str::from_utf8(&kept[..int_len]).expect("ascii digits"));
    if digits > 0 {
        out.push('.');
        out.push_str(std::str::from_utf8(&kept[int_len..]).expect("ascii digits"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_string_matches_js() {
        assert_eq!(to_js_string(1.0), "1");
        assert_eq!(to_js_string(-0.0), "0");
        assert_eq!(to_js_string(0.1), "0.1");
        assert_eq!(to_js_string(123.456), "123.456");
        assert_eq!(to_js_string(1e21), "1e+21");
        assert_eq!(to_js_string(1e20), "100000000000000000000");
        assert_eq!(to_js_string(1e-7), "1e-7");
        assert_eq!(to_js_string(0.000001), "0.000001");
        assert_eq!(to_js_string(5e-324), "5e-324");
        assert_eq!(to_js_string(123456789012345680000.0), "123456789012345680000");
        assert_eq!(to_js_string(-1.5), "-1.5");
        // exact binary tie between 16-digit candidates: ECMAScript picks the even one
        assert_eq!(to_js_string(76260835620.765625), "76260835620.76562");
        assert_eq!(to_js_string(2516583712.3789062), "2516583712.3789062");
    }

    #[test]
    fn to_fixed_rounds_ties_up_like_js() {
        assert_eq!(to_fixed(0.25, 1), "0.3");
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(1.005, 2), "1.00");
        assert_eq!(to_fixed(-0.0001, 2), "-0.00");
        assert_eq!(to_fixed(-0.0, 2), "0.00");
        assert_eq!(to_fixed(9.995, 2), "9.99");
        assert_eq!(to_fixed(99.95, 1), "100.0");
        assert_eq!(to_fixed(1e21, 2), "1e+21");
        assert_eq!(to_fixed(3.14159, 3), "3.142");
    }
}
