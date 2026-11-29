//! Lenient JSON extraction for model output.
//!
//! Small models wrap JSON in code fences, add prose around it, leave
//! trailing commas or stop before the closing brace. This module digs the
//! first usable value out of such text.

use serde_json::Value;

/// Returns the first JSON object (or array, when `allow_array`) in `text`.
pub(crate) fn extract(text: &str, allow_array: bool) -> Option<Value> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(inner) = fenced(text) {
        candidates.push(inner.to_string());
    }
    candidates.push(text.to_string());
    let smart = replace_smart_quotes(text);
    if smart != text {
        candidates.push(smart);
    }
    for c in &candidates {
        if let Some(v) = first_value(c, allow_array) {
            return Some(v);
        }
    }
    None
}

/// Body of the first fenced code block, without the language tag.
fn fenced(text: &str) -> Option<&str> {
    let start = text.find("```")?;
    let rest = &text[start + 3..];
    let tag_len = rest
        .char_indices()
        .find(|(_, c)| !c.is_ascii_alphanumeric())
        .map(|(i, _)| i)
        .unwrap_or(rest.len());
    let body = &rest[tag_len..];
    let end = body.find("```").unwrap_or(body.len());
    Some(body[..end].trim())
}

fn replace_smart_quotes(s: &str) -> String {
    s.replace(['\u{201c}', '\u{201d}'], "\"")
}

fn first_value(text: &str, allow_array: bool) -> Option<Value> {
    let starts = text
        .char_indices()
        .filter(|(_, c)| *c == '{' || (allow_array && *c == '['))
        .map(|(i, _)| i)
        .take(16);
    for start in starts {
        let slice = balanced(text, start);
        for attempt in attempts(&slice) {
            if let Ok(v) = serde_json::from_str::<Value>(&attempt)
                && (v.is_object() || (allow_array && v.is_array()))
            {
                return Some(v);
            }
        }
    }
    None
}

/// Text from `start` to the matching closer. When the input ends first, the
/// missing closers are appended.
fn balanced(text: &str, start: usize) -> String {
    let mut stack: Vec<char> = Vec::new();
    let mut in_string = false;
    let mut escape = false;
    for (i, c) in text[start..].char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' => {
                if stack.last() == Some(&c) {
                    stack.pop();
                }
                if stack.is_empty() {
                    return text[start..start + i + c.len_utf8()].to_string();
                }
            }
            _ => {}
        }
    }
    let mut out = text[start..].trim_end().to_string();
    if in_string {
        out.push('"');
    }
    while let Some(c) = stack.pop() {
        out.push(c);
    }
    out
}

fn attempts(slice: &str) -> Vec<String> {
    let mut out = vec![slice.to_string(), repair(slice)];
    if !slice.contains('"') && slice.contains('\'') {
        out.push(repair(&slice.replace('\'', "\"")));
    }
    out
}

/// Drops trailing commas and maps Python literals outside strings.
fn repair(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut in_string = false;
    let mut escape = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_string {
            out.push(c);
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_string = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == ',' {
            let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
            if matches!(next, Some('}') | Some(']') | None) {
                i += 1;
                continue;
            }
        }
        if c.is_ascii_alphabetic() && (i == 0 || !chars[i - 1].is_ascii_alphanumeric()) {
            let end = chars[i..]
                .iter()
                .position(|c| !c.is_ascii_alphanumeric() && *c != '_')
                .map(|p| i + p)
                .unwrap_or(chars.len());
            let word: String = chars[i..end].iter().collect();
            let mapped = match word.as_str() {
                "True" => "true",
                "False" => "false",
                "None" => "null",
                other => other,
            };
            out.push_str(mapped);
            i = end;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Reads a number, also from a numeric string like `"+0.2"`.
pub(crate) fn number(v: &Value) -> Option<f64> {
    let n = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_start_matches('+').parse::<f64>().ok(),
        Value::Bool(_) | Value::Null | Value::Array(_) | Value::Object(_) => None,
    }?;
    n.is_finite().then_some(n)
}
