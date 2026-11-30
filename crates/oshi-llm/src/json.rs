//! Lenient JSON extraction for model output.
//!
//! Models wrap JSON in prose and code fences and make small syntax
//! mistakes. [`extract_json`] finds the first object or array and repairs
//! the common mistakes before parsing.

use serde_json::Value;

/// Candidate start positions tried before giving up.
const MAX_CANDIDATES: usize = 16;

/// Finds and parses the first JSON object or array in `text`.
///
/// Strips code fences and surrounding prose. When strict parsing fails it
/// repairs trailing commas, single-quoted strings, unquoted keys and
/// values, Python `True`/`False`/`None`, smart quotes, comments, missing
/// commas, raw newlines in strings and unclosed brackets.
pub fn extract_json(text: &str) -> Option<Value> {
    extract(text, Want::Any)
}

/// Like [`extract_json`], but only an object counts. An object inside an
/// array is still found.
pub fn extract_json_object(text: &str) -> Option<Value> {
    extract(text, Want::Object)
}

/// A number, also from a numeric string like `"+0.2"`. Only finite values.
pub fn lenient_number(v: &Value) -> Option<f64> {
    let n = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_start_matches('+').parse::<f64>().ok(),
        Value::Bool(_) | Value::Null | Value::Array(_) | Value::Object(_) => None,
    }?;
    n.is_finite().then_some(n)
}

/// Which top-level values the caller takes.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    Any,
    Object,
}

impl Want {
    fn accepts(self, v: &Value) -> bool {
        v.is_object() || (self == Want::Any && v.is_array())
    }

    /// Brackets a candidate may start with.
    fn openers(self) -> &'static [char] {
        match self {
            Want::Any => &['{', '['],
            Want::Object => &['{'],
        }
    }
}

fn extract(text: &str, want: Want) -> Option<Value> {
    let trimmed = text.trim().trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed)
        && want.accepts(&v)
    {
        return Some(v);
    }
    for block in fenced_blocks(trimmed) {
        if let Some(v) = extract_from(block, want) {
            return Some(v);
        }
    }
    extract_from(trimmed, want)
}

/// Contents of every ``` fenced block, without the language tag.
fn fenced_blocks(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("```") {
        let after = &rest[open + 3..];
        let body_start = after.find('\n').map(|i| i + 1).unwrap_or(after.len());
        // A tag line that already holds JSON, like ```{"a":1}```.
        let tag = &after[..body_start];
        let body_from = if tag.trim_start().starts_with(['{', '[']) {
            0
        } else {
            body_start
        };
        let body = &after[body_from..];
        match body.find("```") {
            Some(close) => {
                out.push(&body[..close]);
                rest = &body[close + 3..];
            }
            None => {
                out.push(body);
                break;
            }
        }
    }
    out
}

fn extract_from(text: &str, want: Want) -> Option<Value> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(text)
        && want.accepts(&v)
    {
        return Some(v);
    }
    let candidates = candidate_spans(text, want.openers());
    for &(start, end) in &candidates {
        if let Ok(v) = serde_json::from_str::<Value>(&text[start..end])
            && want.accepts(&v)
        {
            return Some(v);
        }
    }
    for &(start, _) in &candidates {
        if let Some(fixed) = repair(&text[start..])
            && let Ok(v) = serde_json::from_str::<Value>(&fixed)
            && want.accepts(&v)
        {
            return Some(v);
        }
    }
    None
}

/// Top-level spans that open with one of `openers`. A span that never
/// closes runs to the end of the text.
fn candidate_spans(text: &str, openers: &[char]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut from = 0;
    while spans.len() < MAX_CANDIDATES {
        let Some(rel) = text[from..].find(openers) else {
            break;
        };
        let start = from + rel;
        match balanced_end(text, start) {
            Some(end) => {
                spans.push((start, end));
                from = end;
            }
            None => {
                spans.push((start, text.len()));
                break;
            }
        }
    }
    spans
}

