//! `JSON.stringify(value, null, 2)` byte-compatible output.
//!
//! Serde's pretty printer writes integral floats as `1.0` and uses exponent forms that differ from
//! JS, so every number is re-rendered with [`crate::jsnum::to_js_string`]. Key order is preserved
//! (serde_json is built with `preserve_order`).

use serde::Serialize;
use serde_json::{Map, Value};

use crate::jsnum::to_js_string;

/// Renders any serializable value like JS `JSON.stringify(v, null, 2)` (no trailing newline).
pub fn to_js_pretty<T: Serialize>(value: &T) -> String {
    let v = serde_json::to_value(value).expect("serializable value");
    pretty_value(&v)
}

/// Renders a `serde_json::Value` like JS `JSON.stringify(v, null, 2)` (no trailing newline).
pub fn pretty_value(v: &Value) -> String {
    let mut out = String::new();
    write_value(v, 0, &mut out);
    out
}

fn write_indent(depth: usize, out: &mut String) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn write_value(v: &Value, depth: usize, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number_to_js(n)),
        Value::String(s) => out.push_str(&crate::jsstr::json_string(s)),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(",\n");
                }
                write_indent(depth + 1, out);
                write_value(item, depth + 1, out);
            }
            out.push('\n');
            write_indent(depth, out);
            out.push(']');
        }
        Value::Object(map) => write_object(map, depth, out),
    }
}

fn write_object(map: &Map<String, Value>, depth: usize, out: &mut String) {
    if map.is_empty() {
        out.push_str("{}");
        return;
    }
    out.push_str("{\n");
    for (i, (k, val)) in map.iter().enumerate() {
        if i > 0 {
            out.push_str(",\n");
        }
        write_indent(depth + 1, out);
        out.push_str(&crate::jsstr::json_string(k));
        out.push_str(": ");
        write_value(val, depth + 1, out);
    }
    out.push('\n');
    write_indent(depth, out);
    out.push('}');
}

fn number_to_js(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    match n.as_f64() {
        Some(f) if f.is_finite() => to_js_string(f),
        _ => "null".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_js_stringify_layout() {
        let v = json!({"a": 1.0, "b": [], "c": {}, "d": [1, 2.5, {"e": null}], "f": "x\"\n"});
        let expected = "{\n  \"a\": 1,\n  \"b\": [],\n  \"c\": {},\n  \"d\": [\n    1,\n    2.5,\n    {\n      \"e\": null\n    }\n  ],\n  \"f\": \"x\\\"\\n\"\n}";
        assert_eq!(pretty_value(&v), expected);
    }

    #[test]
    fn keeps_insertion_order() {
        let v = json!({"z": 1, "a": 2});
        assert_eq!(pretty_value(&v), "{\n  \"z\": 1,\n  \"a\": 2\n}");
    }
}
