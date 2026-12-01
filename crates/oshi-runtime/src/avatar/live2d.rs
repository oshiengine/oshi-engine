//! Live2D Cubism 3 and later: the `model3.json` and the files it names.
//!
//! Exports from AssetStudioMod import as they are. Their motions may sit
//! in a group with no name, or only exist as `motion3.json` files the
//! `model3.json` does not list; each such motion becomes a group named
//! after its file, and the stored `model3.json` lists it, so the renderer
//! and `act` see the same names. With no `model3.json` at all, one is
//! written from the single `.moc3` and the files next to it.

use std::collections::BTreeSet;
use std::path::Path;

use oshi_core::{Error, Result};
use serde_json::{Map, Value, json};

use super::MotionGroup;
use super::archive::{Sniffed, Staged};

pub(super) struct Parsed {
    /// Folder of the model file inside the upload, with a trailing `/`.
    pub root: String,
    /// The model file, relative to `root`.
    pub model_file: String,
    pub motions: Vec<MotionGroup>,
    pub expressions: Vec<String>,
    pub hit_areas: Vec<String>,
    /// Idle group when the model has none called like the setting.
    pub idle: Option<String>,
}

/// A path from `model3.json`, relative to it.
fn reference(r: &str) -> String {
    r.replace('\\', "/").trim_start_matches("./").to_string()
}

fn depth(p: &str) -> usize {
    p.matches('/').count()
}

fn dir_of(p: &str) -> String {
    match p.rfind('/') {
        Some(i) => p[..=i].to_string(),
        None => String::new(),
    }
}

/// `motions/home.motion3.json` -> `home`.
fn stem(path: &str, suffix: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    let lower = file.to_ascii_lowercase();
    if lower.ends_with(suffix) {
        file[..file.len() - suffix.len()].to_string()
    } else {
        file.split('.').next().unwrap_or(file).to_string()
    }
}

/// Writes a `model3.json` for a lone `.moc3` and the files around it.
fn synthesize(staged: &Staged, dir: &Path, moc: &str) -> Result<String> {
    let root = dir_of(moc);
    let under = |p: &&String| p.starts_with(&root);
    let rel = |p: &String| p[root.len()..].to_string();
    let mut textures: Vec<String> = staged
        .files
        .iter()
        .filter(|(p, k)| **k == Sniffed::Image && under(p))
        .map(|(p, _)| rel(p))
        .collect();
    textures.sort_by_key(|t| (!t.to_ascii_lowercase().contains("texture"), t.clone()));
    let mut refs = Map::new();
    refs.insert("Moc".into(), json!(rel(&moc.to_string())));
    refs.insert("Textures".into(), json!(textures));
    let named = |suffix: &str| {
        staged
            .files
            .keys()
            .filter(|p| under(p) && p.to_ascii_lowercase().ends_with(suffix))
            .map(&rel)
            .next()
    };
    if let Some(p) = named(".physics3.json") {
        refs.insert("Physics".into(), json!(p));
    }
    if let Some(p) = named(".pose3.json") {
        refs.insert("Pose".into(), json!(p));
    }
    let name = format!("{root}{}.model3.json", stem(moc, ".moc3"));
    let v = json!({ "Version": 3, "FileReferences": refs });
    std::fs::write(dir.join(&name), serde_json::to_vec_pretty(&v)?)?;
    Ok(name)
}

