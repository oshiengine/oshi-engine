//! Readable text from HTML, plain text and JSON, and the excerpt that fits
//! the model's budget.

use dom_smoothie::dom_query::Document;
use dom_smoothie::{Config, Readability, TextMode};

/// Elements that never hold the text of a page.
const JUNK: &str = "script, style, noscript, template, svg, canvas, iframe, object, embed, \
    nav, header, footer, aside, form, button, select, dialog, [hidden], [aria-hidden=true], \
    [role=navigation], [role=banner], [role=contentinfo], [role=complementary]";

/// Below this many characters the readability result is not trusted and
/// the whole body is used instead.
const MIN_ARTICLE_CHARS: usize = 250;

/// Readability gives up on documents with more elements than this.
const MAX_ELEMENTS: usize = 60_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub title: String,
    pub text: String,
    /// Publication date when the page states one.
    pub published: Option<String>,
}

/// Title and main text of an HTML document. `url` resolves nothing here;
/// it only helps readability with its heuristics.
pub fn html(html: &str, url: Option<&str>) -> Page {
    let cfg = Config {
        text_mode: TextMode::Formatted,
        strict_visibility: true,
        max_elements_to_parse: MAX_ELEMENTS,
        ..Default::default()
    };
    let article = Readability::new(html, url, Some(cfg.clone()))
        .or_else(|_| Readability::new(html, None, Some(cfg)))
        .ok()
        .and_then(|mut r| r.parse().ok());
    let fallback = || body_text(html);
    match article {
        Some(a) => {
            let text = tidy(&a.text_content);
            let title = tidy_line(&a.title);
            if text.chars().count() >= MIN_ARTICLE_CHARS {
                Page {
                    title,
                    text,
                    published: a.published_time.map(|t| tidy_line(&t)),
                }
            } else {
                let mut p = fallback();
                if p.title.is_empty() {
                    p.title = title;
                }
                if p.text.chars().count() < text.chars().count() {
                    p.text = text;
                }
                p.published = a.published_time.map(|t| tidy_line(&t));
                p
            }
        }
        None => fallback(),
    }
}

/// Every visible text block of the page, without navigation and scripts.
pub fn body_text(html: &str) -> Page {
    let doc = Document::from(html);
    let title = tidy_line(&doc.select("title").first().text());
    doc.select(JUNK).remove();
    let main = ["main", "article", "[role=main]", "body"]
        .iter()
        .map(|s| doc.select(s).first())
        .find(|s| !s.is_empty() && !s.text().trim().is_empty());
    let text = match main {
        Some(sel) => sel.formatted_text().to_string(),
        None => doc.formatted_text().to_string(),
    };
    Page {
        title,
        text: tidy(&text),
        published: None,
    }
}

/// Plain text with tidy whitespace.
pub fn plain(text: &str) -> String {
    tidy(text)
}

/// Pretty JSON, or the raw text when it does not parse.
pub fn json(raw: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(v) => serde_json::to_string_pretty(&v).unwrap_or_else(|_| raw.to_string()),
        Err(_) => tidy(raw),
    }
}

/// One line, single spaces.
pub fn tidy_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Single spaces inside lines, no blank runs longer than one line, no
/// control characters.
pub fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.lines() {
        let line: String = line
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .collect();
        let line = tidy_line(&line);
        if line.is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        out.push_str(&line);
        blank = 0;
    }
    out
}

/// What fits into the budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excerpt {
    pub text: String,
    /// Characters of the whole text.
    pub total: usize,
    /// Something was left out.
    pub cut: bool,
    /// The excerpt was picked around the focus words.
    pub focused: bool,
}

/// Words that say nothing about what part of a page is wanted.
const STOP: [&str; 24] = [
    "the", "and", "for", "with", "about", "what", "how", "who", "when", "where", "which", "from",
    "that", "this", "are", "was", "were", "is", "of", "in", "on", "to", "a", "an",
];

/// Lowercase focus words of 3 characters or more.
pub fn focus_words(focus: &str) -> Vec<String> {
    let mut out: Vec<String> = focus
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 3 && !STOP.contains(&w.as_str()))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// At most `max` characters of `text`. Without focus words it is the
/// start of the text. With them, the paragraphs that mention them most,
/// plus a short lead, in their original order with "…" where text was
/// skipped. Falls back to the start when no paragraph matches.
pub fn excerpt(text: &str, focus: Option<&str>, max: usize) -> Excerpt {
    let total = text.chars().count();
    if total <= max {
        return Excerpt {
            text: text.to_string(),
            total,
            cut: false,
            focused: false,
        };
    }
    let words = focus.map(focus_words).unwrap_or_default();
    if !words.is_empty()
        && let Some(t) = focused(text, &words, max)
    {
        return Excerpt {
            text: t,
            total,
            cut: true,
            focused: true,
        };
    }
    Excerpt {
        text: head(text, max),
        total,
        cut: true,
        focused: false,
    }
}

