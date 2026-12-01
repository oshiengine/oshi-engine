//! The `act` tool: motions and expressions of the active avatar.

use oshi_core::feature;
use oshi_core::rng::stable_hash;
use oshi_core::tool::{ToolOwner, ToolSpec};
use serde_json::{Value, json};

use super::Avatar;
use crate::Engine;

/// Motions and expressions listed in the `act` tool at most.
const MAX_IN_TOOL: usize = 40;

/// A checked `act` call.
#[derive(Debug, Clone, Default)]
pub(crate) struct Act {
    /// `<group>:<index>`.
    pub motion: Option<String>,
    pub expression: Option<String>,
    pub duration_ms: Option<u64>,
}

/// A Spine animation `act` can play: one animation, or a Blue Archive
/// pair (`Talk_01_A` with `Talk_01_M`) under the name they share.
#[derive(Debug, Clone, PartialEq)]
pub struct SpineAct {
    pub name: String,
    /// Animations and the track each plays on.
    pub parts: Vec<(u32, String)>,
    pub duration_ms: Option<u64>,
}

/// Track of an animation `act` plays; the idle stays on track 0. A pair
/// plays its action on 1 and its mouth on 2.
pub const ACT_TRACK: u32 = 1;
pub const MOUTH_TRACK: u32 = 2;

impl Avatar {
    /// Spine animations as `act` offers them, pairs joined.
    pub fn spine_acts(&self) -> Vec<SpineAct> {
        let anims = self.spine_animations();
        let has = |n: &str| anims.iter().find(|a| a.name == n);
        let mut out = Vec::new();
        let mut used = std::collections::BTreeSet::new();
        for a in &anims {
            let base = a
                .name
                .strip_suffix("_A")
                .or_else(|| a.name.strip_suffix("_a"));
            if let Some(base) = base {
                let mouth = has(&format!("{base}_M")).or_else(|| has(&format!("{base}_m")));
                if let Some(m) = mouth {
                    used.insert(a.name.clone());
                    used.insert(m.name.clone());
                    out.push(SpineAct {
                        name: base.to_string(),
                        parts: vec![(ACT_TRACK, a.name.clone()), (MOUTH_TRACK, m.name.clone())],
                        duration_ms: a.duration_ms.max(m.duration_ms),
                    });
                }
            }
        }
        for a in &anims {
            if !used.contains(&a.name) && !out.iter().any(|x| x.name == a.name) {
                out.push(SpineAct {
                    name: a.name.clone(),
                    parts: vec![(ACT_TRACK, a.name.clone())],
                    duration_ms: a.duration_ms,
                });
            }
        }
        out
    }

    /// Whether `k` names a motion, animation, expression or skin.
    pub fn knows(&self, k: &str) -> bool {
        match self.kind {
            super::AvatarKind::Spine => {
                self.spine_acts().iter().any(|a| a.name == k)
                    || self.spine_skins().iter().any(|s| s == k)
            }
            _ => self.expressions.iter().any(|e| e == k) || self.resolve_motion(k, 0).is_some(),
        }
    }

    /// What `act` offers as motions, with the idle left out.
    fn act_motions(&self, idle: &str) -> Vec<String> {
        let mut motions: Vec<String> = Vec::new();
        for g in self.motions.iter().filter(|g| g.group != idle) {
            motions.push(g.group.clone());
            for i in 0..g.count {
                let k = format!("{}:{i}", g.group);
                if self.notes.contains_key(&k) {
                    motions.push(k);
                }
            }
        }
        motions.truncate(MAX_IN_TOOL);
        motions
    }
}

