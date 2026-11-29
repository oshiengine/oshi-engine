//! Counts of repeated tool call mistakes, turned into standing reminders
//! for the system prompt.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::fixer::{Correction, with_article};

/// Mistake counts per tool. Keys inside a tool are `name`, `json`,
/// `unwrap`, `field:<to>`, `type:<field>:<to>`, `array:<field>`,
/// `enum:<field>` and `drop:<field>`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CorrectionStats {
    #[serde(default)]
    tools: BTreeMap<String, BTreeMap<String, u32>>,
}

impl CorrectionStats {
    pub fn record(&mut self, tool: &str, corrections: &[Correction]) {
        let keys: Vec<String> = corrections
            .iter()
            .filter_map(|c| match c {
                Correction::NameCorrected { .. } => Some("name".to_string()),
                Correction::ArgumentsRepaired => Some("json".into()),
                Correction::ArgumentsUnwrapped => Some("unwrap".into()),
                Correction::FieldRenamed { to, .. } => Some(format!("field:{to}")),
                Correction::TypeCoerced { field, to } => Some(format!("type:{field}:{to}")),
                Correction::WrappedInArray { field } => Some(format!("array:{field}")),
                Correction::EnumMatched { field, .. } => Some(format!("enum:{field}")),
                Correction::FieldDropped { field } => Some(format!("drop:{field}")),
                Correction::DefaultFilled { .. } => None,
            })
            .collect();
        if keys.is_empty() {
            return;
        }
        let entry = self.tools.entry(tool.to_string()).or_default();
        for k in keys {
            *entry.entry(k).or_insert(0) += 1;
        }
    }

    /// One reminder per tool for mistakes seen at least `min_count` times,
    /// e.g. "Call `recall_memory` exactly by that name, with the argument `query`."
    pub fn reminders(&self, min_count: u32) -> Vec<String> {
        let min = min_count.max(1);
        let mut out = Vec::new();
        for (tool, counts) in &self.tools {
            let hits: Vec<&str> = counts
                .iter()
                .filter(|(_, n)| **n >= min)
                .map(|(k, _)| k.as_str())
                .collect();
            if hits.is_empty() {
                continue;
            }
            let wrong_name = hits.contains(&"name");
            let fields: Vec<&str> = hits
                .iter()
                .filter_map(|k| k.strip_prefix("field:"))
                .collect();
            let mut clauses: Vec<String> = Vec::new();
            for k in &hits {
                if let Some(rest) = k.strip_prefix("type:") {
                    if let Some((field, to)) = rest.rsplit_once(':') {
                        clauses.push(format!("pass `{field}` as {}", with_article(to)));
                    }
                } else if let Some(field) = k.strip_prefix("array:") {
                    clauses.push(format!("pass `{field}` as a list"));
                } else if let Some(field) = k.strip_prefix("enum:") {
                    clauses.push(format!("use one of the allowed values for `{field}`"));
                } else if let Some(field) = k.strip_prefix("drop:") {
                    clauses.push(format!("don't pass `{field}`"));
                }
            }
            if hits.contains(&"json") || hits.contains(&"unwrap") {
                clauses.push("send the arguments as one plain JSON object".into());
            }
            let field_list = match fields.as_slice() {
                [] => String::new(),
                [one] => format!("the argument `{one}`"),
                many => format!(
                    "the arguments {}",
                    many.iter()
                        .map(|f| format!("`{f}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            };
            let sentence = if wrong_name {
                let mut s = format!("Call `{tool}` exactly by that name");
                if !field_list.is_empty() {
                    s.push_str(&format!(", with {field_list}"));
                }
                if !clauses.is_empty() {
                    s.push_str(&format!(", and {}", clauses.join(", ")));
                }
                s
            } else {
                let mut all = Vec::new();
                if !field_list.is_empty() {
                    all.push(format!("use {field_list}"));
                }
                all.extend(clauses);
                format!("When calling `{tool}`, {}", all.join(", "))
            };
            out.push(format!("{sentence}."));
        }
        out
    }

    /// Forgets a tool's mistakes, e.g. after its schema changed.
    pub fn clear_tool(&mut self, tool: &str) {
        self.tools.remove(tool);
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// How often `tool` needed fixing, summed over all mistake kinds.
    pub fn total(&self, tool: &str) -> u32 {
        self.tools.get(tool).map(|m| m.values().sum()).unwrap_or(0)
    }
}
