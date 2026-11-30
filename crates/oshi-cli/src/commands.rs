//! Management commands. They all go through the API of a running engine,
//! except `config` and the local parts of `doctor`.

use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::Subcommand;
use oshi_core::config::EngineConfig;
use oshi_core::paths::DataPaths;
use serde_json::{Value, json};

use crate::client::Api;

fn s(v: &Value, ptr: &str) -> String {
    match v.pointer(ptr) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn print_json(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

pub(crate) fn edit_text(initial: &str) -> anyhow::Result<String> {
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "nano".into());
    let path = std::env::temp_dir().join(format!("oshi-edit-{}.md", std::process::id()));
    std::fs::write(&path, initial)?;
    let status = std::process::Command::new(&editor)
        .arg(&path)
        .status()
        .with_context(|| format!("run editor `{editor}`"))?;
    if !status.success() {
        bail!("editor exited with {status}");
    }
    let text = std::fs::read_to_string(&path)?;
    let _ = std::fs::remove_file(&path);
    Ok(text)
}

pub async fn status(api: &Api) -> anyhow::Result<()> {
    let v: Value = api.get("/v1/status").await?;
    println!("{}  v{}", s(&v, "/character"), s(&v, "/version"));
    println!("  doing    {}", s(&v, "/doing"));
    println!("  mood     {}", s(&v, "/mood"));
    println!(
        "  model    {}  (embeddings: {})",
        s(&v, "/chat_model"),
        s(&v, "/embeddings")
    );
    println!(
        "  memories {}  sessions {}  queued {}",
        s(&v, "/memories"),
        s(&v, "/open_sessions"),
        s(&v, "/pending_jobs")
    );
    if let Some(list) = v["presence"].as_array() {
        for p in list {
            let on = if p["online"].as_bool().unwrap_or(false) {
                "online "
            } else {
                "offline"
            };
            println!("  {:<10} {on}  until {}", s(p, "/platform"), s(p, "/until"));
        }
    }
    if let Some(m) = v["modules"].as_array() {
        let names: Vec<String> = m
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect();
        println!(
            "  modules  {}",
            if names.is_empty() {
                "-".into()
            } else {
                names.join(", ")
            }
        );
    }
    Ok(())
}

pub async fn doctor(
    paths: &DataPaths,
    url: Option<String>,
    key: Option<String>,
) -> anyhow::Result<()> {
    let ok = oshi_i18n::t("cli-doctor-ok");
    let fail = oshi_i18n::t("cli-doctor-fail");
    print!("config     ");
    let layers = match oshi_core::env::LayeredConfig::load(paths) {
        Ok(l) => {
            println!("{ok}  {}", paths.config_file().display());
            l
        }
        Err(e) => {
            println!("{fail}  {e}");
            return Ok(());
        }
    };
    let file = layers
        .env()
        .vars()
        .env_file()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| oshi_i18n::t("cli-doctor-env-no-file"));
    println!(
        "env        {ok}  {}",
        oshi_i18n::ta(
            "cli-doctor-env",
            &[
                ("count", &layers.locked().len().to_string()),
                ("file", &file)
            ]
        )
    );
    for w in layers.env().warnings() {
        println!(
            "env        -  {}",
            oshi_i18n::ta("cli-env-unknown", &[("var", &w.var)])
        );
    }
    let cfg = layers.effective().clone();
    print!("database   ");
    match oshi_store::Db::open(&paths.database()) {
        Ok(db) => println!("{ok}  schema v{}", db.schema_version().unwrap_or(0)),
        Err(e) => println!("{fail}  {e}"),
    }
    print!("personality ");
    match std::fs::read_to_string(paths.personality()) {
        Ok(t) if !t.trim().is_empty() => println!("{ok}  {} words", t.split_whitespace().count()),
        _ => println!("{fail}  empty: {}", paths.personality().display()),
    }
    let profiles = oshi_llm::ProfileSet::load(Some(&paths.model_profiles_dir()))?;
    match oshi_llm::LlmRouter::from_config_env(&cfg.llm, &profiles, layers.env().vars()) {
        Ok(router) => {
            println!(
                "model      {} via {} (profile {})",
                router.chat.model, router.chat.provider_name, router.chat.profile.id
            );
            for (name, r) in router.check().await {
                match r {
                    Ok(()) => println!("provider   {ok}  {name}"),
                    Err(e) => println!("provider   {fail}  {name}: {e}"),
                }
            }
            match &router.embedding {
                Some(e) => match e.embed_one("hello").await {
                    Ok(v) => println!("embedding  {ok}  {} ({} dims)", e.model, v.len()),
                    Err(err) => println!("embedding  {fail}  {}: {err}", e.model),
                },
                None => println!("embedding  -  none configured, recall uses keywords"),
            }
        }
        Err(e) => println!("model      {fail}  {e}"),
    }
    print!("engine     ");
    match Api::new(paths, url, key) {
        Ok(api) => match api.get::<Value>("/health").await {
            Ok(v) => println!("{ok}  running v{} at {}", s(&v, "/version"), api.base),
            Err(e) => println!("-  {e}"),
        },
        Err(e) => println!("-  {e}"),
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum KeyCmd {
    /// Create a key. Levels: viewer, user, module, admin, owner
    Create {
        name: String,
        #[arg(long, default_value = "viewer")]
        level: String,
        /// Bind a user-level key to this user id
        #[arg(long)]
        user: Option<String>,
        /// Bind a module-level key to this module id
        #[arg(long)]
        module: Option<String>,
        /// Narrow the scopes (repeatable), e.g. --scope chat:send
        #[arg(long = "scope")]
        scopes: Vec<String>,
    },
    List,
    Revoke {
        id: String,
    },
}

pub async fn key(api: &Api, c: KeyCmd) -> anyhow::Result<()> {
    match c {
        KeyCmd::Create {
            name,
            level,
            user,
            module,
            scopes,
        } => {
            let body = json!({
                "name": name, "level": level, "user_id": user, "module_id": module,
                "scopes": if scopes.is_empty() { Value::Null } else { json!(scopes) },
            });
            let v: Value = api.post("/v1/keys", &body).await?;
            println!("{}", oshi_i18n::t("cli-key-created"));
            println!("  {}", s(&v, "/token"));
        }
        KeyCmd::List => {
            let v: Value = api.get("/v1/keys").await?;
            for k in v.as_array().into_iter().flatten() {
                let state = if k["revoked_at"].is_null() {
                    "active "
                } else {
                    "revoked"
                };
                println!(
                    "{}  {state}  {:<7} {:<20} oshi_{}_…",
                    s(k, "/id"),
                    s(k, "/level"),
                    s(k, "/name"),
                    s(k, "/prefix")
                );
            }
        }
        KeyCmd::Revoke { id } => {
            let _: Value = api.delete(&format!("/v1/keys/{id}")).await?;
            println!("{}", oshi_i18n::t("cli-key-revoked"));
        }
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum LoginCmd {
    /// Add a username and password for the web UI, e.g. the test login
    /// `oshi login add admin --password admin --level owner`
    Add {
        username: String,
        #[arg(long)]
        password: String,
        /// viewer, user, admin, owner
        #[arg(long, default_value = "admin")]
        level: String,
        /// User the sessions act as (required for `user` logins)
        #[arg(long)]
        user: Option<String>,
    },
    List,
    /// Set a new password; the login's sessions are signed out
    Passwd {
        /// Username or login id
        login: String,
        #[arg(long)]
        password: String,
    },
    Enable {
        login: String,
    },
    /// Turn a login off and sign out its sessions
    Disable {
        login: String,
    },
    Remove {
        login: String,
    },
}

/// Login id for a username or an id.
async fn login_id(api: &Api, login: &str) -> anyhow::Result<String> {
    let v: Value = api.get("/v1/logins").await?;
    v.as_array()
        .into_iter()
        .flatten()
        .find(|l| s(l, "/id") == login || s(l, "/username").eq_ignore_ascii_case(login))
        .map(|l| s(l, "/id"))
        .ok_or_else(|| anyhow::anyhow!(oshi_i18n::ta("cli-login-unknown", &[("login", login)])))
}

fn warn_short(password: &str) {
    let min = oshi_auth::login::MIN_PASSWORD_LEN;
    if password.chars().count() < min {
        eprintln!(
            "{}",
            oshi_i18n::ta("cli-login-short-password", &[("min", &min.to_string())])
        );
    }
}

pub async fn login(api: &Api, c: LoginCmd) -> anyhow::Result<()> {
    match c {
        LoginCmd::Add {
            username,
            password,
            level,
            user,
        } => {
            warn_short(&password);
            let v: Value = api
                .post(
                    "/v1/logins",
                    &json!({ "username": username, "password": password, "level": level,
                        "user_id": user, "allow_short_password": true }),
                )
                .await?;
            println!(
                "{}",
                oshi_i18n::ta(
                    "cli-login-added",
                    &[
                        ("username", &s(&v, "/username")),
                        ("level", &s(&v, "/level"))
                    ]
                )
            );
        }
        LoginCmd::List => {
            let v: Value = api.get("/v1/logins").await?;
            for l in v.as_array().into_iter().flatten() {
                let state = if l["disabled"].as_bool().unwrap_or(false) {
                    "disabled"
                } else {
                    "active  "
                };
                println!(
                    "{}  {state}  {:<7} {:<20} sessions {}  last {}",
                    s(l, "/id"),
                    s(l, "/level"),
                    s(l, "/username"),
                    s(l, "/sessions"),
                    s(l, "/last_login_at")
                );
            }
        }
        LoginCmd::Passwd { login, password } => {
            warn_short(&password);
            let id = login_id(api, &login).await?;
            let _: Value = api
                .patch(
                    &format!("/v1/logins/{id}"),
                    &json!({ "password": password, "allow_short_password": true }),
                )
                .await?;
            println!("{}", oshi_i18n::t("cli-login-updated"));
        }
        LoginCmd::Enable { login } => {
            let id = login_id(api, &login).await?;
            let _: Value = api
                .patch(&format!("/v1/logins/{id}"), &json!({ "disabled": false }))
                .await?;
            println!("{}", oshi_i18n::t("cli-login-updated"));
        }
        LoginCmd::Disable { login } => {
            let id = login_id(api, &login).await?;
            let _: Value = api
                .patch(&format!("/v1/logins/{id}"), &json!({ "disabled": true }))
                .await?;
            println!("{}", oshi_i18n::t("cli-login-updated"));
        }
        LoginCmd::Remove { login } => {
            let id = login_id(api, &login).await?;
            let _: Value = api.delete(&format!("/v1/logins/{id}")).await?;
            println!("{}", oshi_i18n::t("cli-login-removed"));
        }
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum UserCmd {
    Add {
        name: String,
        /// member, admin, guest
        #[arg(long, default_value = "member")]
        role: String,
        #[arg(long)]
        timezone: Option<String>,
        #[arg(long)]
        locale: Option<String>,
    },
    List,
    Show {
        id: String,
    },
    Remove {
        id: String,
    },
    /// Approve a pending user or re-enable one
    Enable {
        id: String,
    },
    Disable {
        id: String,
    },
    /// Without a platform: print a one-time code and links the person opens
    /// to link their account. With one: link directly, e.g.
    /// `oshi user link <id> telegram 123456789`
    Link {
        id: String,
        platform: Option<String>,
        external_id: Option<String>,
    },
    Unlink {
        id: String,
        platform: String,
        external_id: String,
    },
    /// Turn a feature on, off, or back to the default for one user
    Feature {
        id: String,
        feature: String,
        state: String,
    },
    /// Nudge her reply priority for this user (-1..1)
    Priority {
        id: String,
        bias: f32,
    },
}

pub async fn user(api: &Api, c: UserCmd) -> anyhow::Result<()> {
    match c {
        UserCmd::Add {
            name,
            role,
            timezone,
            locale,
        } => {
            let v: Value = api
                .post("/v1/users", &json!({ "display_name": name, "role": role, "timezone": timezone, "locale": locale }))
                .await?;
            println!(
                "{}",
                oshi_i18n::ta(
                    "cli-user-added",
                    &[("name", &s(&v, "/display_name")), ("id", &s(&v, "/id"))]
                )
            );
        }
        UserCmd::List => {
            let v: Value = api.get("/v1/users").await?;
            for e in v.as_array().into_iter().flatten() {
                let ids: Vec<String> = e["identities"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|i| format!("{}:{}", s(i, "/platform"), s(i, "/external_id")))
                    .collect();
                let on = if e["user"]["enabled"].as_bool().unwrap_or(false) {
                    ""
                } else {
                    " (disabled)"
                };
                println!(
                    "{}  {:<8} {}{on}  {}",
                    s(e, "/user/id"),
                    s(e, "/user/role"),
                    s(e, "/user/display_name"),
                    ids.join(" ")
                );
            }
        }
        UserCmd::Show { id } => {
            let v: Value = api.get(&format!("/v1/users/{id}")).await?;
            print_json(&v);
            let r: Value = api.get(&format!("/v1/users/{id}/relationship")).await?;
            print_json(&r);
        }
        UserCmd::Remove { id } => {
            let _: Value = api.delete(&format!("/v1/users/{id}")).await?;
            println!("{}", oshi_i18n::t("cli-user-removed"));
        }
        UserCmd::Enable { id } | UserCmd::Disable { id } if false => unreachable!("{id}"),
        UserCmd::Enable { id } => {
            let _: Value = api
                .patch(&format!("/v1/users/{id}"), &json!({ "enabled": true }))
                .await?;
        }
        UserCmd::Disable { id } => {
            let _: Value = api
                .patch(&format!("/v1/users/{id}"), &json!({ "enabled": false }))
                .await?;
        }
        UserCmd::Link {
            id, platform: None, ..
        } => {
            let u: Value = api.get(&format!("/v1/users/{id}")).await?;
            let v: Value = api
                .post(&format!("/v1/users/{id}/link-codes"), &json!({}))
                .await?;
            let code = s(&v, "/code");
            let expires = chrono::DateTime::parse_from_rfc3339(&s(&v, "/expires_at"))
                .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
                .unwrap_or_else(|_| s(&v, "/expires_at"));
            println!(
                "{}",
                oshi_i18n::ta(
                    "cli-link-code",
                    &[
                        ("name", &s(&u, "/user/display_name")),
                        ("code", &code),
                        ("expires", &expires)
                    ]
                )
            );
            if let Some(links) = v["links"].as_object() {
                for (platform, url) in links {
                    println!(
                        "  {}",
                        oshi_i18n::ta(
                            "cli-link-open",
                            &[("platform", platform), ("url", url.as_str().unwrap_or(""))]
                        )
                    );
                }
            }
            println!("  {}", oshi_i18n::ta("cli-link-send", &[("code", &code)]));
        }
        UserCmd::Link {
            id,
            platform: Some(platform),
            external_id,
        } => {
            let Some(external_id) = external_id else {
                bail!("{}", oshi_i18n::t("cli-link-missing-external"));
            };
            let _: Value = api
                .post(
                    &format!("/v1/users/{id}/identities"),
                    &json!({ "platform": platform, "external_id": external_id }),
                )
                .await?;
            println!(
                "{}",
                oshi_i18n::ta(
                    "cli-user-linked",
                    &[
                        ("platform", &platform),
                        ("external", &external_id),
                        ("name", &id)
                    ]
                )
            );
        }
        UserCmd::Unlink {
            id,
            platform,
            external_id,
        } => {
            let _: Value = api
                .delete(&format!(
                    "/v1/users/{id}/identities/{platform}/{external_id}"
                ))
                .await?;
        }
        UserCmd::Feature { id, feature, state } => {
            let enabled = match state.as_str() {
                "on" | "true" | "yes" => json!(true),
                "off" | "false" | "no" => json!(false),
                "default" | "reset" => Value::Null,
                other => bail!("state must be on, off or default, not `{other}`"),
            };
            let v: Value = api
                .put(
                    &format!("/v1/users/{id}/features/{feature}"),
                    &json!({ "enabled": enabled }),
                )
                .await?;
            let st = if v["enabled"].as_bool().unwrap_or(false) {
                oshi_i18n::t("cli-state-on")
            } else {
                oshi_i18n::t("cli-state-off")
            };
            println!(
                "{}",
                oshi_i18n::ta(
                    "cli-feature-set",
                    &[("feature", &feature), ("state", &st), ("name", &id)]
                )
            );
        }
        UserCmd::Priority { id, bias } => {
            let v: Value = api
                .patch(
                    &format!("/v1/users/{id}/relationship"),
                    &json!({ "priority_bias": bias }),
                )
                .await?;
            print_json(&v);
        }
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum CharacterCmd {
    /// Print the personality prompt
    Show,
    /// Edit the personality prompt in $EDITOR
    Edit,
    /// Print the structured profile (time zone, job, chronotype, ...)
    Profile,
    /// How she feels right now
    Mood,
    /// Photos of her she can send
    #[command(subcommand)]
    Album(AlbumCmd),
}

#[derive(Subcommand)]
pub enum AlbumCmd {
    List,
    /// Add a photo. She picks photos by their description.
    Add {
        file: PathBuf,
        #[arg(long)]
        description: String,
        /// Comma separated, e.g. --tags beach,summer
        #[arg(long)]
        tags: Option<String>,
    },
    Remove {
        id: i64,
    },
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
        Some("heic") => "image/heic",
        _ => "application/octet-stream",
    }
}

async fn album(api: &Api, c: AlbumCmd) -> anyhow::Result<()> {
    match c {
        AlbumCmd::List => {
            let v: Value = api.get("/v1/character/album").await?;
            let list = v.as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                println!("{}", oshi_i18n::t("cli-album-empty"));
            }
            for e in list {
                let tags: Vec<String> = e["tags"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t.as_str().map(str::to_string))
                    .collect();
                println!(
                    "{:>4}  {}{}",
                    s(&e, "/id"),
                    s(&e, "/description"),
                    if tags.is_empty() {
                        String::new()
                    } else {
                        format!("  [{}]", tags.join(", "))
                    }
                );
            }
        }
        AlbumCmd::Add {
            file,
            description,
            tags,
        } => {
            let bytes = std::fs::read(&file).with_context(|| format!("read {}", file.display()))?;
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let tags = tags.unwrap_or_default();
            let v: Value = api
                .post_bytes(
                    "/v1/character/album",
                    &[
                        ("description", description.as_str()),
                        ("tags", tags.as_str()),
                        ("name", name.as_str()),
                    ],
                    bytes,
                    image_type(&file),
                )
                .await?;
            println!(
                "{}",
                oshi_i18n::ta("cli-album-added", &[("id", &s(&v, "/id"))])
            );
        }
        AlbumCmd::Remove { id } => {
            let _: Value = api.delete(&format!("/v1/character/album/{id}")).await?;
            println!("{}", oshi_i18n::t("cli-album-removed"));
        }
    }
    Ok(())
}

pub async fn character(_paths: &DataPaths, api: &Api, c: CharacterCmd) -> anyhow::Result<()> {
    match c {
        CharacterCmd::Show => {
            let v: Value = api.get("/v1/character/personality").await?;
            println!("{}", s(&v, "/text"));
        }
        CharacterCmd::Edit => {
            let v: Value = api.get("/v1/character/personality").await?;
            let text = edit_text(&s(&v, "/text"))?;
            let _: Value = api
                .put("/v1/character/personality", &json!({ "text": text }))
                .await?;
        }
        CharacterCmd::Profile => print_json(&api.get::<Value>("/v1/character/profile").await?),
        CharacterCmd::Mood => {
            let v: Value = api.get("/v1/character/emotion").await?;
            println!("{}", s(&v, "/description"));
        }
        CharacterCmd::Album(c) => album(api, c).await?,
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum MemoryCmd {
    /// Print (or --edit) the short memory note
    Short {
        #[arg(long)]
        edit: bool,
    },
    /// Her notes about one user (or --edit)
    Profile {
        user: String,
        #[arg(long)]
        edit: bool,
    },
    /// Semantic search in long memory
    Search {
        query: String,
        #[arg(long)]
        user: Option<String>,
    },
    /// Latest long memories
    List {
        #[arg(long)]
        user: Option<String>,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    Forget {
        id: String,
    },
    /// Questions and claims she rated, with lock timers
    Stances {
        #[arg(long)]
        user: Option<String>,
    },
}

pub async fn memory(_paths: &DataPaths, api: &Api, c: MemoryCmd) -> anyhow::Result<()> {
    match c {
        MemoryCmd::Short { edit } => {
            let v: Value = api.get("/v1/memory/short").await?;
            if edit {
                let text = edit_text(&s(&v, "/text"))?;
                let _: Value = api
                    .put("/v1/memory/short", &json!({ "text": text }))
                    .await?;
            } else {
                println!("{}", s(&v, "/text"));
            }
        }
        MemoryCmd::Profile { user, edit } => {
            let v: Value = api.get(&format!("/v1/users/{user}/profile")).await?;
            if edit {
                let text = edit_text(&s(&v, "/text"))?;
                let _: Value = api
                    .put(
                        &format!("/v1/users/{user}/profile"),
                        &json!({ "text": text }),
                    )
                    .await?;
            } else {
                println!("{}", s(&v, "/text"));
            }
        }
        MemoryCmd::Search { query, user } => {
            let mut path = format!("/v1/memory/recall?q={}", urlencode(&query));
            if let Some(u) = user {
                path.push_str(&format!("&user={u}"));
            }
            let v: Value = api.get(&path).await?;
            for r in v.as_array().into_iter().flatten() {
                println!(
                    "{:.2}  {}  {}",
                    r["score"].as_f64().unwrap_or(0.0),
                    s(r, "/memory/created_at"),
                    s(r, "/memory/content")
                );
            }
        }
        MemoryCmd::List { user, kind, limit } => {
            let mut path = format!("/v1/memory?limit={limit}");
            if let Some(u) = user {
                path.push_str(&format!("&user={u}"));
            }
            if let Some(k) = kind {
                path.push_str(&format!("&kind={k}"));
            }
            let v: Value = api.get(&path).await?;
            for m in v.as_array().into_iter().flatten() {
                println!(
                    "{}  {:<10} {}  {}",
                    s(m, "/id"),
                    s(m, "/kind"),
                    s(m, "/created_at"),
                    s(m, "/content")
                );
            }
        }
        MemoryCmd::Forget { id } => {
            let _: Value = api.delete(&format!("/v1/memory/{id}")).await?;
        }
        MemoryCmd::Stances { user } => {
            let path = match user {
                Some(u) => format!("/v1/stances?user={u}"),
                None => "/v1/stances".into(),
            };
            let v: Value = api.get(&path).await?;
            for e in v.as_array().into_iter().flatten() {
                let lock = match e["remaining_secs"].as_i64() {
                    Some(sec) if sec > 0 => {
                        format!("locked {}h{:02}m", sec / 3600, (sec % 3600) / 60)
                    }
                    _ => "open".into(),
                };
                println!(
                    "{:>2}/10  {:<16} {:<14} {}",
                    s(e, "/stance/score"),
                    s(e, "/label"),
                    lock,
                    s(e, "/stance/statement")
                );
            }
        }
    }
    Ok(())
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[derive(Subcommand)]
pub enum LifeCmd {
    /// Her plan for a day (default today)
    Day {
        /// YYYY-MM-DD
        #[arg(long)]
        date: Option<String>,
    },
    /// Online or offline per platform
    Presence,
}

pub async fn life(api: &Api, c: LifeCmd) -> anyhow::Result<()> {
    match c {
        LifeCmd::Day { date } => {
            let path = match date {
                Some(d) => format!("/v1/character/life?date={d}"),
                None => "/v1/character/life".into(),
            };
            let v: Value = api.get(&path).await?;
            println!("{}\n", s(&v, "/now"));
            let tz: chrono_tz::Tz = s(&v, "/plan/timezone").parse().unwrap_or(chrono_tz::UTC);
            for b in v["plan"]["blocks"].as_array().into_iter().flatten() {
                let fmt = |p: &str| {
                    chrono::DateTime::parse_from_rfc3339(&s(b, p))
                        .map(|t| t.with_timezone(&tz).format("%H:%M").to_string())
                        .unwrap_or_default()
                };
                let avail = b["availability"].as_f64().unwrap_or(0.0);
                let bar = "▮".repeat((avail * 5.0).round() as usize);
                println!(
                    "{}–{}  {:<5} {}",
                    fmt("/start"),
                    fmt("/end"),
                    bar,
                    s(b, "/label")
                );
            }
        }
        LifeCmd::Presence => {
            let v: Value = api.get("/v1/character/presence").await?;
            for p in v.as_array().into_iter().flatten() {
                let on = if p["online"].as_bool().unwrap_or(false) {
                    "online "
                } else {
                    "offline"
                };
                println!(
                    "{:<10} {on}  {}  until {}",
                    s(p, "/platform"),
                    s(p, "/activity_label"),
                    s(p, "/until")
                );
            }
        }
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum ModuleCmd {
    /// Installed modules
    List,
    /// Browse the store
    Search {
        query: Option<String>,
    },
    /// Install from the store by id, or from a local directory
    Install {
        target: String,
        #[arg(long)]
        version: Option<String>,
        /// With a directory: run it in place (development)
        #[arg(long)]
        link: bool,
    },
    Remove {
        id: String,
    },
    Enable {
        id: String,
    },
    Disable {
        id: String,
    },
    /// Update one module, or all with --all
    Update {
        id: Option<String>,
        #[arg(long)]
        all: bool,
    },
    Rollback {
        id: String,
    },
    /// Show settings, or set one: `oshi module config telegram bot_token 123:abc`
    Config {
        id: String,
        // Own id: `key` is taken by the global `--key` (the API key).
        #[arg(id = "setting", value_name = "KEY")]
        key: Option<String>,
        value: Option<String>,
    },
}

pub async fn module(api: &Api, c: ModuleCmd) -> anyhow::Result<()> {
    match c {
        ModuleCmd::List => {
            let v: Value = api.get("/v1/modules").await?;
            for m in v["installed"].as_array().into_iter().flatten() {
                let held = s(m, "/module/installed/held/core");
                let on = if !held.is_empty() {
                    "held    "
                } else if m["module"]["installed"]["enabled"]
                    .as_bool()
                    .unwrap_or(false)
                {
                    "enabled "
                } else {
                    "disabled"
                };
                let live = if m["connected"].as_bool().unwrap_or(false) {
                    "connected"
                } else {
                    ""
                };
                let mut notes: Vec<String> = Vec::new();
                if !held.is_empty() {
                    notes.push(oshi_i18n::ta("cli-module-held", &[("core", &held)]));
                }
                let route = s(m, "/module/manifest/ui/route");
                if !route.is_empty() {
                    notes.push(oshi_i18n::ta("cli-module-ui", &[("route", &route)]));
                }
                let current = s(m, "/module/installed/current");
                let newest = s(m, "/module/store/compatible");
                let newer = match (
                    semver::Version::parse(&newest),
                    semver::Version::parse(&current),
                ) {
                    (Ok(n), Ok(c)) => n > c,
                    _ => false,
                };
                if newer {
                    notes.push(oshi_i18n::ta("cli-module-update", &[("version", &newest)]));
                }
                let later = s(m, "/module/store/needs_core/version");
                if !later.is_empty() {
                    notes.push(oshi_i18n::ta(
                        "cli-module-needs-core",
                        &[
                            ("version", &later),
                            ("core", &s(m, "/module/store/needs_core/core")),
                        ],
                    ));
                }
                println!(
                    "{:<14} {:<9} {on} {live:<9}  {}",
                    s(m, "/module/installed/id"),
                    current,
                    notes.join("; ")
                );
            }
        }
        ModuleCmd::Search { query } => {
            let path = match query {
                Some(q) => format!("/v1/store?q={}", urlencode(&q)),
                None => "/v1/store".into(),
            };
            let v: Value = api.get(&path).await?;
            for e in v.as_array().into_iter().flatten() {
                let installed = s(e, "/installed");
                let mark = if installed.is_empty() {
                    String::new()
                } else {
                    format!("[installed {installed}]")
                };
                println!(
                    "{:<14} {}  {mark}",
                    s(e, "/module/id"),
                    s(e, "/module/description")
                );
            }
        }
        ModuleCmd::Install {
            target,
            version,
            link,
        } => {
            let path = PathBuf::from(&target);
            let body = if path.join("oshi-module.toml").exists() {
                let abs = std::fs::canonicalize(&path)?;
                json!({ "path": abs, "link": link })
            } else {
                json!({ "id": target, "version": version })
            };
            let v: Value = api.post("/v1/modules/install", &body).await?;
            println!(
                "{}",
                oshi_i18n::ta(
                    "cli-module-installed",
                    &[("id", &s(&v, "/id")), ("version", &s(&v, "/current"))]
                )
            );
        }
        ModuleCmd::Remove { id } => {
            let _: Value = api.delete(&format!("/v1/modules/{id}")).await?;
            println!("{}", oshi_i18n::ta("cli-module-removed", &[("id", &id)]));
        }
        ModuleCmd::Enable { id } => {
            let _: Value = api
                .post(&format!("/v1/modules/{id}/enable"), &json!({}))
                .await?;
            println!("{}", oshi_i18n::ta("cli-module-enabled", &[("id", &id)]));
        }
        ModuleCmd::Disable { id } => {
            let _: Value = api
                .post(&format!("/v1/modules/{id}/disable"), &json!({}))
                .await?;
            println!("{}", oshi_i18n::ta("cli-module-disabled", &[("id", &id)]));
        }
        ModuleCmd::Update { id, all } => {
            let ids: Vec<String> = match (id, all) {
                (Some(i), _) => vec![i],
                (None, true) => {
                    let v: Value = api.get("/v1/modules").await?;
                    v["installed"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|m| s(m, "/module/installed/id"))
                        .collect()
                }
                (None, false) => bail!("give a module id or --all"),
            };
            for i in ids {
                let v: Value = api
                    .post(&format!("/v1/modules/{i}/update"), &json!({}))
                    .await?;
                let to = s(&v, "/updated_to");
                let held = s(&v, "/held/core");
                let text = if v["resumed"].as_bool().unwrap_or(false) {
                    oshi_i18n::ta("cli-module-resumed", &[("version", &to)])
                } else if !held.is_empty() {
                    oshi_i18n::ta("cli-module-held", &[("core", &held)])
                } else if to.is_empty() {
                    "up to date".into()
                } else {
                    to
                };
                println!("{i}: {text}");
            }
        }
        ModuleCmd::Rollback { id } => {
            let v: Value = api
                .post(&format!("/v1/modules/{id}/rollback"), &json!({}))
                .await?;
            println!("{id}: {}", s(&v, "/version"));
        }
        ModuleCmd::Config { id, key, value } => match (key, value) {
            (Some(k), Some(v)) => {
                let parsed: Value = serde_json::from_str(&v).unwrap_or(Value::String(v));
                let out: Value = api
                    .put(&format!("/v1/modules/{id}/settings"), &json!({ k: parsed }))
                    .await?;
                print_json(&out);
            }
            _ => print_json(
                &api.get::<Value>(&format!("/v1/modules/{id}/settings"))
                    .await?,
            ),
        },
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum UpdateCmd {
    /// Is a newer version available?
    Check,
    /// Download, back up, install and restart
    Apply {
        /// Do not ask before disabling modules that have no release for
        /// the new version
        #[arg(long, short)]
        yes: bool,
    },
    /// Backups kept by the updater
    Backups,
    /// Restore a backup by hand (stop the engine first)
    Restore { dir: PathBuf },
}

/// Prints the modules a core update would leave behind. False when none.
fn print_left_behind(status: &Value, version: &str) -> bool {
    let list = status["blocked_by"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        return false;
    }
    println!(
        "{}",
        oshi_i18n::ta("cli-update-left-behind", &[("version", version)])
    );
    for m in &list {
        let needs = s(m, "/needs");
        let needs = if needs.is_empty() {
            oshi_i18n::t("cli-update-needs-unknown")
        } else {
            oshi_i18n::ta("cli-update-needs", &[("range", &needs)])
        };
        let err = s(m, "/error");
        let err = if err.is_empty() {
            String::new()
        } else {
            format!("  ({err})")
        };
        println!(
            "  {:<14} {:<9} {needs}{err}",
            s(m, "/module"),
            s(m, "/installed")
        );
    }
    true
}

fn confirm(prompt: &str) -> anyhow::Result<bool> {
    use std::io::Write;
    print!("{prompt} ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim().to_lowercase().as_str(), "y" | "yes"))
}

pub async fn update(paths: &DataPaths, api: &Api, c: UpdateCmd) -> anyhow::Result<()> {
    match c {
        UpdateCmd::Check => {
            let v: Value = api.get("/v1/updates").await?;
            let current = s(&v, "/current");
            match v.get("latest").filter(|l| !l.is_null()) {
                Some(l) => {
                    let version = s(l, "/version");
                    println!(
                        "{}",
                        oshi_i18n::ta(
                            "cli-update-available",
                            &[("version", &version), ("current", &current)]
                        )
                    );
                    print_left_behind(&v, &version);
                    let waits: Vec<String> = v["auto_waits_for"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|m| m.as_str().map(str::to_string))
                        .collect();
                    if v["auto"].as_bool().unwrap_or(false) && !waits.is_empty() {
                        println!(
                            "{}",
                            oshi_i18n::ta(
                                "cli-update-auto-waits",
                                &[("modules", &waits.join(", "))]
                            )
                        );
                    }
                }
                None => println!(
                    "{}",
                    oshi_i18n::ta("cli-update-none", &[("version", &current)])
                ),
            }
        }
        UpdateCmd::Apply { yes } => {
            let st: Value = api.get("/v1/updates").await?;
            let Some(latest) = st.get("latest").filter(|l| !l.is_null()) else {
                println!(
                    "{}",
                    oshi_i18n::ta("cli-update-none", &[("version", &s(&st, "/current"))])
                );
                return Ok(());
            };
            let version = s(latest, "/version");
            let left = print_left_behind(&st, &version);
            if left
                && !yes
                && !confirm(&oshi_i18n::ta(
                    "cli-update-confirm",
                    &[("version", &version)],
                ))?
            {
                println!("{}", oshi_i18n::t("cli-update-cancelled"));
                return Ok(());
            }
            let v: Value = api
                .post(
                    "/v1/updates/apply",
                    &json!({ "confirm_left_behind": left || yes }),
                )
                .await?;
            println!(
                "{}",
                oshi_i18n::ta("cli-update-applied", &[("version", &s(&v, "/version"))])
            );
        }
        UpdateCmd::Backups => {
            let v: Value = api.get("/v1/updates/backups").await?;
            print_json(&v);
        }
        UpdateCmd::Restore { dir } => {
            let cfg = EngineConfig::load_effective(paths)?;
            let updater = oshi_update::Updater::new(
                cfg.updates,
                paths.clone(),
                oshi_core::ENGINE_VERSION.parse()?,
            );
            updater.restore(&dir, &std::env::current_exe()?)?;
            println!("restored {}", dir.display());
        }
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum ConfigCmd {
    /// Data directory and important files
    Paths,
    /// The effective config: defaults, oshi.toml, then env on top
    Show,
}

pub fn config(paths: &DataPaths, c: ConfigCmd) -> anyhow::Result<()> {
    match c {
        ConfigCmd::Paths => {
            println!("data         {}", paths.root.display());
            println!("config       {}", paths.config_file().display());
            println!("database     {}", paths.database().display());
            println!("personality  {}", paths.personality().display());
            println!("short memory {}", paths.short_memory().display());
            println!("profiles     {}", paths.user_profiles_dir().display());
            println!("stances      {}", paths.stances_file().display());
            println!("prompts      {}", paths.prompts_dir().display());
            println!("modules      {}", paths.modules_dir().display());
            println!("backups      {}", paths.backups_dir().display());
            println!("logs         {}", paths.logs_dir().display());
        }
        ConfigCmd::Show => {
            let layers = oshi_core::env::LayeredConfig::load(paths)?;
            println!("{}", layers.effective().to_toml()?);
            let locked = layers.locked();
            if !locked.is_empty() {
                println!("# {}", oshi_i18n::t("cli-config-locked-title"));
                for (path, var) in locked {
                    println!(
                        "#   {}",
                        oshi_i18n::ta("cli-config-locked", &[("path", &path), ("var", &var)])
                    );
                }
            }
        }
    }
    Ok(())
}
