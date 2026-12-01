//! Live2D Cubism 2: the `.model.json` and the files it names (`.moc`,
//! textures, `.mtn` motions, `.exp.json` expressions, physics, pose).

use std::collections::BTreeSet;
use std::path::Path;

use oshi_core::{Error, Result};
use serde_json::Value;

use super::MotionGroup;
use super::archive::{Sniffed, Staged};
use super::live2d::Parsed;

fn depth(p: &str) -> usize {
    p.matches('/').count()
}

fn dir_of(p: &str) -> String {
    match p.rfind('/') {
        Some(i) => p[..=i].to_string(),
        None => String::new(),
    }
}

/// A path from the model file, relative to it.
fn reference(r: &str) -> String {
    r.replace('\\', "/").trim_start_matches("./").to_string()
}

/// Length of a `.mtn` motion: values per line over `$fps` (30 when unset).
fn mtn_ms(text: &str) -> Option<u64> {
    let mut fps = 30.0;
    let mut frames = 0usize;
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("$fps=") {
            fps = v.trim().parse().unwrap_or(30.0);
        } else if !line.starts_with('#') && !line.starts_with('$') && line.contains('=') {
            let n = line
                .split('=')
                .nth(1)
                .map(|v| v.split(',').count())
                .unwrap_or(0);
            frames = frames.max(n);
        }
    }
    (frames > 0 && fps > 0.0).then(|| (frames as f64 / fps * 1000.0).round() as u64)
}

/// Finds a Cubism 2 model among the staged files. `None` when there is none.
pub(super) fn find(staged: &Staged, dir: &Path) -> Result<Option<Parsed>> {
    let models: Vec<&String> = staged
        .files
        .iter()
        .filter(|(_, k)| **k == Sniffed::Model2)
        .map(|(p, _)| p)
        .collect();
    let Some(min) = models.iter().map(|p| depth(p)).min() else {
        return Ok(None);
    };
    let top: Vec<&&String> = models.iter().filter(|p| depth(p) == min).collect();
    if top.len() > 1 {
        return Err(Error::invalid(
            "the archive holds more than one .model.json at the same level; upload one model per zip",
        ));
    }
    let model_path = (*top[0]).clone();
    let root = dir_of(&model_path);
    let model_file = model_path[root.len()..].to_string();
    let kept: BTreeSet<String> = staged
        .files
        .keys()
        .filter_map(|p| p.strip_prefix(&root).map(str::to_string))
        .collect();
    let raw = std::fs::read_to_string(dir.join(&model_path))
        .map_err(|e| Error::invalid(format!("{model_file}: {e}")))?;
    let v: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| Error::invalid(format!("{model_file}: {e}")))?;
    let mut missing = Vec::new();
    let mut need = |r: &str| {
        let r = reference(r);
        if !kept.contains(&r) {
            missing.push(r);
        }
    };
    match v["model"].as_str() {
        Some(m) => need(m),
        None => {
            return Err(Error::invalid(format!(
                "{model_file} names no .moc (model)"
            )));
        }
    }
    let textures: Vec<&str> = v["textures"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if textures.is_empty() {
        return Err(Error::invalid(format!("{model_file} names no textures")));
    }
    textures.iter().for_each(|t| need(t));
    for key in ["physics", "pose"] {
        if let Some(p) = v[key].as_str() {
            need(p);
        }
    }
    let mut expressions = Vec::new();
    for e in v["expressions"].as_array().into_iter().flatten() {
        if let Some(f) = e["file"].as_str() {
            need(f);
        }
        if let Some(n) = e["name"].as_str().filter(|n| !n.trim().is_empty())
            && !expressions.iter().any(|x| x == n)
        {
            expressions.push(n.to_string());
        }
    }
    let mut motions = Vec::new();
    for (group, list) in v["motions"].as_object().into_iter().flatten() {
        let list: Vec<&Value> = list.as_array().into_iter().flatten().collect();
        let mut durations_ms = Vec::new();
        for m in &list {
            let file = m["file"].as_str().map(reference);
            if let Some(f) = &file {
                need(f);
            }
            durations_ms.push(
                file.and_then(|f| std::fs::read_to_string(dir.join(&root).join(f)).ok())
                    .and_then(|t| mtn_ms(&t)),
            );
        }
        if !list.is_empty() && !group.trim().is_empty() {
            motions.push(MotionGroup {
                group: group.clone(),
                count: list.len(),
                durations_ms,
            });
        }
    }
    if !missing.is_empty() {
        missing.truncate(5);
        return Err(Error::invalid(format!(
            "{model_file} refers to files that are not in the archive: {}",
            missing.join(", ")
        )));
    }
    let hit_areas = v["hit_areas"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| h["name"].as_str().or(h["id"].as_str()))
        .filter(|n| !n.trim().is_empty())
        .map(str::to_string)
        .collect();
    // Cubism 2 models name their idle group `idle`.
    let idle = motions
        .iter()
        .find(|g| g.group.eq_ignore_ascii_case("idle"))
        .map(|g| g.group.clone());
    Ok(Some(Parsed {
        root,
        model_file,
        motions,
        expressions,
        hit_areas,
        idle,
    }))
}