impl Engine {
    /// `act` with the motions and expressions of the active avatar.
    pub(crate) fn act_tool(&self) -> Option<ToolSpec> {
        let model = self.avatar_active()?;
        let idle = self.avatar_idle(&model);
        let note = |k: &str| {
            model
                .notes
                .get(k)
                .map(|n| format!("{k} ({n})"))
                .unwrap_or_else(|| k.to_string())
        };
        let motions = model.act_motions(&idle);
        let mut expressions = model.expressions.clone();
        expressions.truncate(MAX_IN_TOOL);
        if motions.is_empty() && expressions.is_empty() {
            return None;
        }
        let mut props = serde_json::Map::new();
        let mut desc = String::from(
            "Show what you do with your body or face while you speak, now and then when it fits. One motion, one expression, or both.",
        );
        if !motions.is_empty() {
            let list: Vec<String> = motions.iter().map(|m| note(m)).collect();
            desc.push_str(&format!(" Motions: {}.", list.join(", ")));
            props.insert(
                "motion".into(),
                json!({"type": "string", "enum": motions, "description": "A motion group, or group:number for one motion"}),
            );
        }
        if !expressions.is_empty() {
            let list: Vec<String> = expressions.iter().map(|e| note(e)).collect();
            desc.push_str(&format!(" Expressions: {}.", list.join(", ")));
            props.insert(
                "expression".into(),
                json!({"type": "string", "enum": expressions, "description": "Facial expression"}),
            );
        }
        Some(ToolSpec {
            name: crate::tools::ACT.into(),
            description: desc,
            parameters: json!({"type": "object", "properties": props}),
            owner: ToolOwner::Engine,
            feature: Some(feature::AVATAR.into()),
        })
    }

    /// Actions she typed with motion or expression names, like
    /// `*exp_01, TapBody*`, become an `act` and leave the text. Other
    /// actions (`*laughs*`) stay as they are.
    pub(crate) fn act_from_text(&self, text: &str, seed: &str) -> (String, Option<Act>) {
        let Some(model) = self.avatar_active() else {
            return (text.to_string(), None);
        };
        let names = |part: &str| -> Option<(Option<String>, Option<String>)> {
            let (mut motion, mut expression) = (None, None);
            let mut any = false;
            for w in part
                .split(|c: char| c == ',' || c == '+' || c == '/' || c.is_whitespace())
                .map(|w| w.trim_matches(|c: char| c == '`' || c == '"' || c == '.'))
                .filter(|w| !w.is_empty())
            {
                if model.expressions.iter().any(|e| e == w) {
                    expression = Some(w.to_string());
                } else if model.resolve_motion(w, 0).is_some() {
                    motion = Some(w.to_string());
                } else {
                    return None;
                }
                any = true;
            }
            any.then_some((motion, expression))
        };
        let mut out = String::with_capacity(text.len());
        let mut found: Option<(Option<String>, Option<String>)> = None;
        let mut rest = text;
        while let Some(start) = rest.find('*') {
            let Some(len) = rest[start + 1..].find('*') else {
                break;
            };
            let inner = &rest[start + 1..start + 1 + len];
            out.push_str(&rest[..start]);
            match names(inner) {
                Some(n) => {
                    let f = found.get_or_insert((None, None));
                    f.0 = n.0.or(f.0.take());
                    f.1 = n.1.or(f.1.take());
                }
                None => out.push_str(&rest[start..start + len + 2]),
            }
            rest = &rest[start + len + 2..];
        }
        out.push_str(rest);
        let Some((motion, expression)) = found else {
            return (text.to_string(), None);
        };
        let text = out.split_whitespace().collect::<Vec<_>>().join(" ");
        let args = json!({ "motion": motion, "expression": expression });
        (text, self.act_args(&args, seed).ok())
    }

    /// Checks an `act` call. The error is the text she gets back.
    pub(crate) fn act_args(&self, args: &Value, seed: &str) -> std::result::Result<Act, String> {
        let Some(model) = self.avatar_active() else {
            return Err("You cannot do that here.".into());
        };
        let s = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        let (mut motion, mut duration) = (None, None);
        if let Some(m) = s("motion") {
            match model.resolve_motion(&m, stable_hash(&[seed.as_bytes()])) {
                Some((m, d)) => {
                    motion = Some(m);
                    duration = d;
                }
                None => return Err(format!("There is no motion called `{m}`.")),
            }
        }
        let expression = match s("expression") {
            Some(e) if model.expressions.contains(&e) => Some(e),
            Some(e) => return Err(format!("There is no expression called `{e}`.")),
            None => None,
        };
        if motion.is_none() && expression.is_none() {
            return Err("Pick a motion or an expression.".into());
        }
        Ok(Act {
            motion,
            expression,
            duration_ms: duration,
        })
    }
}
