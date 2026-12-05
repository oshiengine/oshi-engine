//! Management commands. They all go through the API of a running engine,
//! except `config` and the local parts of `doctor`.

use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::Subcommand;
use oshi_core::config::EngineConfig;
use oshi_core::paths::DataPaths;
use serde_json::{Value, json};

use crate::client::Api;

pub(crate) fn s(v: &Value, ptr: &str) -> String {
    match v.pointer(ptr) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// "online" or "offline" for a presence entry.
fn online(p: &Value) -> String {
    if p["online"].as_bool().unwrap_or(false) {
        oshi_i18n::t("cli-presence-online")
    } else {
        oshi_i18n::t("cli-presence-offline")
    }
}

/// A doctor row label, padded so the results line up.
fn row(key: &str) -> String {
    format!("{:<10} ", oshi_i18n::t(key))
}

pub(crate) fn print_json(v: &Value) {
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
        bail!(oshi_i18n::ta(
            "cli-editor-failed",
            &[("status", &status.to_string())]
        ));
    }
    let text = std::fs::read_to_string(&path)?;
    let _ = std::fs::remove_file(&path);
    Ok(text)
}

pub async fn status(api: &Api) -> anyhow::Result<()> {
    let v: Value = api.get("/v1/status").await?;
    println!("{}  v{}", s(&v, "/character"), s(&v, "/version"));
    println!(
        "  {:<8} {}",
        oshi_i18n::t("cli-status-doing"),
        s(&v, "/doing")
    );
    println!(
        "  {:<8} {}",
        oshi_i18n::t("cli-status-mood"),
        s(&v, "/mood")
    );
    println!(
        "  {:<8} {}  ({})",
        oshi_i18n::t("cli-status-model"),
        s(&v, "/chat_model"),
        oshi_i18n::ta("cli-status-embeddings", &[("model", &s(&v, "/embeddings"))])
    );
    println!(
        "  {}",
        oshi_i18n::ta(
            "cli-status-counts",
            &[
                ("memories", &s(&v, "/memories")),
                ("sessions", &s(&v, "/open_sessions")),
                ("queued", &s(&v, "/pending_jobs"))
            ]
        )
    );
    if let Some(list) = v["presence"].as_array() {
        for p in list {
            println!(
                "  {:<10} {:<7}  {}",
                s(p, "/platform"),
                online(p),
                oshi_i18n::ta("cli-presence-until", &[("time", &s(p, "/until"))])
            );
        }
    }
    if let Some(m) = v["modules"].as_array() {
        let names: Vec<String> = m
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect();
        println!(
            "  {:<8} {}",
            oshi_i18n::t("cli-status-modules"),
            if names.is_empty() {
                "-".into()
            } else {
                names.join(", ")
            }
        );
    }
    for p in v["failing_modules"].as_array().into_iter().flatten() {
        println!(
            "  {:<8} {}",
            oshi_i18n::t("cli-status-failing"),
            failing_line(p)
        );
    }
    Ok(())
}

/// The counts a delete answers with.
fn removed_line(r: &Value) -> String {
    let n = |k: &str| r[k].as_u64().unwrap_or(0).to_string();
    oshi_i18n::ta(
        "cli-removed-counts",
        &[
            ("chats", &n("chats")),
            ("messages", &n("messages")),
            ("memories", &n("memories")),
            ("files", &n("files")),
            ("contacts", &n("contacts")),
        ],
    )
}

/// "telegram: Another instance is using this bot token (since 10:42)".
fn failing_line(p: &Value) -> String {
    let message = s(p, "/message");
    let since = p["since"]
        .as_str()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string());
    match since {
        Some(at) => oshi_i18n::ta(
            "cli-module-failing-since",
            &[
                ("module", &s(p, "/module_id")),
                ("message", &message),
                ("time", &at),
            ],
        ),
        None => format!("{}: {message}", s(p, "/module_id")),
    }
}