fn is_double_quote(c: char) -> bool {
    matches!(c, '"' | '\u{201c}' | '\u{201d}')
}

fn is_single_quote(c: char) -> bool {
    matches!(c, '\'' | '\u{2018}' | '\u{2019}')
}

/// Byte index just past the bracket that closes the one at `start`.
/// String aware; single quotes only count as delimiters in positions
/// where a JSON string could start or end.
pub(crate) fn balanced_end(text: &str, start: usize) -> Option<usize> {
    let chars: Vec<(usize, char)> = text[start..].char_indices().collect();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escape = false;
    let mut prev_sig = ' ';
    let mut i = 0;
    while i < chars.len() {
        let (off, c) = chars[i];
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if (q == '"' && is_double_quote(c))
                || (q == '\'' && is_single_quote(c) && closes_single(&chars, i))
            {
                quote = None;
                prev_sig = '"';
            }
            i += 1;
            continue;
        }
        match c {
            c if is_double_quote(c) => quote = Some('"'),
            c if is_single_quote(c) && matches!(prev_sig, '{' | '[' | ',' | ':') => {
                quote = Some('\'')
            }
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(start + off + c.len_utf8());
                }
            }
            _ => {}
        }
        if !c.is_whitespace() {
            prev_sig = c;
        }
        i += 1;
    }
    None
}

fn closes_single(chars: &[(usize, char)], i: usize) -> bool {
    let mut j = i + 1;
    while j < chars.len() && chars[j].1.is_whitespace() {
        j += 1;
    }
    j >= chars.len() || matches!(chars[j].1, ',' | '}' | ']' | ':')
}

#[derive(Clone, Copy, PartialEq)]
enum ObjState {
    Key,
    Colon,
    Value,
    Comma,
}

#[derive(Clone, Copy, PartialEq)]
enum ArrState {
    Value,
    Comma,
}

#[derive(Clone, Copy)]
enum Ctx {
    Obj(ObjState),
    Arr(ArrState),
}

/// What the parser expects at the current position.
#[derive(PartialEq)]
enum Expect {
    Key,
    Colon,
    ObjValue,
    ArrValue,
    Comma,
}

struct Repairer {
    chars: Vec<char>,
    i: usize,
    out: String,
    stack: Vec<Ctx>,
}

/// Rewrites near-JSON starting at an opening bracket into valid JSON.
/// Stops when the first top-level container closes.
fn repair(src: &str) -> Option<String> {
    let mut r = Repairer {
        chars: src.chars().collect(),
        i: 0,
        out: String::with_capacity(src.len() + 16),
        stack: Vec::new(),
    };
    r.run()
}

impl Repairer {
    fn expecting(&self) -> Expect {
        match self.stack.last() {
            None => Expect::ArrValue,
            Some(Ctx::Obj(ObjState::Key)) => Expect::Key,
            Some(Ctx::Obj(ObjState::Colon)) => Expect::Colon,
            Some(Ctx::Obj(ObjState::Value)) => Expect::ObjValue,
            Some(Ctx::Obj(ObjState::Comma)) | Some(Ctx::Arr(ArrState::Comma)) => Expect::Comma,
            Some(Ctx::Arr(ArrState::Value)) => Expect::ArrValue,
        }
    }

    fn set_top(&mut self, ctx: Ctx) {
        if let Some(top) = self.stack.last_mut() {
            *top = ctx;
        }
    }

    /// Called before writing a value: inserts a missing comma or colon.
    fn before_value(&mut self) -> bool {
        match self.expecting() {
            Expect::Comma => {
                self.out.push(',');
                match self.stack.last() {
                    Some(Ctx::Obj(_)) => {
                        // A value where a key belongs: the model forgot the key.
                        return false;
                    }
                    _ => self.set_top(Ctx::Arr(ArrState::Value)),
                }
            }
            Expect::Colon => {
                self.out.push(':');
                self.set_top(Ctx::Obj(ObjState::Value));
            }
            Expect::Key => return false,
            Expect::ObjValue | Expect::ArrValue => {}
        }
        true
    }

