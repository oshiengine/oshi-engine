//! Engine prompt templates. Defaults are embedded from
//! `assets/prompts/engine/*.md`; a file with the same name in
//! `<data>/prompts/engine/` replaces the default, so prompts can be tuned
//! without rebuilding.
//!
//! Templates use `{{name}}` placeholders. Unknown placeholders are left as
//! they are so a typo is visible in the output.

use std::collections::BTreeMap;
use std::path::Path;

const EMBEDDED: &[(&str, &str)] = &[
    (
        "core",
        include_str!("../../../assets/prompts/engine/core.md"),
    ),
    (
        "activation",
        include_str!("../../../assets/prompts/engine/activation.md"),
    ),
    (
        "compaction",
        include_str!("../../../assets/prompts/engine/compaction.md"),
    ),
    (
        "memory_extract",
        include_str!("../../../assets/prompts/engine/memory_extract.md"),
    ),
    (
        "short_memory",
        include_str!("../../../assets/prompts/engine/short_memory.md"),
    ),
    (
        "user_profile",
        include_str!("../../../assets/prompts/engine/user_profile.md"),
    ),
    (
        "people_extract",
        include_str!("../../../assets/prompts/engine/people_extract.md"),
    ),
    (
        "goodbye",
        include_str!("../../../assets/prompts/engine/goodbye.md"),
    ),
    (
        "initiative",
        include_str!("../../../assets/prompts/engine/initiative.md"),
    ),
    (
        "returning",
        include_str!("../../../assets/prompts/engine/returning.md"),
    ),
    (
        "flush",
        include_str!("../../../assets/prompts/engine/flush.md"),
    ),
    (
        "busy",
        include_str!("../../../assets/prompts/engine/busy.md"),
    ),
    (
        "busy_later",
        include_str!("../../../assets/prompts/engine/busy_later.md"),
    ),
    (
        "check_back",
        include_str!("../../../assets/prompts/engine/check_back.md"),
    ),
    (
        "reply",
        include_str!("../../../assets/prompts/engine/reply.md"),
    ),
    (
        "language",
        include_str!("../../../assets/prompts/engine/language.md"),
    ),
    (
        "describe_image",
        include_str!("../../../assets/prompts/engine/describe_image.md"),
    ),
    (
        "novel",
        include_str!("../../../assets/prompts/engine/novel.md"),
    ),
    (
        "novel_trip",
        include_str!("../../../assets/prompts/engine/novel_trip.md"),
    ),
    (
        "novel_meet",
        include_str!("../../../assets/prompts/engine/novel_meet.md"),
    ),
    (
        "calendar_follow_up",
        include_str!("../../../assets/prompts/engine/calendar_follow_up.md"),
    ),
    (
        "novel_close",
        include_str!("../../../assets/prompts/engine/novel_close.md"),
    ),
    (
        "novel_greet",
        include_str!("../../../assets/prompts/engine/novel_greet.md"),
    ),
    (
        "texting_in_person",
        include_str!("../../../assets/prompts/engine/texting_in_person.md"),
    ),
    (
        "avatar_touch",
        include_str!("../../../assets/prompts/engine/avatar_touch.md"),
    ),
    (
        "event_plan",
        include_str!("../../../assets/prompts/engine/event_plan.md"),
    ),
    (
        "event_invite",
        include_str!("../../../assets/prompts/engine/event_invite.md"),
    ),
    (
        "event_before",
        include_str!("../../../assets/prompts/engine/event_before.md"),
    ),
    (
        "event_after",
        include_str!("../../../assets/prompts/engine/event_after.md"),
    ),
    (
        "event_outcome",
        include_str!("../../../assets/prompts/engine/event_outcome.md"),
    ),
];

#[derive(Debug, Clone)]
pub struct PromptLibrary {
    templates: BTreeMap<String, String>,
}

impl Default for PromptLibrary {
    fn default() -> Self {
        Self::builtin()
    }
}

impl PromptLibrary {
    pub fn builtin() -> Self {
        Self {
            templates: EMBEDDED
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    /// Built-in templates overlaid with `*.md` files from `dir`.
    pub fn load(dir: Option<&Path>) -> Self {
        let mut lib = Self::builtin();
        if let Some(dir) = dir
            && let Ok(rd) = std::fs::read_dir(dir)
        {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) != Some("md") {
                    continue;
                }
                let (Some(stem), Ok(text)) = (
                    p.file_stem().and_then(|s| s.to_str()).map(str::to_string),
                    std::fs::read_to_string(&p),
                ) else {
                    continue;
                };
                lib.templates.insert(stem, text);
            }
        }
        lib
    }

    pub fn names(&self) -> Vec<&str> {
        self.templates.keys().map(String::as_str).collect()
    }

    pub fn raw(&self, name: &str) -> Option<&str> {
        self.templates.get(name).map(String::as_str)
    }

    /// Renders a template. Missing templates render as an empty string.
    pub fn render(&self, name: &str, vars: &[(&str, &str)]) -> String {
        let Some(t) = self.templates.get(name) else {
            return String::new();
        };
        render_str(t, vars)
    }
}

/// Replaces `{{key}}` occurrences in `template`.
pub fn render_str(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{{{k}}}}}"), v);
    }
    out.trim().to_string()
}
