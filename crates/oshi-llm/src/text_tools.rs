//! Tool calling through plain text, for models without native tool
//! support and for local models that print calls instead of using it.

use oshi_core::text::collapse_blank_lines;
use oshi_core::tool::ToolSpec;
use serde_json::{Map, Value};

use crate::json::{balanced_end, extract_json};
use crate::types::RawToolCall;

const TOOL_CALL_OPEN: &str = "<tool_call>";
const TOOL_CALL_CLOSE: &str = "</tool_call>";
const FUNCTION_OPEN: &str = "<function=";
const FUNCTION_CLOSE: &str = "</function>";
const MISTRAL_MARKER: &str = "[TOOL_CALLS]";
const PYTHON_TAG: &str = "<|python_tag|>";

/// Prompt text that teaches a model the `<tool_call>` format and lists the tools.
pub fn render_tools_as_text(tools: &[ToolSpec]) -> String {
    let mut out = String::from(
        "You can call tools. To call one, write it on its own line in exactly this format:\n\
         <tool_call>{\"name\": \"tool_name\", \"arguments\": {\"argument\": \"value\"}}</tool_call>\n\
         Use one line per call and the exact names below. After calling, stop and wait: the result \
         arrives in the next message as \"[Result of call_1]\". Call a tool only when it helps; \
         otherwise just reply.\n\nAvailable tools:",
    );
    for t in tools {
        let schema = if t.parameters.is_object() {
            t.parameters.to_string()
        } else {
            "{\"type\":\"object\",\"properties\":{}}".to_string()
        };
        out.push_str("\n- ");
        out.push_str(&t.name);
        let desc = t.description.trim();
        if !desc.is_empty() {
            out.push_str(": ");
            out.push_str(desc);
        }
        out.push_str("\n  arguments: ");
        out.push_str(&schema);
        // Small models copy an example better than they read a schema.
        out.push_str("\n  example: ");
        out.push_str(&example_call(t));
    }
    out
}

/// A filled-in call for one tool, built from its schema.
fn example_call(t: &ToolSpec) -> String {
    let mut args = Map::new();
    if let Some(props) = t.parameters.get("properties").and_then(Value::as_object) {
        for (k, p) in props {
            let v = if let Some(first) = p
                .get("enum")
                .and_then(Value::as_array)
                .and_then(|e| e.first())
            {
                first.clone()
            } else if let Some(d) = p.get("default") {
                d.clone()
            } else {
                match p.get("type").and_then(Value::as_str) {
                    Some("boolean") => Value::Bool(true),
                    Some("integer") | Some("number") => Value::from(1),
                    Some("array") => Value::Array(Vec::new()),
                    _ => Value::String("...".into()),
                }
            };
            args.insert(k.clone(), v);
        }
    }
    let name = Value::String(t.name.clone());
    let args = Value::Object(args);
    format!("{TOOL_CALL_OPEN}{{\"name\": {name}, \"arguments\": {args}}}{TOOL_CALL_CLOSE}")
}

/// Whether `text` contains explicit tool call markup.
pub fn contains_tool_markup(text: &str) -> bool {
    text.contains(TOOL_CALL_OPEN)
        || text.contains(FUNCTION_OPEN)
        || text.contains(MISTRAL_MARKER)
        || text.contains(PYTHON_TAG)
        || (text.contains("```") && text.contains("\"name\""))
        || (text.trim_start().starts_with(['{', '[']) && text.contains("\"name\""))
}

struct Found {
    start: usize,
    end: usize,
    calls: Vec<(String, String)>,
}

/// Pulls tool calls out of model text.
///
/// Supports `<tool_call>{json}</tool_call>`, `<function=name>{json}</function>`
/// (also with `<parameter=key>` children), fenced ```json / ```tool_call
/// blocks holding `{"name", "arguments"|"parameters"}`, Mistral
/// `[TOOL_CALLS][...]` and `[TOOL_CALLS]name[ARGS]{...}`, Llama
/// `<|python_tag|>{json}`, and a reply that is nothing but a call object.
/// Returns the text with the calls removed. Arguments stay raw strings.
pub fn extract_text_tool_calls(text: &str) -> (String, Vec<RawToolCall>) {
    extract_text_tool_calls_for(text, &[])
}