    fn after_value(&mut self) {
        match self.stack.last() {
            Some(Ctx::Obj(_)) => self.set_top(Ctx::Obj(ObjState::Comma)),
            Some(Ctx::Arr(_)) => self.set_top(Ctx::Arr(ArrState::Comma)),
            None => {}
        }
    }

    /// Writes a string where a key or value is expected.
    fn emit_string(&mut self, s: &str) -> bool {
        let encoded = serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
        match self.expecting() {
            Expect::Key => {
                self.out.push_str(&encoded);
                self.set_top(Ctx::Obj(ObjState::Colon));
                true
            }
            Expect::Comma if matches!(self.stack.last(), Some(Ctx::Obj(_))) => {
                self.out.push(',');
                self.out.push_str(&encoded);
                self.set_top(Ctx::Obj(ObjState::Colon));
                true
            }
            _ => {
                if !self.before_value() {
                    return false;
                }
                self.out.push_str(&encoded);
                self.after_value();
                true
            }
        }
    }

    fn emit_raw_value(&mut self, raw: &str) -> bool {
        if !self.before_value() {
            return false;
        }
        self.out.push_str(raw);
        self.after_value();
        true
    }

    fn open(&mut self, c: char) -> bool {
        if self.stack.is_empty() && !self.out.is_empty() {
            return false;
        }
        if !self.stack.is_empty() && !self.before_value() {
            return false;
        }
        self.out.push(c);
        self.stack.push(if c == '{' {
            Ctx::Obj(ObjState::Key)
        } else {
            Ctx::Arr(ArrState::Value)
        });
        true
    }

    /// Closes the innermost container. Returns true when the root closed.
    fn close(&mut self) -> bool {
        let Some(top) = self.stack.pop() else {
            return true;
        };
        match top {
            Ctx::Obj(state) => {
                match state {
                    ObjState::Colon => self.out.push_str(":null"),
                    ObjState::Value => self.out.push_str("null"),
                    ObjState::Key => {
                        if self.out.ends_with(',') {
                            self.out.pop();
                        }
                    }
                    ObjState::Comma => {}
                }
                self.out.push('}');
            }
            Ctx::Arr(_) => {
                if self.out.ends_with(',') {
                    self.out.pop();
                }
                self.out.push(']');
            }
        }
        self.after_value();
        self.stack.is_empty()
    }

    fn peek(&self, k: usize) -> Option<char> {
        self.chars.get(self.i + k).copied()
    }

    fn run(&mut self) -> Option<String> {
        while self.i < self.chars.len() {
            let c = self.chars[self.i];
            if c.is_whitespace() {
                self.i += 1;
                continue;
            }
            if c == '/' && self.peek(1) == Some('/') {
                self.skip_line();
                continue;
            }
            if c == '/' && self.peek(1) == Some('*') {
                self.skip_block_comment();
                continue;
            }
            if c == '#' && matches!(self.expecting(), Expect::Key | Expect::Comma) {
                self.skip_line();
                continue;
            }
            match c {
                '{' | '[' => {
                    if !self.open(c) {
                        return None;
                    }
                    self.i += 1;
                }
                '}' | ']' => {
                    self.i += 1;
                    if self.close() {
                        return Some(std::mem::take(&mut self.out));
                    }
                }
                ',' => {
                    if self.expecting() == Expect::Comma {
                        self.out.push(',');
                        match self.stack.last() {
                            Some(Ctx::Obj(_)) => self.set_top(Ctx::Obj(ObjState::Key)),
                            _ => self.set_top(Ctx::Arr(ArrState::Value)),
                        }
                    }
                    self.i += 1;
                }
                ':' | '=' => {
                    if self.expecting() == Expect::Colon {
                        self.out.push(':');
                        self.set_top(Ctx::Obj(ObjState::Value));
                    }
                    self.i += 1;
                }
                c if is_double_quote(c) || is_single_quote(c) || c == '`' => {
                    let s = self.read_string(c);
                    if !self.emit_string(&s) {
                        return None;
                    }
                }
                c if c.is_ascii_digit() || matches!(c, '-' | '+' | '.') => {
                    if !self.read_number() {
                        return None;
                    }
                }
                c if c.is_alphabetic() || c == '_' || c == '$' => {
                    if !self.read_word() {
                        return None;
                    }
                }
                _ => self.i += 1,
            }
        }
        // Unterminated input: close whatever is still open.
        if self.stack.is_empty() {
            return None;
        }
        while !self.stack.is_empty() {
            self.close();
        }
        Some(std::mem::take(&mut self.out))
    }

