//! `oshi scene` and `oshi live2d`: novel mode places and the Live2D model.

use std::path::PathBuf;

use anyhow::Context;
use clap::Subcommand;
use serde_json::{Value, json};

use crate::client::Api;

fn s(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn image_type(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("avif") => "image/avif",
        _ => "application/octet-stream",
    }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[derive(Subcommand)]
pub enum SceneCmd {
    /// Every scene with where she is now
    List,
    /// One scene as JSON
    Show {
        id: String,
    },
    /// Add a scene
    Add {
        /// Shown to users and to her
        #[arg(long)]
        name: String,
        /// Made from the name when missing
        #[arg(long)]
        id: Option<String>,
        /// home, her_home, cafe, park, street, work, school, shop, other
        #[arg(long, default_value = "other")]
        kind: String,
        /// What the place is like, in her words (prompt text)
        #[arg(long, default_value = "")]
        description: String,
        /// Blocks of her day spent here, comma separated, e.g. social:coffee,exercise
        #[arg(long)]
        activities: Option<String>,
        /// Users can go here on their own
        #[arg(long)]
        public: bool,
    },
    /// Edit a scene as JSON in $EDITOR
    Edit {
        id: String,
    },
    /// Set the background image (or --night for the one at night)
    Background {
        id: String,
        file: PathBuf,
        #[arg(long)]
        night: bool,
    },
    Remove {
        id: String,
    },
}

fn scene_body(v: &Value) -> Value {
    let mut b = v.clone();
    if let Some(o) = b.as_object_mut() {
        o.remove("background_url");
        o.remove("background_night_url");
    }
    b
}

pub async fn scene(api: &Api, c: SceneCmd) -> anyhow::Result<()> {
    match c {
        SceneCmd::List => {
            let list: Value = api.get("/v1/scenes").await?;
            for sc in list.as_array().into_iter().flatten() {
                let public = if sc["public"].as_bool() == Some(true) {
                    oshi_i18n::t("cli-scene-public")
                } else {
                    oshi_i18n::t("cli-scene-private")
                };
                let bg = if sc["background"].is_string() {
                    String::new()
                } else {
                    format!("  {}", oshi_i18n::t("cli-scene-no-background"))
                };
                println!(
                    "{:<20} {:<24} {:<8} {public}{bg}",
                    s(sc, "id"),
                    s(sc, "name"),
                    s(sc, "kind")
                );
            }
        }
        SceneCmd::Show { id } => {
            let v: Value = api.get(&format!("/v1/scenes/{id}")).await?;
            println!("{}", serde_json::to_string_pretty(&v)?);
        }
        SceneCmd::Add {
            name,
            id,
            kind,
            description,
            activities,
            public,
        } => {
            let activities: Vec<String> = activities
                .unwrap_or_default()
                .split(',')
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty())
                .collect();
            let v: Value = api
                .post(
                    "/v1/scenes",
                    &json!({
                        "id": id, "name": name, "kind": kind, "description": description,
                        "activities": activities, "public": public,
                    }),
                )
                .await?;
            println!(
                "{}",
                oshi_i18n::ta("cli-scene-added", &[("id", &s(&v, "id"))])
            );
        }
        SceneCmd::Edit { id } => {
            let v: Value = api.get(&format!("/v1/scenes/{id}")).await?;
            let text = crate::commands::edit_text(&serde_json::to_string_pretty(&scene_body(&v))?)?;
            let body: Value = serde_json::from_str(&text).context("scene JSON")?;
            let _: Value = api.put(&format!("/v1/scenes/{id}"), &body).await?;
            println!("{}", oshi_i18n::t("cli-scene-saved"));
        }
        SceneCmd::Background { id, file, night } => {
            let bytes = std::fs::read(&file).with_context(|| format!("read {}", file.display()))?;
            let name = file_name(&file);
            let media: Value = api
                .post_bytes(
                    "/v1/media",
                    &[("name", name.as_str())],
                    bytes,
                    image_type(&file),
                )
                .await?;
            let v: Value = api.get(&format!("/v1/scenes/{id}")).await?;
            let mut body = scene_body(&v);
            let key = if night {
                "background_night"
            } else {
                "background"
            };
            body[key] = media["id"].clone();
            let _: Value = api.put(&format!("/v1/scenes/{id}"), &body).await?;
            println!("{}", oshi_i18n::t("cli-scene-saved"));
        }
        SceneCmd::Remove { id } => {
            let _: Value = api.delete(&format!("/v1/scenes/{id}")).await?;
            println!("{}", oshi_i18n::t("cli-scene-removed"));
        }
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum Live2dCmd {
    /// Uploaded models
    List,
    /// Upload a model zip (Cubism 3 or later: .model3.json, .moc3, textures)
    Add {
        file: PathBuf,
        #[arg(long)]
        name: Option<String>,
    },
    /// Make a model the one she uses (live2d.model)
    Use {
        id: String,
    },
    Remove {
        id: String,
    },
    /// Cubism Core: show status, --fetch it from Live2D, or --file to upload a copy
    Core {
        /// Download it from live2d.core_url
        #[arg(long)]
        fetch: bool,
        /// Agree to the Live2D Proprietary Software License, needed with --fetch
        #[arg(long)]
        accept_license: bool,
        /// Upload live2dcubismcore.min.js from disk
        #[arg(long)]
        file: Option<PathBuf>,
    },
}

pub async fn live2d(api: &Api, c: Live2dCmd) -> anyhow::Result<()> {
    match c {
        Live2dCmd::List => {
            let list: Value = api.get("/v1/live2d/models").await?;
            let list = list.as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                println!("{}", oshi_i18n::t("cli-live2d-empty"));
            }
            for m in list {
                let groups: Vec<String> = m["motions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|g| format!("{} ({})", s(g, "group"), s(g, "count")))
                    .collect();
                let mark = if m["active"].as_bool() == Some(true) {
                    "*"
                } else {
                    " "
                };
                println!("{mark} {:<24} {}", s(&m, "id"), s(&m, "name"));
                println!(
                    "    {}",
                    oshi_i18n::ta("cli-live2d-motions", &[("list", &groups.join(", "))])
                );
                let ex: Vec<String> = m["expressions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.as_str().map(str::to_string))
                    .collect();
                println!(
                    "    {}",
                    oshi_i18n::ta("cli-live2d-expressions", &[("list", &ex.join(", "))])
                );
            }
        }
        Live2dCmd::Add { file, name } => {
            let bytes = std::fs::read(&file).with_context(|| format!("read {}", file.display()))?;
            let mut q: Vec<(&str, &str)> = Vec::new();
            if let Some(n) = name.as_deref() {
                q.push(("name", n));
            }
            let v: Value = api
                .post_bytes("/v1/live2d/models", &q, bytes, "application/zip")
                .await?;
            println!(
                "{}",
                oshi_i18n::ta("cli-live2d-added", &[("id", &s(&v, "id"))])
            );
        }
        Live2dCmd::Use { id } => {
            let _: Value = api.get(&format!("/v1/live2d/models/{id}")).await?;
            let mut cfg: Value = api.get("/v1/settings").await?;
            cfg["live2d"]["model"] = json!(id);
            let _: Value = api.put("/v1/settings", &cfg).await?;
            println!("{}", oshi_i18n::ta("cli-live2d-active", &[("id", &id)]));
        }
        Live2dCmd::Remove { id } => {
            let _: Value = api.delete(&format!("/v1/live2d/models/{id}")).await?;
            println!("{}", oshi_i18n::t("cli-live2d-removed"));
        }
        Live2dCmd::Core {
            fetch,
            accept_license,
            file,
        } => {
            let v: Value = if let Some(f) = file {
                let bytes = std::fs::read(&f).with_context(|| format!("read {}", f.display()))?;
                api.put_bytes("/v1/live2d/core", bytes, "text/javascript")
                    .await?
            } else if fetch {
                if !accept_license {
                    let st: Value = api.get("/v1/live2d/core").await?;
                    anyhow::bail!(oshi_i18n::ta(
                        "cli-live2d-license",
                        &[("url", &s(&st, "license_url"))]
                    ));
                }
                api.post("/v1/live2d/core/fetch", &json!({ "accept_license": true }))
                    .await?
            } else {
                api.get("/v1/live2d/core").await?
            };
            if v["installed"].as_bool() == Some(true) {
                println!(
                    "{}",
                    oshi_i18n::ta(
                        "cli-live2d-core-installed",
                        &[("size", &s(&v, "size")), ("sha256", &s(&v, "sha256"))]
                    )
                );
            } else {
                println!("{}", oshi_i18n::t("cli-live2d-core-missing"));
            }
        }
    }
    Ok(())
}