/// Like [`extract_text_tool_calls`], also reading calls written as a tag
/// named after one of `names`: `<recall_memory {"query": "x"}>` or
/// `<recall_memory>{"query": "x"}</recall_memory>`.
pub fn extract_text_tool_calls_for(text: &str, names: &[String]) -> (String, Vec<RawToolCall>) {
    let mut found = Vec::new();
    found.extend(find_named_tags(text, names));
    found.extend(find_bare_named(text, names));
    found.extend(find_tool_call_tags(text));
    found.extend(find_function_tags(text));
    found.extend(find_mistral(text));
    found.extend(find_python_tag(text));
    found.extend(find_fenced(text));
    found.sort_by_key(|f| (f.start, std::cmp::Reverse(f.end)));

    let mut kept: Vec<Found> = Vec::new();
    for f in found {
        if kept.last().is_some_and(|k| f.start < k.end) {
            continue;
        }
        kept.push(f);
    }

    if kept.is_empty() {
        if let Some(calls) = bare_call(text) {
            return (String::new(), number(calls));
        }
        return (text.to_string(), Vec::new());
    }

    let mut rest = String::with_capacity(text.len());
    let mut pos = 0;
    let mut calls = Vec::new();
    for f in kept {
        rest.push_str(&text[pos..f.start]);
        pos = f.end;
        calls.extend(f.calls);
    }
    rest.push_str(&text[pos..]);
    (collapse_blank_lines(&rest), number(calls))
}

fn number(calls: Vec<(String, String)>) -> Vec<RawToolCall> {
    calls
        .into_iter()
        .enumerate()
        .map(|(i, (name, arguments))| RawToolCall {
            id: format!("call_{}", i + 1),
            name,
            arguments,
        })
        .collect()
}

/// Argument keys models use for the call payload.
const ARG_KEYS: &[&str] = &["arguments", "parameters", "args", "input", "params"];
/// Keys that describe the call itself rather than its arguments.
const META_KEYS: &[&str] = &["name", "type", "id", "tool", "tool_name", "function"];

fn args_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "{}".into(),
        other => other.to_string(),
    }
}

/// One `(name, arguments)` pair from a call object. With `strict`, the
/// object must also carry an arguments key.
fn call_from_object(obj: &Map<String, Value>, strict: bool) -> Option<(String, String)> {
    if let Some(Value::Object(f)) = obj.get("function")
        && f.get("name").is_some_and(Value::is_string)
    {
        return call_from_object(f, strict);
    }
    let name = ["name", "tool_name", "tool", "function"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))?
        .trim()
        .to_string();
    if name.is_empty() {
        return None;
    }
    if let Some(args) = ARG_KEYS.iter().find_map(|k| obj.get(*k)) {
        return Some((name, args_text(args)));
    }
    if strict {
        return None;
    }
    // Flattened form: {"name": "recall_memory", "query": "cats"}.
    let rest: Map<String, Value> = obj
        .iter()
        .filter(|(k, _)| !META_KEYS.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Some((name, Value::Object(rest).to_string()))
}

fn calls_from_value(v: &Value, strict: bool) -> Vec<(String, String)> {
    match v {
        Value::Object(o) => call_from_object(o, strict).into_iter().collect(),
        Value::Array(items) => items
            .iter()
            .filter_map(|i| i.as_object().and_then(|o| call_from_object(o, strict)))
            .collect(),
        _ => Vec::new(),
    }
}

/// Last resort for a call body that does not parse: find the name and keep
/// the raw arguments for the watcher to repair.
fn salvage_call(inner: &str) -> Option<(String, String)> {
    let name_at = inner.find("\"name\"")?;
    let after = &inner[name_at + 6..];
    let q1 = after.find('"')?;
    let after_q = &after[q1 + 1..];
    let q2 = after_q.find('"')?;
    let name = after_q[..q2].trim().to_string();
    if name.is_empty() {
        return None;
    }
    let args = ["\"arguments\"", "\"parameters\""]
        .iter()
        .find_map(|k| inner.find(k).map(|i| i + k.len()))
        .and_then(|i| {
            let tail = &inner[i..];
            let open = tail.find(['{', '['])?;
            let body = &tail[open..];
            match balanced_end(body, 0) {
                Some(end) => Some(body[..end].to_string()),
                None => {
                    // Drop the brace that closes the outer call object.
                    let trimmed = body.trim_end();
                    let trimmed = trimmed.strip_suffix('}').unwrap_or(trimmed);
                    Some(trimmed.to_string())
                }
            }
        })
        .unwrap_or_else(|| "{}".into());
    Some((name, args))
}