    fn skip_line(&mut self) {
        while self.i < self.chars.len() && self.chars[self.i] != '\n' {
            self.i += 1;
        }
    }

    fn skip_block_comment(&mut self) {
        self.i += 2;
        while self.i < self.chars.len() {
            if self.chars[self.i] == '*' && self.peek(1) == Some('/') {
                self.i += 2;
                return;
            }
            self.i += 1;
        }
    }

    /// Whether the quote at `j` ends the string: followed by a structural
    /// character, the end of input, or a line break.
    fn is_closing(&self, j: usize) -> bool {
        let mut k = j + 1;
        let mut newline = false;
        while k < self.chars.len() && self.chars[k].is_whitespace() {
            newline |= self.chars[k] == '\n';
            k += 1;
        }
        k >= self.chars.len() || newline || matches!(self.chars[k], ',' | '}' | ']' | ':')
    }

    fn read_string(&mut self, open: char) -> String {
        let double = is_double_quote(open);
        let backtick = open == '`';
        let mut s = String::new();
        let mut j = self.i + 1;
        while j < self.chars.len() {
            let c = self.chars[j];
            if c == '\\' {
                let Some(&n) = self.chars.get(j + 1) else {
                    j += 1;
                    break;
                };
                j += 2;
                match n {
                    'n' => s.push('\n'),
                    't' => s.push('\t'),
                    'r' => s.push('\r'),
                    'b' => s.push('\u{8}'),
                    'f' => s.push('\u{c}'),
                    'u' => {
                        let hex: String = self.chars[j..(j + 4).min(self.chars.len())]
                            .iter()
                            .collect();
                        match u32::from_str_radix(&hex, 16)
                            .ok()
                            .filter(|_| hex.len() == 4)
                        {
                            Some(code) => {
                                j += 4;
                                if (0xD800..0xDC00).contains(&code)
                                    && self.chars.get(j) == Some(&'\\')
                                    && self.chars.get(j + 1) == Some(&'u')
                                {
                                    let low: String = self.chars[(j + 2).min(self.chars.len())
                                        ..(j + 6).min(self.chars.len())]
                                        .iter()
                                        .collect();
                                    if let Ok(lo) = u32::from_str_radix(&low, 16)
                                        && low.len() == 4
                                        && (0xDC00..0xE000).contains(&lo)
                                    {
                                        let full =
                                            0x10000 + ((code - 0xD800) << 10) + (lo - 0xDC00);
                                        if let Some(ch) = char::from_u32(full) {
                                            s.push(ch);
                                        }
                                        j += 6;
                                        continue;
                                    }
                                }
                                if let Some(ch) = char::from_u32(code) {
                                    s.push(ch);
                                }
                            }
                            None => s.push('u'),
                        }
                    }
                    other => s.push(other),
                }
                continue;
            }
            let closes = if backtick {
                c == '`'
            } else if double {
                is_double_quote(c) && self.is_closing(j)
            } else {
                is_single_quote(c) && self.is_closing(j)
            };
            if closes {
                j += 1;
                break;
            }
            s.push(c);
            j += 1;
        }
        self.i = j;
        s
    }