pub async fn doctor(
    paths: &DataPaths,
    url: Option<String>,
    key: Option<String>,
) -> anyhow::Result<()> {
    let ok = oshi_i18n::t("cli-doctor-ok");
    let fail = oshi_i18n::t("cli-doctor-fail");
    print!("{}", row("cli-doctor-label-config"));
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
    let env = row("cli-doctor-label-env");
    println!(
        "{env}{ok}  {}",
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
            "{env}-  {}",
            oshi_i18n::ta("cli-env-unknown", &[("var", &w.var)])
        );
    }
    let cfg = layers.effective().clone();
    print!("{}", row("cli-doctor-label-database"));
    match oshi_store::Db::open(&paths.database()) {
        Ok(db) => println!(
            "{ok}  {}",
            oshi_i18n::ta(
                "cli-doctor-schema",
                &[("version", &db.schema_version().unwrap_or(0).to_string())]
            )
        ),
        Err(e) => println!("{fail}  {e}"),
    }
    print!("{}", row("cli-doctor-label-personality"));
    match std::fs::read_to_string(paths.personality()) {
        Ok(t) if !t.trim().is_empty() => println!(
            "{ok}  {}",
            oshi_i18n::ta(
                "cli-doctor-words",
                &[("count", &t.split_whitespace().count().to_string())]
            )
        ),
        _ => println!(
            "{fail}  {}",
            oshi_i18n::ta(
                "cli-doctor-personality-empty",
                &[("path", &paths.personality().display().to_string())]
            )
        ),
    }
    let model = row("cli-doctor-label-model");
    let profiles = oshi_llm::ProfileSet::load(Some(&paths.model_profiles_dir()))?;
    match oshi_llm::LlmRouter::from_config_env(&cfg.llm, &profiles, layers.env().vars()) {
        Ok(router) => {
            println!(
                "{model}{}",
                oshi_i18n::ta(
                    "cli-doctor-model",
                    &[
                        ("model", &router.chat.model),
                        ("provider", &router.chat.provider_name),
                        ("profile", &router.chat.profile.id)
                    ]
                )
            );
            let provider = row("cli-doctor-label-provider");
            for (name, r) in router.check().await {
                match r {
                    Ok(()) => println!("{provider}{ok}  {name}"),
                    Err(e) => println!("{provider}{fail}  {name}: {e}"),
                }
            }
            let embedding = row("cli-doctor-label-embedding");
            match &router.embedding {
                Some(e) => match e.embed_one("hello").await {
                    Ok(v) => println!(
                        "{embedding}{ok}  {}",
                        oshi_i18n::ta(
                            "cli-doctor-embedding",
                            &[("model", &e.model), ("dims", &v.len().to_string())]
                        )
                    ),
                    Err(err) => println!("{embedding}{fail}  {}: {err}", e.model),
                },
                None => println!(
                    "{embedding}-  {}",
                    oshi_i18n::t("cli-doctor-embedding-none")
                ),
            }
        }
        Err(e) => println!("{model}{fail}  {e}"),
    }
    print!("{}", row("cli-doctor-label-engine"));
    let api = match Api::new(paths, url, key) {
        Ok(api) => api,
        Err(e) => {
            println!("-  {e}");
            return Ok(());
        }
    };
    match api.get::<Value>("/health").await {
        Ok(v) => println!(
            "{ok}  {}",
            oshi_i18n::ta(
                "cli-doctor-engine-running",
                &[("version", &s(&v, "/version")), ("url", &api.base)]
            )
        ),
        Err(e) => {
            println!("-  {e}");
            return Ok(());
        }
    }
    let modules = row("cli-doctor-label-modules");
    match api.get::<Value>("/v1/status").await {
        Ok(v) => {
            let failing: Vec<&Value> = v["failing_modules"]
                .as_array()
                .into_iter()
                .flatten()
                .collect();
            if failing.is_empty() {
                let count = v["modules"].as_array().map_or(0, Vec::len);
                println!(
                    "{modules}{ok}  {}",
                    oshi_i18n::ta("cli-doctor-modules", &[("count", &count.to_string())])
                );
            }
            for p in failing {
                println!("{modules}{fail}  {}", failing_line(p));
            }
        }
        Err(e) => println!("{modules}-  {e}"),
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
                    oshi_i18n::t("cli-key-state-active")
                } else {
                    oshi_i18n::t("cli-key-state-revoked")
                };
                println!(
                    "{}  {state:<7}  {:<7} {:<20} oshi_{}_…",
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
                    oshi_i18n::t("cli-login-state-disabled")
                } else {
                    oshi_i18n::t("cli-login-state-active")
                };
                println!(
                    "{}  {state:<8}  {:<7} {:<20} {}",
                    s(l, "/id"),
                    s(l, "/level"),
                    s(l, "/username"),
                    oshi_i18n::ta(
                        "cli-login-sessions",
                        &[
                            ("sessions", &s(l, "/sessions")),
                            ("last", &s(l, "/last_login_at"))
                        ]
                    )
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
    /// Delete a user with their chats, their messages in group chats and
    /// what she remembers about them
    Remove {
        id: String,
        /// Keep their contact as someone she knows who is not a user
        #[arg(long)]
        keep_contact: bool,
    },
    /// List chats, all of them or one user's
    Chats {
        id: Option<String>,
    },
    /// Delete one chat with its messages and the memories written from it
    RemoveChat {
        chat: String,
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
                    String::new()
                } else {
                    format!(" {}", oshi_i18n::t("cli-user-disabled"))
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
            let r: Value = api.get(&format!("/v1/contacts/{id}")).await?;
            print_json(&r);
        }
        UserCmd::Remove { id, keep_contact } => {
            let q = if keep_contact {
                "?keep_contact=true"
            } else {
                ""
            };
            let v: Value = api.delete(&format!("/v1/users/{id}{q}")).await?;
            println!("{}", oshi_i18n::t("cli-user-removed"));
            if keep_contact {
                println!("{}", oshi_i18n::t("cli-user-contact-kept"));
            }
            println!("  {}", removed_line(&v["removed"]));
        }
        UserCmd::Chats { id } => {
            let list: Value = api.get("/v1/chats").await?;
            let users: Value = api.get("/v1/users").await?;
            let name = |uid: &str| {
                users
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|e| s(e, "/user/id") == uid)
                    .map(|e| s(e, "/user/display_name"))
                    .unwrap_or_default()
            };
            for c in list.as_array().into_iter().flatten() {
                let uid = s(c, "/user_id");
                if id.as_deref().is_some_and(|want| want != uid) {
                    continue;
                }
                let who = if uid.is_empty() {
                    s(c, "/title")
                } else {
                    name(&uid)
                };
                let last = c["last_message_at"]
                    .as_str()
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                    .map(|t| {
                        t.with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M")
                            .to_string()
                    })
                    .unwrap_or_default();
                println!(
                    "{}  {:<10} {:<8} {:<16} {who}",
                    s(c, "/id"),
                    s(c, "/platform"),
                    s(c, "/kind"),
                    last
                );
            }
        }
        UserCmd::RemoveChat { chat } => {
            let v: Value = api.delete(&format!("/v1/chats/{chat}")).await?;
            println!("{}", oshi_i18n::t("cli-chat-removed"));
            println!("  {}", removed_line(&v["removed"]));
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
                other => bail!(oshi_i18n::ta("cli-feature-bad-state", &[("state", other)])),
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

/// Content type sent with an uploaded image. The engine checks the bytes
/// itself; this is only the hint.
pub(crate) fn image_type(path: &std::path::Path) -> &'static str {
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
        Some("avif") => "image/avif",
        _ => "application/octet-stream",
    }
}