/// Finds a Cubism 3 model among the staged files. `None` when there is none.
pub(super) fn find(staged: &mut Staged, dir: &Path) -> Result<Option<Parsed>> {
    let mut models: Vec<String> = staged
        .files
        .iter()
        .filter(|(_, k)| **k == Sniffed::Model3)
        .map(|(p, _)| p.clone())
        .collect();
    if models.is_empty() {
        let mocs: Vec<&String> = staged
            .files
            .iter()
            .filter(|(_, k)| **k == Sniffed::Moc3)
            .map(|(p, _)| p)
            .collect();
        match mocs.as_slice() {
            [] => return Ok(None),
            [one] => {
                let one = (*one).clone();
                let name = synthesize(staged, dir, &one)?;
                staged.files.insert(name.clone(), Sniffed::Model3);
                models.push(name);
            }
            _ => {
                return Err(Error::invalid(
                    "the archive holds several .moc3 files and no .model3.json; upload one model per zip",
                ));
            }
        }
    }
    let min = models.iter().map(|p| depth(p)).min().unwrap_or(0);
    let top: Vec<&String> = models.iter().filter(|p| depth(p) == min).collect();
    if top.len() > 1 {
        return Err(Error::invalid(
            "the archive holds more than one .model3.json at the same level; upload one model per zip",
        ));
    }
    let model_path = top[0].clone();
    let root = dir_of(&model_path);
    let model_file = model_path[root.len()..].to_string();
    let kept: BTreeSet<String> = staged
        .files
        .keys()
        .filter_map(|p| p.strip_prefix(&root).map(str::to_string))
        .collect();
    let base = dir.join(&root);

    let raw = std::fs::read_to_string(dir.join(&model_path))
        .map_err(|e| Error::invalid(format!("{model_file}: {e}")))?;
    let mut v: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| Error::invalid(format!("{model_file}: {e}")))?;
    let mut missing: Vec<String> = Vec::new();
    let need = |r: &str, missing: &mut Vec<String>| {
        let r = reference(r);
        if !kept.contains(&r) {
            missing.push(r);
        }
    };
    let refs = v["FileReferences"].clone();
    match refs["Moc"].as_str() {
        Some(m) => need(m, &mut missing),
        None => {
            return Err(Error::invalid(format!(
                "{model_file} names no .moc3 (FileReferences.Moc)"
            )));
        }
    }
    let textures: Vec<&str> = refs["Textures"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if textures.is_empty() {
        return Err(Error::invalid(format!("{model_file} names no textures")));
    }
    for t in &textures {
        need(t, &mut missing);
    }
    for key in ["Physics", "Pose", "UserData", "DisplayInfo"] {
        if let Some(p) = refs[key].as_str() {
            need(p, &mut missing);
        }
    }

    let mut changed = false;
    // Expressions: listed ones, then .exp3.json files nobody listed.
    let mut expr_list: Vec<Value> = refs["Expressions"].as_array().cloned().unwrap_or_default();
    let mut listed: BTreeSet<String> = BTreeSet::new();
    for e in &expr_list {
        if let Some(file) = e["File"].as_str() {
            need(file, &mut missing);
            listed.insert(reference(file));
        }
    }
    for (p, k) in &staged.files {
        let Some(rel) = p.strip_prefix(&root) else {
            continue;
        };
        if *k == Sniffed::Expression3 && !listed.contains(rel) {
            expr_list.push(json!({ "Name": stem(rel, ".exp3.json"), "File": rel }));
            changed = true;
        }
    }
    let mut expressions = Vec::new();
    for e in &expr_list {
        if let Some(name) = e["Name"].as_str()
            && !name.trim().is_empty()
            && !expressions.iter().any(|x| x == name)
        {
            expressions.push(name.to_string());
        }
    }

    // Motions: a group with no name gives each motion a group named after
    // its file; files nobody listed become groups the same way.
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    let add = |groups: &mut Vec<(String, Vec<Value>)>, name: String, m: Value| match groups
        .iter_mut()
        .find(|(g, _)| *g == name)
    {
        Some((_, list)) => list.push(m),
        None => groups.push((name, vec![m])),
    };
    let mut listed: BTreeSet<String> = BTreeSet::new();
    if let Some(obj) = refs["Motions"].as_object() {
        for (group, list) in obj {
            for m in list.as_array().into_iter().flatten() {
                let Some(file) = m["File"].as_str() else {
                    continue;
                };
                need(file, &mut missing);
                listed.insert(reference(file));
                if group.trim().is_empty() {
                    add(&mut groups, stem(file, ".motion3.json"), m.clone());
                    changed = true;
                } else {
                    add(&mut groups, group.clone(), m.clone());
                }
            }
        }
    }
    for (p, k) in &staged.files {
        let Some(rel) = p.strip_prefix(&root) else {
            continue;
        };
        if *k == Sniffed::Motion3 && !listed.contains(rel) {
            add(
                &mut groups,
                stem(rel, ".motion3.json"),
                json!({ "File": rel }),
            );
            changed = true;
        }
    }
    if !missing.is_empty() {
        missing.truncate(5);
        return Err(Error::invalid(format!(
            "{model_file} refers to files that are not in the archive: {}",
            missing.join(", ")
        )));
    }
    let mut motions = Vec::new();
    for (group, list) in &groups {
        let durations_ms = list
            .iter()
            .map(|m| {
                let file = reference(m["File"].as_str()?);
                std::fs::read_to_string(base.join(file))
                    .ok()
                    .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                    .and_then(|j| j["Meta"]["Duration"].as_f64())
                    .filter(|d| d.is_finite() && *d >= 0.0)
                    .map(|d| (d * 1000.0).round() as u64)
            })
            .collect();
        motions.push(MotionGroup {
            group: group.clone(),
            count: list.len(),
            durations_ms,
        });
    }
    if changed {
        let refs = v["FileReferences"]
            .as_object_mut()
            .ok_or_else(|| Error::invalid(format!("{model_file}: FileReferences")))?;
        let mut out = Map::new();
        for (g, list) in &groups {
            out.insert(g.clone(), Value::Array(list.clone()));
        }
        refs.insert("Motions".into(), Value::Object(out));
        refs.insert("Expressions".into(), Value::Array(expr_list));
        std::fs::write(dir.join(&model_path), serde_json::to_vec_pretty(&v)?)?;
    }
    let hit_areas = v["HitAreas"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| h["Name"].as_str().or(h["Id"].as_str()))
        .filter(|n| !n.trim().is_empty())
        .map(str::to_string)
        .collect();
    Ok(Some(Parsed {
        root,
        model_file,
        idle: idle_of(&motions),
        motions,
        expressions,
        hit_areas,
    }))
}

/// The idle group when none is called `Idle`: one named like idle.
pub(super) fn idle_of(motions: &[MotionGroup]) -> Option<String> {
    if motions.iter().any(|g| g.group == "Idle") {
        return None;
    }
    motions
        .iter()
        .find(|g| g.group.to_ascii_lowercase().starts_with("idle"))
        .map(|g| g.group.clone())
}