    fn read_number(&mut self) -> bool {
        let start = self.i;
        let mut j = self.i;
        while j < self.chars.len()
            && (self.chars[j].is_ascii_alphanumeric() || matches!(self.chars[j], '.' | '-' | '+'))
        {
            j += 1;
        }
        let raw: String = self.chars[start..j].iter().collect();
        if let Some(num) = normalize_number(&raw) {
            self.i = j;
            return match self.expecting() {
                Expect::Key => self.emit_string(&raw),
                _ => self.emit_raw_value(&num),
            };
        }
        // Not a number, e.g. `12:30` or `-` used as a bullet.
        if self.expecting() == Expect::ObjValue || self.expecting() == Expect::Colon {
            let text = self.read_bare_value(start);
            return self.emit_string(&text);
        }
        if self.expecting() == Expect::Key {
            let key = self.read_bare_key(start);
            return self.emit_string(&key);
        }
        self.i = j;
        self.emit_string(&raw)
    }

    fn read_word(&mut self) -> bool {
        let start = self.i;
        let mut j = self.i;
        while j < self.chars.len()
            && (self.chars[j].is_alphanumeric() || matches!(self.chars[j], '_' | '$'))
        {
            j += 1;
        }
        let word: String = self.chars[start..j].iter().collect();
        let literal = match word.to_ascii_lowercase().as_str() {
            "true" => Some("true"),
            "false" => Some("false"),
            "null" | "none" | "undefined" | "nan" | "nil" => Some("null"),
            "infinity" => Some("null"),
            _ => None,
        };
        match self.expecting() {
            Expect::Key | Expect::Comma if matches!(self.stack.last(), Some(Ctx::Obj(_))) => {
                let key = self.read_bare_key(start);
                self.emit_string(&key)
            }
            Expect::ObjValue | Expect::Colon => {
                if let Some(lit) = literal {
                    self.i = j;
                    return self.emit_raw_value(lit);
                }
                let text = self.read_bare_value(start);
                self.emit_string(&text)
            }
            _ => match literal {
                Some(lit) => {
                    self.i = j;
                    self.emit_raw_value(lit)
                }
                // Bare words inside arrays are too ambiguous to guess.
                None => false,
            },
        }
    }

    /// Unquoted key: everything up to the colon on the same line.
    fn read_bare_key(&mut self, start: usize) -> String {
        let mut j = start;
        while j < self.chars.len() && !matches!(self.chars[j], ':' | '=' | ',' | '}' | '\n' | '"') {
            j += 1;
        }
        self.i = j;
        self.chars[start..j]
            .iter()
            .collect::<String>()
            .trim()
            .to_string()
    }

    /// Unquoted value: everything up to the next delimiter on the same line.
    fn read_bare_value(&mut self, start: usize) -> String {
        let mut j = start;
        while j < self.chars.len() && !matches!(self.chars[j], ',' | '}' | ']' | '\n') {
            j += 1;
        }
        self.i = j;
        self.chars[start..j]
            .iter()
            .collect::<String>()
            .trim()
            .to_string()
    }
}

/// Turns sloppy number syntax (`+1`, `.5`, `1.`, `007`) into JSON numbers.
fn normalize_number(raw: &str) -> Option<String> {
    let mut s = raw.trim_start_matches('+').to_string();
    if s.is_empty() {
        return None;
    }
    let negative = s.starts_with('-');
    let body = s.trim_start_matches('-').to_string();
    let mut body = if body.starts_with('.') {
        format!("0{body}")
    } else {
        body
    };
    if body.ends_with('.') {
        body.pop();
    }
    // Leading zeros are invalid JSON.
    let trimmed = body.trim_start_matches('0');
    if body.len() > 1 && !trimmed.starts_with('.') && !trimmed.is_empty() && body.starts_with('0') {
        body = trimmed.to_string();
    }
    s = if negative { format!("-{body}") } else { body };
    match serde_json::from_str::<Value>(&s) {
        Ok(Value::Number(_)) => Some(s),
        _ => None,
    }
}