/// The last part of `path`, or an empty string.
pub(crate) fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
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
            let name = file_name(&file);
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
                        let time = format!("{}h{:02}m", sec / 3600, (sec % 3600) / 60);
                        oshi_i18n::ta("cli-stance-locked", &[("time", &time)])
                    }
                    _ => oshi_i18n::t("cli-stance-open"),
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
    /// Her activities: one day as she lived it, or what is coming
    Activities {
        /// YYYY-MM-DD; without it, now and what is planned
        #[arg(long)]
        date: Option<String>,
    },
    /// Change or cancel one activity
    #[command(subcommand)]
    Activity(ActivityCmd),
    /// Her own events, who she invited and their answers, and today's roll
    Events {
        /// YYYY-MM-DD; without it, two weeks back and ahead
        #[arg(long)]
        date: Option<String>,
    },
    /// Plan, change or delete one of her events
    #[command(subcommand)]
    Event(EventCmd),
    /// Her plans for a week, with where each block comes from
    Week {
        /// First day, YYYY-MM-DD (default today)
        #[arg(long)]
        date: Option<String>,
        #[arg(long, default_value_t = 7)]
        days: u32,
    },
    /// The blocks of her week
    #[command(subcommand)]
    Block(BlockCmd),
}

#[derive(Subcommand)]
pub enum EventCmd {
    /// She plans one now
    Plan,
    /// Move, resize or rename one, or set someone's answer
    Change {
        id: String,
        /// 20:00, tomorrow 18:30, or RFC 3339
        #[arg(long)]
        at: Option<String>,
        #[arg(long)]
        minutes: Option<u32>,
        #[arg(long)]
        title: Option<String>,
        /// A contact id from `oshi life events`, with --answer
        #[arg(long)]
        guest: Option<String>,
        /// yes, no, maybe or invited
        #[arg(long)]
        answer: Option<String>,
    },
    /// Call one off
    Cancel { id: String },
    /// Delete one with its guests
    Delete { id: String },
}

