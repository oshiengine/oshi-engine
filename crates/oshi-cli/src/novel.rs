//! `oshi scene` and `oshi live2d`: novel mode places and the Live2D model.

use std::path::PathBuf;

use anyhow::Context;
use clap::Subcommand;
use serde_json::{Value, json};

use crate::client::Api;
use crate::commands::{file_name, image_type, print_json, s};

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
                    s(sc, "/id"),
                    s(sc, "/name"),
                    s(sc, "/kind")
                );
            }
        }
        SceneCmd::Show { id } => {
            let v: Value = api.get(&format!("/v1/scenes/{id}")).await?;
            print_json(&v);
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
                oshi_i18n::ta("cli-scene-added", &[("id", &s(&v, "/id"))])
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
pub enum AvatarCmd {
    /// Uploaded avatars
    List,
    /// Upload an avatar zip: a Live2D model (.model3.json, .moc3, textures)
    /// or Spine skeletons (.skel or .json, .atlas, textures)
    Add {
        file: PathBuf,
        #[arg(long)]
        name: Option<String>,
    },
    /// Make an avatar the one she uses (avatar.model)
    Use {
        id: String,
    },
    Remove {
        id: String,
    },
    /// Cubism Core: show status, --fetch it from Live2D, or --file to upload a copy
    Core {
        /// Download it from avatar.core_url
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

fn names(v: &Value, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.as_str().map(str::to_string))
        .collect()
}

pub async fn avatar(api: &Api, c: AvatarCmd) -> anyhow::Result<()> {
    match c {
        AvatarCmd::List => {
            let list: Value = api.get("/v1/avatars").await?;
            let list = list.as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                println!("{}", oshi_i18n::t("cli-avatar-empty"));
            }
            for m in list {
                let mark = if m["active"].as_bool() == Some(true) {
                    "*"
                } else {
                    " "
                };
                println!(
                    "{mark} {:<24} {:<8} {}",
                    s(&m, "/id"),
                    s(&m, "/kind"),
                    s(&m, "/name")
                );
                let groups: Vec<String> = m["motions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|g| format!("{} ({})", s(g, "/group"), s(g, "/count")))
                    .collect();
                if !groups.is_empty() {
                    println!(
                        "    {}",
                        oshi_i18n::ta("cli-avatar-motions", &[("list", &groups.join(", "))])
                    );
                }
                let ex = names(&m, "expressions");
                if !ex.is_empty() {
                    println!(
                        "    {}",
                        oshi_i18n::ta("cli-avatar-expressions", &[("list", &ex.join(", "))])
                    );
                }
            }
        }
        AvatarCmd::Add { file, name } => {
            let bytes = std::fs::read(&file).with_context(|| format!("read {}", file.display()))?;
            let mut q: Vec<(&str, &str)> = Vec::new();
            if let Some(n) = name.as_deref() {
                q.push(("name", n));
            }
            let v: Value = api
                .post_bytes("/v1/avatars", &q, bytes, "application/zip")
                .await?;
            println!(
                "{}",
                oshi_i18n::ta("cli-avatar-added", &[("id", &s(&v, "/id"))])
            );
        }
        AvatarCmd::Use { id } => {
            let _: Value = api.get(&format!("/v1/avatars/{id}")).await?;
            let mut cfg: Value = api.get("/v1/settings").await?;
            cfg["avatar"]["model"] = json!(id);
            let _: Value = api.put("/v1/settings", &cfg).await?;
            println!("{}", oshi_i18n::ta("cli-avatar-active", &[("id", &id)]));
        }
        AvatarCmd::Remove { id } => {
            let _: Value = api.delete(&format!("/v1/avatars/{id}")).await?;
            println!("{}", oshi_i18n::t("cli-avatar-removed"));
        }
        AvatarCmd::Core {
            fetch,
            accept_license,
            file,
        } => {
            let base = "/v1/avatars/runtimes/cubism-core";
            let v: Value = if let Some(f) = file {
                let bytes = std::fs::read(&f).with_context(|| format!("read {}", f.display()))?;
                api.put_bytes(base, bytes, "text/javascript").await?
            } else if fetch {
                if !accept_license {
                    let st: Value = api.get(base).await?;
                    anyhow::bail!(oshi_i18n::ta(
                        "cli-avatar-core-license",
                        &[("url", &s(&st, "/license_url"))]
                    ));
                }
                api.post(&format!("{base}/fetch"), &json!({ "accept_license": true }))
                    .await?
            } else {
                api.get(base).await?
            };
            if v["installed"].as_bool() == Some(true) {
                println!(
                    "{}",
                    oshi_i18n::ta(
                        "cli-avatar-core-installed",
                        &[("size", &s(&v, "/size")), ("sha256", &s(&v, "/sha256"))]
                    )
                );
            } else {
                println!("{}", oshi_i18n::t("cli-avatar-core-missing"));
            }
        }
    }
    Ok(())
}