fn parse_call_body(inner: &str) -> Vec<(String, String)> {
    if inner.contains(FUNCTION_OPEN) {
        return find_function_tags(inner)
            .into_iter()
            .flat_map(|f| f.calls)
            .collect();
    }
    if let Some(v) = extract_json(inner) {
        let calls = calls_from_value(&v, false);
        if !calls.is_empty() {
            return calls;
        }
    }
    if let Some(c) = salvage_call(inner) {
        return vec![c];
    }
    // Unreadable markup still counts as an attempt, so the watcher can
    // tell the model what went wrong.
    if inner.trim().is_empty() {
        Vec::new()
    } else {
        vec![(String::new(), inner.trim().to_string())]
    }
}

fn find_tool_call_tags(text: &str) -> Vec<Found> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find(TOOL_CALL_OPEN) {
        let start = from + rel;
        let body_start = start + TOOL_CALL_OPEN.len();
        let close = text[body_start..]
            .find(TOOL_CALL_CLOSE)
            .map(|i| body_start + i);
        let next_open = text[body_start..]
            .find(TOOL_CALL_OPEN)
            .map(|i| body_start + i);
        let (body_end, end) = match (close, next_open) {
            (Some(c), Some(n)) if n < c => (n, n),
            (Some(c), _) => (c, c + TOOL_CALL_CLOSE.len()),
            (None, Some(n)) => (n, n),
            (None, None) => (text.len(), text.len()),
        };
        out.push(Found {
            start,
            end,
            calls: parse_call_body(&text[body_start..body_end]),
        });
        from = end;
    }
    out
}

fn parse_parameter_tags(inner: &str) -> Option<String> {
    const P_OPEN: &str = "<parameter=";
    const P_CLOSE: &str = "</parameter>";
    if !inner.contains(P_OPEN) {
        return None;
    }
    let mut obj = Map::new();
    let mut from = 0;
    while let Some(rel) = inner[from..].find(P_OPEN) {
        let key_start = from + rel + P_OPEN.len();
        let Some(gt) = inner[key_start..].find('>') else {
            break;
        };
        let key = inner[key_start..key_start + gt]
            .trim()
            .trim_matches(['"', '\''])
            .to_string();
        let val_start = key_start + gt + 1;
        let val_end = inner[val_start..]
            .find(P_CLOSE)
            .or_else(|| inner[val_start..].find(P_OPEN))
            .map(|i| val_start + i)
            .unwrap_or(inner.len());
        let raw = inner[val_start..val_end].trim();
        let value =
            serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::String(raw.to_string()));
        if !key.is_empty() {
            obj.insert(key, value);
        }
        from = if inner[val_end..].starts_with(P_CLOSE) {
            val_end + P_CLOSE.len()
        } else {
            val_end
        };
    }
    Some(Value::Object(obj).to_string())
}

fn find_function_tags(text: &str) -> Vec<Found> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find(FUNCTION_OPEN) {
        let start = from + rel;
        let name_start = start + FUNCTION_OPEN.len();
        let Some(gt) = text[name_start..].find('>') else {
            break;
        };
        let name = text[name_start..name_start + gt]
            .trim()
            .trim_matches(['"', '\''])
            .to_string();
        let body_start = name_start + gt + 1;
        let close = text[body_start..]
            .find(FUNCTION_CLOSE)
            .map(|i| body_start + i);
        let next_open = text[body_start..]
            .find(FUNCTION_OPEN)
            .map(|i| body_start + i);
        let (body_end, end) = match (close, next_open) {
            (Some(c), Some(n)) if n < c => (n, n),
            (Some(c), _) => (c, c + FUNCTION_CLOSE.len()),
            (None, Some(n)) => (n, n),
            (None, None) => (text.len(), text.len()),
        };
        let body = text[body_start..body_end].trim();
        let args = parse_parameter_tags(body).unwrap_or_else(|| {
            if body.is_empty() {
                "{}".to_string()
            } else {
                body.to_string()
            }
        });
        out.push(Found {
            start,
            end,
            calls: if name.is_empty() {
                Vec::new()
            } else {
                vec![(name, args)]
            },
        });
        from = end;
    }
    out
}