#[derive(Subcommand)]
pub enum BlockCmd {
    /// Every block with its days and times
    List,
    /// Presets to start from
    Presets,
    /// Add the blocks of a preset
    Add {
        /// A preset id from `oshi life block presets`
        #[arg(long)]
        preset: String,
    },
    /// Remove one block
    Remove { id: String },
    /// Forget the saved week and plan from the occupation settings again
    Reset,
}

#[derive(Subcommand)]
pub enum ActivityCmd {
    /// Plan one, or start it now without --at
    Add {
        title: String,
        /// meal, social, outing, exercise, hobby, errand, chores, free, work, study
        #[arg(long)]
        kind: String,
        /// How long she is there, without the trips
        #[arg(long)]
        minutes: Option<u32>,
        /// 20:00, tomorrow 18:30, or RFC 3339
        #[arg(long)]
        at: Option<String>,
        #[arg(long)]
        place: Option<String>,
        /// A part, as "title=minutes"; repeat in order
        #[arg(long = "step")]
        steps: Vec<String>,
    },
    /// Move, resize or rename one; --step for one part
    Change {
        id: String,
        #[arg(long)]
        at: Option<String>,
        #[arg(long)]
        minutes: Option<u32>,
        #[arg(long)]
        title: Option<String>,
        /// Part number, from 1
        #[arg(long)]
        step: Option<usize>,
    },
    /// Call one off (stops it when it runs); --step for one part
    Cancel {
        id: String,
        #[arg(long)]
        step: Option<usize>,
    },
}