/// The first `max` characters, cut at a paragraph, line or sentence end
/// when one is near.
pub fn head(text: &str, max: usize) -> String {
    let cut: String = text.chars().take(max).collect();
    let min = cut.len() * 3 / 4;
    for sep in ["\n\n", "\n", ". "] {
        if let Some(i) = cut.rfind(sep)
            && i >= min
        {
            return cut[..i + sep.trim_end().len()].trim_end().to_string();
        }
    }
    cut.trim_end().to_string()
}

/// Distinct focus words in a line count most; repeats break ties.
fn score(line: &str, words: &[String]) -> usize {
    let lower = line.to_lowercase();
    let (mut distinct, mut total) = (0, 0);
    for w in words {
        let n = lower.matches(w.as_str()).count();
        if n > 0 {
            distinct += 1;
            total += n.min(5);
        }
    }
    distinct * 10 + total
}

/// One line of the text and whether a blank line came before it.
struct Line<'a> {
    text: &'a str,
    blank_before: bool,
}

fn lines(text: &str) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    let mut blank = false;
    for l in text.lines() {
        if l.trim().is_empty() {
            blank = true;
            continue;
        }
        out.push(Line {
            text: l,
            blank_before: blank,
        });
        blank = false;
    }
    out
}

fn focused(text: &str, words: &[String], max: usize) -> Option<String> {
    let lines = lines(text);
    let scores: Vec<usize> = lines.iter().map(|l| score(l.text, words)).collect();
    if scores.iter().all(|&s| s == 0) {
        return None;
    }
    let len = |i: usize| lines[i].text.chars().count();
    // Room for the separator before each part.
    const SEP: usize = 3;
    let mut chosen: Vec<(usize, String)> = Vec::new();
    let mut used = 0;
    let has = |chosen: &[(usize, String)], i: usize| chosen.iter().any(|(j, _)| *j == i);
    // A short lead tells what the page is.
    let lead_budget = (max / 6).min(400);
    for (i, line) in lines.iter().enumerate() {
        if used + len(i) + SEP > lead_budget {
            break;
        }
        used += len(i) + SEP;
        chosen.push((i, line.text.to_string()));
    }
    let mut order: Vec<usize> = (0..lines.len()).filter(|&i| scores[i] > 0).collect();
    order.sort_by(|&a, &b| scores[b].cmp(&scores[a]).then(a.cmp(&b)));
    for i in order {
        if has(&chosen, i) {
            continue;
        }
        let left = max.saturating_sub(used + SEP);
        if left < 80 {
            break;
        }
        if len(i) <= left {
            used += len(i) + SEP;
            chosen.push((i, lines[i].text.to_string()));
            // The line after a match often finishes the thought.
            let next = i + 1;
            if next < lines.len()
                && !has(&chosen, next)
                && len(next) <= max / 4
                && used + len(next) + SEP <= max
            {
                used += len(next) + SEP;
                chosen.push((next, lines[next].text.to_string()));
            }
        } else {
            let w = window(lines[i].text, words, left);
            used += w.chars().count() + SEP;
            chosen.push((i, w));
        }
    }
    chosen.sort_by_key(|(i, _)| *i);
    let mut out = String::new();
    let mut prev: Option<usize> = None;
    for (i, part) in chosen {
        match prev {
            None if i > 0 => out.push_str("…\n"),
            None => {}
            Some(p) if i == p + 1 => {
                out.push_str(if lines[i].blank_before { "\n\n" } else { "\n" })
            }
            Some(_) if out.ends_with('…') || part.starts_with('…') => out.push('\n'),
            Some(_) => out.push_str("\n…\n"),
        }
        out.push_str(&part);
        prev = Some(i);
    }
    if prev.is_some_and(|p| p + 1 < lines.len()) && !out.ends_with('…') {
        out.push_str("\n…");
    }
    Some(out)
}

/// `max` characters of a long paragraph around its first match.
fn window(para: &str, words: &[String], max: usize) -> String {
    let lower = para.to_lowercase();
    let first = words
        .iter()
        .filter_map(|w| lower.find(w.as_str()))
        .min()
        .unwrap_or(0);
    // Byte offset in the lowercase text; count characters up to it.
    let at = lower[..first].chars().count();
    let chars: Vec<char> = para.chars().collect();
    let start = at.saturating_sub(max / 3);
    let end = (start + max).min(chars.len());
    let start = end.saturating_sub(max);
    let mut s: String = chars[start..end].iter().collect();
    if start > 0 {
        s = format!("…{}", s.trim_start());
    }
    if end < chars.len() {
        s = format!("{}…", s.trim_end());
    }
    s
}