fn find_mistral(text: &str) -> Vec<Found> {
    const ARGS: &str = "[ARGS]";
    const CALL_ID: &str = "[CALL_ID]";
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find(MISTRAL_MARKER) {
        let start = from + rel;
        let body = start + MISTRAL_MARKER.len();
        let ws = text[body..].len() - text[body..].trim_start().len();
        let p = body + ws;
        if text[p..].starts_with(['[', '{']) {
            let end = balanced_end(text, p).unwrap_or(text.len());
            let calls = extract_json(&text[p..end])
                .map(|v| calls_from_value(&v, false))
                .unwrap_or_default();
            out.push(Found { start, end, calls });
            from = end;
            continue;
        }
        // Newer format: [TOOL_CALLS]name[CALL_ID]id[ARGS]{...}
        let next_marker = text[p..]
            .find(MISTRAL_MARKER)
            .map(|i| p + i)
            .unwrap_or(text.len());
        let segment = &text[p..next_marker];
        let Some(args_at) = segment.find(ARGS) else {
            // Some hosted routes drop [ARGS]: [TOOL_CALLS]name{...}
            if let Some(brace) = segment.find('{')
                && let name = segment[..brace].trim()
                && !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
            {
                let json_start = p + brace;
                let end = balanced_end(text, json_start)
                    .unwrap_or(next_marker)
                    .min(next_marker);
                out.push(Found {
                    start,
                    end,
                    calls: vec![(name.to_string(), text[json_start..end].to_string())],
                });
                from = end;
                continue;
            }
            out.push(Found {
                start,
                end: next_marker,
                calls: Vec::new(),
            });
            from = next_marker;
            continue;
        };
        let head = &segment[..args_at];
        let name = head
            .split(CALL_ID)
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let args_start = p + args_at + ARGS.len();
        let lead = text[args_start..].len() - text[args_start..].trim_start().len();
        let json_start = args_start + lead;
        let end = if text[json_start..].starts_with(['{', '[']) {
            balanced_end(text, json_start)
                .unwrap_or(next_marker)
                .min(next_marker)
        } else {
            next_marker
        };
        let args = text[json_start..end].trim().to_string();
        out.push(Found {
            start,
            end,
            calls: if name.is_empty() {
                Vec::new()
            } else {
                vec![(name, args)]
            },
        });
        from = end;
    }
    out
}

/// A tool name written as plain text and followed by its arguments:
/// `send_sticker{"emoji": "😊"}`, `send_photo("1")`, `send_sticker emoji: 😊`,
/// or a tag that lost its `<`: `note_whereabouts>{...}</note_whereabouts>`.
/// Small models do this when a host drops native tool calls. Only names
/// with an underscore count, so ordinary words are never read as calls.
fn find_bare_named(text: &str, names: &[String]) -> Vec<Found> {
    let mut out = Vec::new();
    for name in names.iter().filter(|n| n.contains('_')) {
        let mut from = 0;
        while let Some(rel) = text[from..].find(name.as_str()) {
            let start = from + rel;
            let mut p = start + name.len();
            from = p;
            let word_before = text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '<' || c == '`');
            let word_after = text[p..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
            if word_before || word_after {
                continue;
            }
            // `name>{...}`, a tag with its `<` missing.
            let tag = text[p..].starts_with('>');
            if tag {
                p += 1;
            }
            p += text[p..].len() - text[p..].trim_start_matches([' ', ':']).len();
            let rest = &text[p..];
            let (args, end) = if rest.starts_with('{') {
                let mut end = balanced_end(text, p).unwrap_or(text.len());
                let args = text[p..end].to_string();
                let close = format!("</{name}>");
                let gap = text[end..].len() - text[end..].trim_start().len();
                if text[end + gap..].starts_with(&close) {
                    end += gap + close.len();
                }
                (args, end)
            } else if tag {
                continue;
            } else if let Some(inner) = rest.strip_prefix('(') {
                let Some(close) = inner.find(')') else {
                    continue;
                };
                let v = inner[..close].trim();
                let args = if v.starts_with('{') {
                    v.to_string()
                } else {
                    // One positional value; the watcher puts it into the
                    // tool's only parameter.
                    quote(v)
                };
                (args, p + 1 + close + 1)
            } else if let Some((key, val)) = rest
                .lines()
                .next()
                .and_then(|l| l.split_once(':'))
                .filter(|(k, _)| {
                    k.trim().chars().all(|c| c.is_ascii_lowercase() || c == '_')
                        && !k.trim().is_empty()
                })
            {
                let line_end = p + rest.find('\n').unwrap_or(rest.len());
                (
                    format!("{{{}: {}}}", quote(key.trim()), quote(val.trim())),
                    line_end,
                )
            } else {
                continue;
            };
            out.push(Found {
                start,
                end,
                calls: vec![(name.clone(), args)],
            });
            from = end.max(start + 1);
        }
    }
    out
}