fn local_hm(v: &Value, ptr: &str, tz: chrono_tz::Tz) -> String {
    chrono::DateTime::parse_from_rfc3339(&s(v, ptr))
        .map(|t| t.with_timezone(&tz).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// One activity: a heading line and its parts.
fn print_activity(a: &Value, tz: chrono_tz::Tz) {
    let day = chrono::DateTime::parse_from_rfc3339(&s(a, "/start"))
        .map(|t| t.with_timezone(&tz).format("%a %d %b").to_string())
        .unwrap_or_default();
    println!(
        "{day}  {}–{}  {:<9} {}  [{}]",
        local_hm(a, "/start", tz),
        local_hm(a, "/end", tz),
        s(a, "/status"),
        s(a, "/summary"),
        s(a, "/id")
    );
    let cur = a["current_part"].as_u64();
    for (i, p) in a["parts"].as_array().into_iter().flatten().enumerate() {
        let mark = if cur == Some(i as u64) { "▶" } else { " " };
        let n = p["step"]
            .as_u64()
            .map(|n| format!("{:>2}.", n + 1))
            .unwrap_or_else(|| "   ".into());
        println!(
            "      {mark} {n} {}–{}  {}",
            local_hm(p, "/start", tz),
            local_hm(p, "/end", tz),
            s(p, "/label")
        );
    }
}

pub async fn activity(api: &Api, c: ActivityCmd) -> anyhow::Result<()> {
    let tz: chrono_tz::Tz = {
        let p: Value = api.get("/v1/character/profile").await?;
        s(&p, "/timezone").parse().unwrap_or(chrono_tz::UTC)
    };
    let v: Value = match c {
        ActivityCmd::Add {
            title,
            kind,
            minutes,
            at,
            place,
            steps,
        } => {
            let steps: Vec<Value> = steps
                .iter()
                .map(|st| {
                    let (t, m) = st.rsplit_once('=').unwrap_or((st.as_str(), "15"));
                    json!({ "title": t.trim(), "minutes": m.trim().parse::<u32>().unwrap_or(15) })
                })
                .collect();
            api.post(
                "/v1/activities",
                &json!({ "title": title, "kind": kind, "minutes": minutes, "at": at, "place": place, "steps": steps }),
            )
            .await?
        }
        ActivityCmd::Change {
            id,
            at,
            minutes,
            title,
            step,
        } => {
            api.patch(
                &format!("/v1/activities/{}", urlencode(&id)),
                &json!({ "at": at, "minutes": minutes, "title": title, "step": step.map(|n| n.saturating_sub(1)) }),
            )
            .await?
        }
        ActivityCmd::Cancel { id, step: None } => {
            api.delete(&format!("/v1/activities/{}", urlencode(&id)))
                .await?
        }
        ActivityCmd::Cancel { id, step: Some(n) } => {
            api.patch(
                &format!("/v1/activities/{}", urlencode(&id)),
                &json!({ "step": n.saturating_sub(1), "cancel": true }),
            )
            .await?
        }
    };
    print_activity(&v["activity"], tz);
    for n in v["notes"].as_array().into_iter().flatten() {
        println!("  {}", n.as_str().unwrap_or_default());
    }
    Ok(())
}

/// One event: the activity line, the note, how it went and each guest.
fn print_event(v: &Value, tz: chrono_tz::Tz) {
    print_activity(v, tz);
    let e = &v["event"];
    let note = s(e, "/note");
    if !note.is_empty() {
        println!("        {} · {}", s(e, "/kind"), note);
    }
    for g in e["guests"].as_array().into_iter().flatten() {
        println!(
            "        {:<10} {}  [{}]",
            oshi_i18n::t(&format!(
                "cli-event-guest-{}",
                s(g, "/status").replace('_', "-")
            )),
            s(g, "/name"),
            s(g, "/contact_id")
        );
    }
    let outcome = s(e, "/outcome");
    if !outcome.is_empty() {
        println!(
            "        {}",
            oshi_i18n::ta("cli-event-outcome", &[("text", &outcome)])
        );
    }
}

async fn events(api: &Api, date: Option<String>) -> anyhow::Result<()> {
    let p: Value = api.get("/v1/character/profile").await?;
    let tz: chrono_tz::Tz = s(&p, "/timezone").parse().unwrap_or(chrono_tz::UTC);
    let path = match date {
        Some(d) => format!("/v1/character/events?date={}", urlencode(&d)),
        None => "/v1/character/events".into(),
    };
    let v: Value = api.get(&path).await?;
    let r = &v["roll"];
    let key = if v["enabled"].as_bool() == Some(false) {
        "cli-event-roll-off"
    } else if r["done"].as_bool() == Some(true) {
        if r["plan"].as_bool() == Some(true) {
            "cli-event-roll-yes"
        } else if r["capped"].as_bool() == Some(true) {
            "cli-event-roll-capped"
        } else {
            "cli-event-roll-no"
        }
    } else {
        "cli-event-roll-later"
    };
    let chance = format!("{:.0}", r["chance"].as_f64().unwrap_or(0.0) * 100.0);
    println!(
        "{}\n",
        oshi_i18n::ta(
            key,
            &[("chance", &chance), ("time", &local_hm(r, "/at", tz))]
        )
    );
    let list = v["events"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        println!("{}", oshi_i18n::t("cli-events-none"));
    }
    for e in list {
        print_event(&e, tz);
    }
    Ok(())
}

pub async fn event(api: &Api, c: EventCmd) -> anyhow::Result<()> {
    let tz: chrono_tz::Tz = {
        let p: Value = api.get("/v1/character/profile").await?;
        s(&p, "/timezone").parse().unwrap_or(chrono_tz::UTC)
    };
    let v: Value = match c {
        EventCmd::Plan => {
            let v: Value = api.post("/v1/character/events", &json!({})).await?;
            match v.get("event").filter(|e| e.is_object()) {
                Some(e) => print_event(e, tz),
                None => println!(
                    "{}",
                    oshi_i18n::ta("cli-event-dropped", &[("why", &s(&v, "/dropped"))])
                ),
            }
            return print_list(&v["notes"]);
        }
        EventCmd::Change {
            id,
            at,
            minutes,
            title,
            guest,
            answer,
        } => {
            let answers: Vec<Value> = match (guest, answer) {
                (Some(g), Some(a)) => vec![json!({ "contact_id": g, "status": a })],
                (None, None) => Vec::new(),
                _ => anyhow::bail!(oshi_i18n::t("cli-event-guest-and-answer")),
            };
            api.patch(
                &format!("/v1/character/events/{}", urlencode(&id)),
                &json!({ "at": at, "minutes": minutes, "title": title, "answers": answers }),
            )
            .await?
        }
        EventCmd::Cancel { id } => {
            api.patch(
                &format!("/v1/character/events/{}", urlencode(&id)),
                &json!({ "cancel": true }),
            )
            .await?
        }
        EventCmd::Delete { id } => {
            let _: Value = api
                .delete(&format!("/v1/character/events/{}", urlencode(&id)))
                .await?;
            println!("{}", oshi_i18n::t("cli-event-deleted"));
            return Ok(());
        }
    };
    print_event(&v["event"], tz);
    print_list(&v["notes"])
}

fn print_list(v: &Value) -> anyhow::Result<()> {
    for n in v.as_array().into_iter().flatten() {
        println!("  {}", n.as_str().unwrap_or_default());
    }
    Ok(())
}

/// Days, times and the repeat rule of a block, e.g. "Mon Wed 18:30–19:45
/// every 2 weeks".
fn block_rule(b: &Value) -> String {
    let mut parts = Vec::new();
    match b["date"].as_str() {
        Some(d) => parts.push(oshi_i18n::ta("cli-week-on", &[("date", d)])),
        None => {
            let days: Vec<&str> = b["days"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            parts.push(days.join(" "));
        }
    }
    parts.push(format!("{}–{}", s(b, "/start"), s(b, "/end")));
    if b["date"].is_null() {
        let every = b["every_weeks"].as_u64().unwrap_or(1);
        if every > 1 {
            parts.push(oshi_i18n::ta(
                "cli-week-every",
                &[("n", &every.to_string())],
            ));
        }
        match b["nth"].as_i64().unwrap_or(0) {
            0 => {}
            n if n < 0 => parts.push(oshi_i18n::t("cli-week-nth-last")),
            n => parts.push(oshi_i18n::t(&format!("cli-week-nth-{n}"))),
        }
        if let Some(d) = b["from"].as_str() {
            parts.push(oshi_i18n::ta("cli-week-from", &[("date", d)]));
        }
        if let Some(d) = b["until"].as_str() {
            parts.push(oshi_i18n::ta("cli-week-until", &[("date", d)]));
        }
    }
    if b["enabled"].as_bool() == Some(false) {
        parts.push(oshi_i18n::t("cli-week-off"));
    }
    parts.join("  ")
}

fn print_blocks(v: &Value) {
    if v["custom"].as_bool() == Some(false) {
        println!("{}\n", oshi_i18n::t("cli-week-from-occupation"));
    }
    let blocks = v["blocks"].as_array().cloned().unwrap_or_default();
    if blocks.is_empty() {
        println!("{}", oshi_i18n::t("cli-week-none"));
    }
    for b in blocks {
        println!(
            "{:<18} {:<9} {:<30} {}",
            s(&b, "/id"),
            s(&b, "/kind"),
            s(&b, "/title"),
            block_rule(&b)
        );
    }
}

pub async fn block(api: &Api, c: BlockCmd) -> anyhow::Result<()> {
    match c {
        BlockCmd::List => {
            let v: Value = api.get("/v1/character/week").await?;
            print_blocks(&v);
        }
        BlockCmd::Presets => {
            let v: Value = api.get("/v1/character/presets").await?;
            for p in v["presets"].as_array().into_iter().flatten() {
                println!("{:<14} {}", s(p, "/id"), s(p, "/name"));
                for b in p["blocks"].as_array().into_iter().flatten() {
                    println!("               {}  {}", s(b, "/title"), block_rule(b));
                }
            }
        }
        BlockCmd::Add { preset } => {
            let v: Value = api
                .post("/v1/character/week/blocks", &json!({ "preset": preset }))
                .await?;
            let ids: Vec<&str> = v["added"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            println!(
                "{}",
                oshi_i18n::ta("cli-week-added", &[("ids", &ids.join(", "))])
            );
            print_notes(&v);
        }
        BlockCmd::Remove { id } => {
            let v: Value = api
                .delete(&format!("/v1/character/week/blocks/{}", urlencode(&id)))
                .await?;
            let n = v["blocks"].as_array().map_or(0, Vec::len);
            println!(
                "{}",
                oshi_i18n::ta("cli-week-saved", &[("count", &n.to_string())])
            );
            print_notes(&v);
        }
        BlockCmd::Reset => {
            let _: Value = api.delete("/v1/character/week").await?;
            println!("{}", oshi_i18n::t("cli-week-reset"));
        }
    }
    Ok(())
}

fn print_notes(v: &Value) {
    for n in v["notes"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(v["locked_ignored"].as_array().into_iter().flatten())
    {
        println!("  {}", n.as_str().unwrap_or_default());
    }
}

/// A week of plans: each block with its source, then what became of the
/// blocks of her week that day.
async fn week(api: &Api, date: Option<String>, days: u32) -> anyhow::Result<()> {
    let mut path = format!("/v1/character/week/preview?days={days}");
    if let Some(d) = date {
        path.push_str(&format!("&date={}", urlencode(&d)));
    }
    let v: Value = api.get(&path).await?;
    let tz: chrono_tz::Tz = s(&v, "/timezone").parse().unwrap_or(chrono_tz::UTC);
    if v["custom"].as_bool() == Some(false) {
        println!("{}\n", oshi_i18n::t("cli-week-from-occupation"));
    }
    let blocks = v["blocks"].as_array().cloned().unwrap_or_default();
    let title = |id: &str| {
        blocks
            .iter()
            .find(|b| s(b, "/id") == id)
            .map(|b| s(b, "/title"))
            .unwrap_or_else(|| id.to_string())
    };
    for day in v["days"].as_array().into_iter().flatten() {
        let d = chrono::NaiveDate::parse_from_str(&s(day, "/date"), "%Y-%m-%d")
            .map(|d| d.format("%a %d %b").to_string())
            .unwrap_or_default();
        println!("{d}");
        for b in day["blocks"].as_array().into_iter().flatten() {
            let src = match s(b, "/source/kind").as_str() {
                "fixed" => format!("[{}]", s(b, "/source/id")),
                "activity" => format!("*{}", oshi_i18n::t("cli-week-activity")),
                _ => format!("·{}", s(b, "/source/from")),
            };
            let avail = b["availability"].as_f64().unwrap_or(0.0);
            println!(
                "  {}–{}  {:<5} {:<20} {}",
                local_hm(b, "/start", tz),
                local_hm(b, "/end", tz),
                "▮".repeat((avail * 5.0).round() as usize),
                src,
                s(b, "/label")
            );
        }
        for r in day["week"].as_array().into_iter().flatten() {
            let t = title(&s(r, "/id"));
            if r["skipped"].as_bool() == Some(true) {
                println!("  {}", oshi_i18n::ta("cli-week-skipped", &[("title", &t)]));
            } else if r["holiday"].as_bool() == Some(true) {
                println!("  {}", oshi_i18n::ta("cli-week-holiday", &[("title", &t)]));
            }
            for o in r["lost_to"].as_array().into_iter().flatten() {
                let other = title(o.as_str().unwrap_or_default());
                println!(
                    "  {}",
                    oshi_i18n::ta("cli-week-lost", &[("title", &t), ("other", &other)])
                );
            }
        }
        println!();
    }
    Ok(())
}

pub async fn life(api: &Api, c: LifeCmd) -> anyhow::Result<()> {
    match c {
        LifeCmd::Activity(c) => return activity(api, c).await,
        LifeCmd::Events { date } => return events(api, date).await,
        LifeCmd::Event(c) => return event(api, c).await,
        LifeCmd::Block(c) => return block(api, c).await,
        LifeCmd::Week { date, days } => return week(api, date, days).await,
        LifeCmd::Activities { date } => {
            let p: Value = api.get("/v1/character/profile").await?;
            let tz: chrono_tz::Tz = s(&p, "/timezone").parse().unwrap_or(chrono_tz::UTC);
            match date {
                Some(d) => {
                    let v: Value = api
                        .get(&format!("/v1/activities/history?date={}", urlencode(&d)))
                        .await?;
                    let entries = v["entries"].as_array().cloned().unwrap_or_default();
                    if entries.is_empty() {
                        println!("{}", oshi_i18n::t("cli-activities-none"));
                    }
                    for e in entries {
                        match e.get("activity").filter(|a| a.is_object()) {
                            Some(a) => print_activity(a, tz),
                            None => println!(
                                "            {}–{}  {:<9} {}",
                                local_hm(&e, "/start", tz),
                                local_hm(&e, "/end", tz),
                                "",
                                s(&e, "/label")
                            ),
                        }
                    }
                }
                None => {
                    let v: Value = api.get("/v1/activities").await?;
                    let list = v["activities"].as_array().cloned().unwrap_or_default();
                    let open: Vec<&Value> = list
                        .iter()
                        .filter(|a| matches!(s(a, "/status").as_str(), "planned" | "running"))
                        .collect();
                    if open.is_empty() {
                        println!("{}", oshi_i18n::t("cli-activities-none"));
                    }
                    for a in open {
                        print_activity(a, tz);
                    }
                }
            }
        }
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
                println!(
                    "{:<10} {:<7}  {}  {}",
                    s(p, "/platform"),
                    online(p),
                    s(p, "/activity_label"),
                    oshi_i18n::ta("cli-presence-until", &[("time", &s(p, "/until"))])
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
                    oshi_i18n::t("cli-module-state-held")
                } else if m["module"]["installed"]["enabled"]
                    .as_bool()
                    .unwrap_or(false)
                {
                    oshi_i18n::t("cli-module-state-enabled")
                } else {
                    oshi_i18n::t("cli-module-state-disabled")
                };
                let live = if m["connected"].as_bool().unwrap_or(false) {
                    oshi_i18n::t("cli-module-connected")
                } else {
                    String::new()
                };
                let mut notes: Vec<String> = Vec::new();
                if !held.is_empty() {
                    notes.push(oshi_i18n::ta("cli-module-held", &[("core", &held)]));
                }
                if m["failing"].is_object() {
                    notes.push(oshi_i18n::ta(
                        "cli-module-failing",
                        &[("message", &s(m, "/failing/message"))],
                    ));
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
                    "{:<14} {:<9} {on:<8} {live:<9}  {}",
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
                    format!(
                        "[{}]",
                        oshi_i18n::ta("cli-module-installed-mark", &[("version", &installed)])
                    )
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
                (None, false) => bail!(oshi_i18n::t("cli-module-update-which")),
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
                    oshi_i18n::t("cli-module-up-to-date")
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
            // With OSHI_CORE_DIR (Docker) the launcher runs `<dir>/oshi`, and
            // the image's own binary is read-only: the old core goes there.
            let core = crate::serve::core_dir().map(|d| d.join("oshi"));
            let exe = match &core {
                Some(c) => c.clone(),
                None => std::env::current_exe()?,
            };
            updater.restore(&dir, &exe)?;
            println!(
                "{}",
                oshi_i18n::ta(
                    "cli-update-restored",
                    &[("path", &dir.display().to_string())]
                )
            );
            if let Some(c) = core {
                println!(
                    "{}",
                    oshi_i18n::ta(
                        "cli-update-restored-core",
                        &[("path", &c.display().to_string())]
                    )
                );
            }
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
            let rows = [
                ("cli-path-data", paths.root.clone()),
                ("cli-path-config", paths.config_file()),
                ("cli-path-database", paths.database()),
                ("cli-path-personality", paths.personality()),
                ("cli-path-short-memory", paths.short_memory()),
                ("cli-path-profiles", paths.user_profiles_dir()),
                ("cli-path-stances", paths.stances_file()),
                ("cli-path-prompts", paths.prompts_dir()),
                ("cli-path-modules", paths.modules_dir()),
                ("cli-path-backups", paths.backups_dir()),
                ("cli-path-logs", paths.logs_dir()),
            ];
            for (key, path) in rows {
                println!("{:<12} {}", oshi_i18n::t(key), path.display());
            }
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
