//! Tool call auto-correction: fixes names, malformed JSON and arguments
//! that do not match the tool's schema.

use std::fmt;

use oshi_core::config::WatcherConfig;
use oshi_core::tool::{ToolCall, ToolSpec};
use oshi_llm::json::extract_json;
use oshi_llm::types::RawToolCall;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

/// One automatic fix applied to a tool call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Correction {
    NameCorrected {
        from: String,
        to: String,
    },
    /// The arguments were not valid JSON and were repaired.
    ArgumentsRepaired,
    /// The arguments were wrapped in `{"arguments": ...}`, a JSON string or similar.
    ArgumentsUnwrapped,
    FieldRenamed {
        from: String,
        to: String,
    },
    TypeCoerced {
        field: String,
        to: String,
    },
    EnumMatched {
        field: String,
        from: String,
        to: String,
    },
    FieldDropped {
        field: String,
    },
    DefaultFilled {
        field: String,
    },
    WrappedInArray {
        field: String,
    },
}

/// A call that could not be fixed.
#[derive(Debug, Clone, PartialEq)]
pub enum FixError {
    UnknownTool {
        name: String,
        suggestions: Vec<String>,
    },
    MissingRequired {
        tool: String,
        fields: Vec<String>,
    },
    Unparseable {
        tool: String,
        detail: String,
    },
}

impl fmt::Display for FixError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FixError::UnknownTool { name, suggestions } => {
                write!(f, "unknown tool `{name}`")?;
                if !suggestions.is_empty() {
                    write!(f, " (did you mean {}?)", backticked(suggestions, " or "))?;
                }
                Ok(())
            }
            FixError::MissingRequired { tool, fields } => {
                write!(
                    f,
                    "`{tool}` is missing required arguments: {}",
                    backticked(fields, ", ")
                )
            }
            FixError::Unparseable { tool, detail } => {
                write!(f, "arguments for `{tool}` are invalid: {detail}")
            }
        }
    }
}

impl std::error::Error for FixError {}

/// A call ready to run, with the fixes that were needed.
#[derive(Debug, Clone, PartialEq)]
pub struct FixedCall {
    pub call: ToolCall,
    pub corrections: Vec<Correction>,
}

pub(crate) fn backticked(items: &[String], sep: &str) -> String {
    items
        .iter()
        .map(|s| format!("`{s}`"))
        .collect::<Vec<_>>()
        .join(sep)
}

/// Resolves the tool name and validates the arguments against the spec.
///
/// With `autocorrect_tools` off only an exact name and strictly valid JSON
/// are accepted, and arguments pass through unchanged.
pub fn fix_tool_call(
    raw: &RawToolCall,
    specs: &[ToolSpec],
    cfg: &WatcherConfig,
) -> Result<FixedCall, FixError> {
    let (fixed, missing) = fix_inner(raw, specs, cfg)?;
    if !missing.is_empty() {
        return Err(FixError::MissingRequired {
            tool: fixed.call.name,
            fields: missing,
        });
    }
    Ok(fixed)
}

/// Like [`fix_tool_call`] but returns missing required fields instead of
/// failing on them.
pub(crate) fn fix_inner(
    raw: &RawToolCall,
    specs: &[ToolSpec],
    cfg: &WatcherConfig,
) -> Result<(FixedCall, Vec<String>), FixError> {
    let mut corrections = Vec::new();
    let spec = resolve_name(&raw.name, specs, cfg, &mut corrections)?;
    let tool = spec.name.clone();
    let unparseable = |detail: String| FixError::Unparseable {
        tool: tool.clone(),
        detail,
    };

    let mut missing = Vec::new();
    let arguments = if cfg.autocorrect_tools {
        let value = parse_lenient(&raw.arguments, spec, &mut corrections).map_err(unparseable)?;
        let obj = to_object(value, spec, &mut corrections).map_err(unparseable)?;
        let schema = &spec.parameters;
        let obj = validate_object(obj, schema, "", cfg, &mut corrections, &mut missing)
            .map_err(unparseable)?;
        Value::Object(obj)
    } else {
        let t = raw.arguments.trim();
        let value = if t.is_empty() {
            Value::Object(Map::new())
        } else {
            serde_json::from_str::<Value>(t)
                .map_err(|e| unparseable(format!("not valid JSON: {e}")))?
        };
        let Value::Object(obj) = value else {
            return Err(unparseable("arguments must be a JSON object".into()));
        };
        for r in required(&spec.parameters) {
            if !obj.contains_key(r) {
                missing.push(r.to_string());
            }
        }
        Value::Object(obj)
    };
    corrections.dedup();

    Ok((
        FixedCall {
            call: ToolCall {
                id: raw.id.clone(),
                name: tool,
                arguments,
            },
            corrections,
        },
        missing,
    ))
}