/// A JSON string for `v`, unless it already is one or a number.
fn quote(v: &str) -> String {
    let v = v.trim();
    if (v.starts_with('"') && v.ends_with('"') && v.len() >= 2) || v.parse::<f64>().is_ok() {
        return v.to_string();
    }
    let v = v.trim_matches(['\'', '`']);
    serde_json::Value::String(v.to_string()).to_string()
}

fn find_named_tags(text: &str, names: &[String]) -> Vec<Found> {
    let mut out = Vec::new();
    for name in names.iter().filter(|n| !n.is_empty()) {
        let open = format!("<{name}");
        let close = format!("</{name}>");
        let mut from = 0;
        while let Some(rel) = text[from..].find(&open) {
            let start = from + rel;
            let mut p = start + open.len();
            // `<recall_memory_x` is another word, not this tool.
            if text[p..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                from = p;
                continue;
            }
            p += text[p..].len() - text[p..].trim_start_matches([' ', '>', ':', '(']).len();
            let (args, mut end) = if text[p..].starts_with('{') {
                let end = balanced_end(text, p).unwrap_or(text.len());
                (text[p..end].to_string(), end)
            } else {
                let stop = text[p..].find(&close).map(|i| p + i).unwrap_or(p);
                let body = text[p..stop].trim();
                let args = if body.is_empty() {
                    "{}".into()
                } else {
                    body.to_string()
                };
                (args, stop)
            };
            // Leftover brackets and the closing tag belong to the call.
            end += text[end..].len()
                - text[end..]
                    .trim_start_matches(['}', '{', ')', '>', ' '])
                    .len();
            if text[end..].starts_with(&close) {
                end += close.len();
            }
            out.push(Found {
                start,
                end,
                calls: vec![(name.clone(), args)],
            });
            from = end.max(start + 1);
        }
    }
    out
}

fn find_python_tag(text: &str) -> Vec<Found> {
    let Some(start) = text.find(PYTHON_TAG) else {
        return Vec::new();
    };
    let body = &text[start + PYTHON_TAG.len()..];
    let calls = match extract_json(body) {
        Some(v) => calls_from_value(&v, false),
        None if body.trim().is_empty() => Vec::new(),
        None => vec![(String::new(), body.trim().to_string())],
    };
    vec![Found {
        start,
        end: text.len(),
        calls,
    }]
}

fn find_fenced(text: &str) -> Vec<Found> {
    const LANGS: &[&str] = &[
        "",
        "json",
        "tool_call",
        "tool_code",
        "tool",
        "function",
        "function_call",
        "tool_calls",
    ];
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find("```") {
        let start = from + rel;
        let after = start + 3;
        let line_end = text[after..]
            .find('\n')
            .map(|i| after + i)
            .unwrap_or(text.len());
        let lang = text[after..line_end].trim().to_ascii_lowercase();
        let body_start = (line_end + 1).min(text.len());
        let Some(close_rel) = text[body_start..].find("```") else {
            break;
        };
        let body_end = body_start + close_rel;
        let end = body_end + 3;
        if LANGS.contains(&lang.as_str())
            && let Some(v) = extract_json(&text[body_start..body_end])
        {
            let calls = calls_from_value(&v, true);
            if !calls.is_empty() {
                out.push(Found { start, end, calls });
            }
        }
        from = end;
    }
    out
}

/// A reply that consists of a single call object or array of them.
fn bare_call(text: &str) -> Option<Vec<(String, String)>> {
    let t = text.trim();
    if !t.starts_with(['{', '[']) {
        return None;
    }
    let end = balanced_end(t, 0)?;
    if !t[end..].trim().is_empty() {
        return None;
    }
    let v: Value = serde_json::from_str(&t[..end])
        .ok()
        .or_else(|| extract_json(&t[..end]))?;
    let calls = calls_from_value(&v, true);
    (!calls.is_empty()).then_some(calls)
}