/// Lowercase snake form of an identifier: `recallMemory`, `Recall-Memory`
/// and `recall memory` all become `recall_memory`.
pub fn normalize_ident(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    let mut prev: Option<char> = None;
    for c in s.trim().chars() {
        if c.is_alphanumeric() {
            if c.is_uppercase()
                && prev.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit())
                && !out.ends_with('_')
            {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
        prev = Some(c);
    }
    while out.ends_with('_') {
        out.pop();
    }
    out
}

fn similarity(a: &str, b: &str) -> f64 {
    strsim::jaro_winkler(a, b).max(strsim::normalized_levenshtein(a, b))
}

/// The single best candidate at or above `threshold`, if it clearly beats
/// the runner-up.
fn best_match<'a>(
    target: &str,
    candidates: impl Iterator<Item = &'a str>,
    threshold: f64,
) -> Option<&'a str> {
    let mut scored: Vec<(f64, &str)> = candidates
        .map(|c| (similarity(target, &normalize_ident(c)), c))
        .filter(|(s, _)| *s >= threshold)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    match scored.as_slice() {
        [] => None,
        [(_, only)] => Some(only),
        [(best, name), (second, _), ..] => (best - second >= 0.05).then_some(*name),
    }
}

const NAME_PREFIXES: &[&str] = &[
    "functions.",
    "function.",
    "tools.",
    "tool.",
    "default_api.",
    "functions:",
    "tool:",
];

fn resolve_name<'a>(
    name: &str,
    specs: &'a [ToolSpec],
    cfg: &WatcherConfig,
    corrections: &mut Vec<Correction>,
) -> Result<&'a ToolSpec, FixError> {
    if let Some(s) = specs.iter().find(|s| s.name == name) {
        return Ok(s);
    }
    let unknown = || FixError::UnknownTool {
        name: name.to_string(),
        suggestions: suggestions(name, specs),
    };
    if !cfg.autocorrect_tools {
        return Err(unknown());
    }
    let mut cleaned = name.trim().trim_matches(['`', '"', '\'']).trim();
    for p in NAME_PREFIXES {
        if let Some(rest) = cleaned.strip_prefix(p) {
            cleaned = rest;
        }
    }
    let cleaned = cleaned.trim_end_matches("()").trim();
    let norm = normalize_ident(cleaned);
    if norm.is_empty() {
        return Err(unknown());
    }
    let pick = specs.iter().find(|s| s.name == cleaned).or_else(|| {
        let same: Vec<&ToolSpec> = specs
            .iter()
            .filter(|s| normalize_ident(&s.name) == norm)
            .collect();
        match same.as_slice() {
            [one] => Some(*one),
            _ => best_match(
                &norm,
                specs.iter().map(|s| s.name.as_str()),
                cfg.tool_name_similarity,
            )
            .and_then(|n| specs.iter().find(|s| s.name == n)),
        }
    });
    match pick {
        Some(s) => {
            corrections.push(Correction::NameCorrected {
                from: name.to_string(),
                to: s.name.clone(),
            });
            Ok(s)
        }
        None => Err(unknown()),
    }
}

/// Up to three tool names that resemble `name`.
fn suggestions(name: &str, specs: &[ToolSpec]) -> Vec<String> {
    let norm = normalize_ident(name);
    let mut scored: Vec<(f64, &str)> = specs
        .iter()
        .map(|s| {
            (
                similarity(&norm, &normalize_ident(&s.name)),
                s.name.as_str(),
            )
        })
        .filter(|(score, _)| *score >= 0.5)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored
        .into_iter()
        .take(3)
        .map(|(_, n)| n.to_string())
        .collect()
}

fn properties(schema: &Value) -> Option<&Map<String, Value>> {
    schema.get("properties").and_then(Value::as_object)
}

fn required(schema: &Value) -> Vec<&str> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// The property a bare value most likely belongs to: the only property,
/// or the only required one.
fn sole_property(spec: &ToolSpec) -> Option<String> {
    let props = properties(&spec.parameters)?;
    if props.len() == 1 {
        return props.keys().next().cloned();
    }
    match required(&spec.parameters).as_slice() {
        [one] => Some((*one).to_string()),
        _ => None,
    }
}

fn parse_lenient(
    raw: &str,
    spec: &ToolSpec,
    corrections: &mut Vec<Correction>,
) -> Result<Value, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    match serde_json::from_str::<Value>(t) {
        Ok(v) => Ok(v),
        Err(e) => {
            if let Some(v) = extract_json(t)
                && (v.is_object() || v.is_array())
            {
                corrections.push(Correction::ArgumentsRepaired);
                return Ok(v);
            }
            // A bare value such as `cats` for a one-argument tool.
            if !t.starts_with(['{', '['])
                && let Some(prop) = sole_property(spec)
            {
                corrections.push(Correction::ArgumentsRepaired);
                let mut m = Map::new();
                m.insert(prop, Value::String(t.trim_matches(['"', '\'']).to_string()));
                return Ok(Value::Object(m));
            }
            Err(format!("not valid JSON: {e}"))
        }
    }
}

const WRAPPER_KEYS: &[&str] = &[
    "arguments",
    "parameters",
    "input",
    "args",
    "params",
    "kwargs",
    // copied from the schema by small models
    "properties",
];
const CALL_META_KEYS: &[&str] = &["name", "type", "id", "tool", "tool_name", "function"];

/// The payload of an object that wraps the real arguments, such as
/// `{"arguments": {...}}` or a whole echoed call `{"name": .., "parameters": {..}}`.
fn wrapper_payload(obj: &Map<String, Value>, props: Option<&Map<String, Value>>) -> Option<Value> {
    let is_prop = |k: &str| props.is_some_and(|p| p.contains_key(k));
    if let Some(Value::Object(f)) = obj.get("function")
        && !is_prop("function")
        && obj
            .keys()
            .all(|k| CALL_META_KEYS.contains(&k.as_str()) && !is_prop(k))
        && let Some(inner) = WRAPPER_KEYS.iter().find_map(|k| f.get(*k))
    {
        return Some(inner.clone());
    }
    let wrapper = WRAPPER_KEYS
        .iter()
        .find(|k| obj.contains_key(**k) && !is_prop(k))?;
    let others_ok = obj
        .keys()
        .filter(|k| k.as_str() != *wrapper)
        .all(|k| CALL_META_KEYS.contains(&k.as_str()) && !is_prop(k));
    if !others_ok {
        return None;
    }
    let payload = obj.get(*wrapper)?;
    match payload {
        Value::Object(_) | Value::Null => Some(payload.clone()),
        Value::String(s) => parse_object_text(s).map(Value::Object),
        _ => None,
    }
}

fn parse_object_text(s: &str) -> Option<Map<String, Value>> {
    let v = serde_json::from_str::<Value>(s.trim())
        .ok()
        .or_else(|| extract_json(s))?;
    match v {
        Value::Object(o) => Some(o),
        _ => None,
    }
}

fn to_object(
    mut value: Value,
    spec: &ToolSpec,
    corrections: &mut Vec<Correction>,
) -> Result<Map<String, Value>, String> {
    let props = properties(&spec.parameters);
    for _ in 0..4 {
        value = match value {
            Value::Object(o) => match wrapper_payload(&o, props) {
                Some(inner) => {
                    corrections.push(Correction::ArgumentsUnwrapped);
                    inner
                }
                None => return Ok(o),
            },
            Value::Null => return Ok(Map::new()),
            Value::String(s) => {
                if let Some(o) = parse_object_text(&s) {
                    corrections.push(Correction::ArgumentsUnwrapped);
                    Value::Object(o)
                } else if let Some(prop) = sole_property(spec) {
                    corrections.push(Correction::ArgumentsRepaired);
                    let mut m = Map::new();
                    m.insert(prop, Value::String(s));
                    return Ok(m);
                } else {
                    return Err("arguments must be a JSON object, got a string".into());
                }
            }
            Value::Array(mut items) if items.len() == 1 && items[0].is_object() => {
                corrections.push(Correction::ArgumentsUnwrapped);
                items.remove(0)
            }
            other => {
                if let Some(prop) = sole_property(spec) {
                    corrections.push(Correction::ArgumentsRepaired);
                    let mut m = Map::new();
                    m.insert(prop, other);
                    return Ok(m);
                }
                return Err("arguments must be a JSON object".into());
            }
        };
    }
    match value {
        Value::Object(o) => Ok(o),
        _ => Err("arguments are nested too deeply".into()),
    }
}

/// Finds the property an unknown argument name was meant to be.
fn match_field(key: &str, candidates: &[&str], threshold: f64) -> Option<String> {
    let norm = normalize_ident(key);
    if norm.is_empty() {
        return None;
    }
    let same: Vec<&&str> = candidates
        .iter()
        .filter(|c| normalize_ident(c) == norm)
        .collect();
    if let [one] = same.as_slice() {
        return Some((**one).to_string());
    }
    let prefixed: Vec<&&str> = candidates
        .iter()
        .filter(|c| {
            let cn = normalize_ident(c);
            cn.starts_with(&norm) || norm.starts_with(&format!("{cn}_"))
        })
        .collect();
    if let [one] = prefixed.as_slice() {
        return Some((**one).to_string());
    }
    best_match(&norm, candidates.iter().copied(), threshold).map(str::to_string)
}

fn additional_allowed(schema: &Value) -> bool {
    match schema.get("additionalProperties") {
        Some(Value::Bool(b)) => *b,
        Some(Value::Object(_)) => true,
        _ => false,
    }
}

fn validate_object(
    mut obj: Map<String, Value>,
    schema: &Value,
    path: &str,
    cfg: &WatcherConfig,
    corrections: &mut Vec<Correction>,
    missing: &mut Vec<String>,
) -> Result<Map<String, Value>, String> {
    let Some(props) = properties(schema) else {
        return Ok(obj);
    };
    let req = required(schema);

    // Unknown names first, so a renamed field is coerced like any other.
    let unknown: Vec<String> = obj
        .keys()
        .filter(|k| !props.contains_key(*k))
        .cloned()
        .collect();
    for key in &unknown {
        let free: Vec<&str> = props
            .keys()
            .map(String::as_str)
            .filter(|p| !obj.contains_key(*p))
            .collect();
        if let Some(target) = match_field(key, &free, cfg.tool_name_similarity)
            && let Some(v) = obj.remove(key)
        {
            corrections.push(Correction::FieldRenamed {
                from: format!("{path}{key}"),
                to: format!("{path}{target}"),
            });
            obj.insert(target, v);
        }
    }
    // One stray argument and one missing required one: almost always the same thing.
    let stray: Vec<String> = obj
        .keys()
        .filter(|k| !props.contains_key(*k))
        .cloned()
        .collect();
    let absent: Vec<&str> = req
        .iter()
        .copied()
        .filter(|r| !obj.contains_key(*r))
        .collect();
    if let ([key], [target]) = (stray.as_slice(), absent.as_slice())
        && let Some(v) = obj.remove(key)
    {
        corrections.push(Correction::FieldRenamed {
            from: format!("{path}{key}"),
            to: format!("{path}{target}"),
        });
        obj.insert((*target).to_string(), v);
    }
    if !additional_allowed(schema) {
        let stray: Vec<String> = obj
            .keys()
            .filter(|k| !props.contains_key(*k))
            .cloned()
            .collect();
        for key in stray {
            obj.remove(&key);
            corrections.push(Correction::FieldDropped {
                field: format!("{path}{key}"),
            });
        }
    }

    for (name, sub) in props {
        let Some(v) = obj.remove(name) else {
            continue;
        };
        let field = format!("{path}{name}");
        match coerce(v, sub, &field, cfg, corrections, missing) {
            Ok(Some(v)) => {
                obj.insert(name.clone(), v);
            }
            Ok(None) => {}
            Err(e) if req.contains(&name.as_str()) => return Err(e),
            Err(_) => corrections.push(Correction::FieldDropped { field }),
        }
    }

    for (name, sub) in props {
        if !obj.contains_key(name)
            && let Some(d) = sub.get("default")
        {
            obj.insert(name.clone(), d.clone());
            corrections.push(Correction::DefaultFilled {
                field: format!("{path}{name}"),
            });
        }
    }
    for r in req {
        if !obj.contains_key(r) {
            missing.push(format!("{path}{r}"));
        }
    }
    Ok(obj)
}

fn schema_types(schema: &Value) -> Vec<&str> {
    match schema.get("type") {
        Some(Value::String(t)) => vec![t.as_str()],
        Some(Value::Array(ts)) => ts.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

fn matches_type(v: &Value, t: &str) -> bool {
    match t {
        "string" => v.is_string(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "null" => v.is_null(),
        _ => true,
    }
}

fn scalar_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn to_integer(f: f64) -> Option<Value> {
    if !f.is_finite() || f.abs() > 9.0e15 {
        return None;
    }
    Some(Value::Number(Number::from(f.round() as i64)))
}

fn parse_number(s: &str) -> Option<f64> {
    let t = s.trim();
    t.parse::<f64>()
        .ok()
        .or_else(|| t.replace(',', ".").parse::<f64>().ok())
        .filter(|f| f.is_finite())
}

/// Converts `v` to JSON Schema type `t`. Returns the value and whether it
/// was wrapped into an array.
fn convert(v: &Value, t: &str) -> Option<(Value, bool)> {
    match t {
        "string" => match v {
            Value::Number(_) | Value::Bool(_) => scalar_text(v).map(|s| (Value::String(s), false)),
            Value::Array(a) if a.len() == 1 => {
                scalar_text(&a[0]).map(|s| (Value::String(s), false))
            }
            Value::Array(_) | Value::Object(_) => Some((Value::String(v.to_string()), false)),
            _ => None,
        },
        "integer" => match v {
            Value::String(s) => parse_number(s).and_then(to_integer).map(|n| (n, false)),
            Value::Number(n) => n.as_f64().and_then(to_integer).map(|n| (n, false)),
            Value::Array(a) if a.len() == 1 => convert(&a[0], t),
            _ => None,
        },
        "number" => match v {
            Value::String(s) => parse_number(s)
                .and_then(Number::from_f64)
                .map(|n| (Value::Number(n), false)),
            Value::Array(a) if a.len() == 1 => convert(&a[0], t),
            _ => None,
        },
        "boolean" => match v {
            Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "y" | "1" | "on" => Some((Value::Bool(true), false)),
                "false" | "no" | "n" | "0" | "off" => Some((Value::Bool(false), false)),
                _ => None,
            },
            Value::Number(n) => match n.as_f64() {
                Some(1.0) => Some((Value::Bool(true), false)),
                Some(0.0) => Some((Value::Bool(false), false)),
                _ => None,
            },
            Value::Array(a) if a.len() == 1 => convert(&a[0], t),
            _ => None,
        },
        "array" => match v {
            Value::String(s) if s.trim_start().starts_with('[') => {
                match serde_json::from_str::<Value>(s.trim()) {
                    Ok(Value::Array(a)) => Some((Value::Array(a), false)),
                    _ => Some((Value::Array(vec![v.clone()]), true)),
                }
            }
            Value::Array(_) | Value::Null => None,
            other => Some((Value::Array(vec![other.clone()]), true)),
        },
        "object" => match v {
            Value::String(s) => parse_object_text(s).map(|o| (Value::Object(o), false)),
            _ => None,
        },
        _ => None,
    }
}

fn fuzzy_enum(v: &Value, options: &[Value], threshold: f64) -> Option<Value> {
    let text = scalar_text(v)?;
    let lower = text.trim().to_lowercase();
    let norm = normalize_ident(&text);
    let as_text: Vec<(String, &Value)> = options
        .iter()
        .filter_map(|o| scalar_text(o).map(|s| (s, o)))
        .collect();
    if let Some((_, o)) = as_text.iter().find(|(s, _)| s.to_lowercase() == lower) {
        return Some((*o).clone());
    }
    let same: Vec<&Value> = as_text
        .iter()
        .filter(|(s, _)| normalize_ident(s) == norm)
        .map(|(_, o)| *o)
        .collect();
    if let [one] = same.as_slice() {
        return Some((*one).clone());
    }
    if norm.is_empty() {
        return None;
    }
    let names: Vec<&str> = as_text.iter().map(|(s, _)| s.as_str()).collect();
    let hit = best_match(&norm, names.iter().copied(), threshold)?;
    as_text
        .iter()
        .find(|(s, _)| s == hit)
        .map(|(_, o)| (*o).clone())
}

fn coerce(
    v: Value,
    schema: &Value,
    field: &str,
    cfg: &WatcherConfig,
    corrections: &mut Vec<Correction>,
    missing: &mut Vec<String>,
) -> Result<Option<Value>, String> {
    let types = schema_types(schema);
    if v.is_null() {
        let nullable = types.is_empty() || types.contains(&"null");
        return Ok(nullable.then_some(Value::Null));
    }
    let mut v = v;
    if !types.is_empty() && !types.iter().any(|t| matches_type(&v, t)) {
        let converted = types
            .iter()
            .filter(|t| **t != "null")
            .find_map(|t| convert(&v, t).map(|(c, wrapped)| (c, wrapped, *t)));
        match converted {
            Some((c, wrapped, t)) => {
                corrections.push(if wrapped {
                    Correction::WrappedInArray {
                        field: field.to_string(),
                    }
                } else {
                    Correction::TypeCoerced {
                        field: field.to_string(),
                        to: t.to_string(),
                    }
                });
                v = c;
            }
            None => return Err(format!("argument `{field}` must be {}", types.join(" or "))),
        }
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array)
        && !options.contains(&v)
    {
        match fuzzy_enum(&v, options, cfg.tool_name_similarity) {
            Some(m) => {
                corrections.push(Correction::EnumMatched {
                    field: field.to_string(),
                    from: scalar_text(&v).unwrap_or_else(|| v.to_string()),
                    to: scalar_text(&m).unwrap_or_else(|| m.to_string()),
                });
                v = m;
            }
            None => {
                let allowed: Vec<String> = options
                    .iter()
                    .map(|o| scalar_text(o).unwrap_or_else(|| o.to_string()))
                    .collect();
                return Err(format!(
                    "argument `{field}` must be one of {}",
                    backticked(&allowed, ", ")
                ));
            }
        }
    }
    match v {
        Value::Object(o) if properties(schema).is_some() => {
            let o = validate_object(o, schema, &format!("{field}."), cfg, corrections, missing)?;
            Ok(Some(Value::Object(o)))
        }
        Value::Array(items) if schema.get("items").is_some_and(Value::is_object) => {
            let item_schema = &schema["items"];
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.into_iter().enumerate() {
                let f = format!("{field}[{i}]");
                match coerce(item, item_schema, &f, cfg, corrections, missing) {
                    Ok(Some(x)) => out.push(x),
                    Ok(None) => {}
                    Err(_) => corrections.push(Correction::FieldDropped { field: f }),
                }
            }
            Ok(Some(Value::Array(out)))
        }
        other => Ok(Some(other)),
    }
}

/// Short system note telling the model what was fixed in its call, or an
/// empty string when nothing worth mentioning changed.
pub fn correction_notice(tool: &str, corrections: &[Correction]) -> String {
    let parts: Vec<String> = corrections
        .iter()
        .filter_map(|c| match c {
            Correction::NameCorrected { from, to } => Some(format!("name `{from}` → `{to}`")),
            Correction::ArgumentsRepaired => Some("arguments were not valid JSON".into()),
            Correction::ArgumentsUnwrapped => {
                Some("arguments were wrapped in an extra layer".into())
            }
            Correction::FieldRenamed { from, to } => Some(format!("argument `{from}` → `{to}`")),
            Correction::TypeCoerced { field, to } => {
                Some(format!("`{field}` must be {}", with_article(to)))
            }
            Correction::EnumMatched { field, from, to } => {
                Some(format!("`{field}` value `{from}` → `{to}`"))
            }
            Correction::FieldDropped { field } => {
                Some(format!("unknown argument `{field}` was ignored"))
            }
            Correction::WrappedInArray { field } => Some(format!("`{field}` must be a list")),
            Correction::DefaultFilled { .. } => None,
        })
        .collect();
    if parts.is_empty() {
        return String::new();
    }
    format!(
        "System note: your call to `{tool}` was malformed and was fixed automatically ({}). Use the exact tool and argument names next time.",
        parts.join("; ")
    )
}

pub(crate) fn with_article(t: &str) -> String {
    match t {
        "integer" | "object" | "array" => format!("an {t}"),
        "string" | "number" | "boolean" => format!("a {t}"),
        other => other.to_string(),
    }
}
