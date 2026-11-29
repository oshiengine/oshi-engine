//! `oshi init`: creates a working instance in one step.

use anyhow::{Context, bail};
use clap::Args;
use oshi_core::config::{EmbeddingRoute, EngineConfig, ModelRoute, ProviderConfig};
use oshi_core::ids::UserId;
use oshi_core::paths::{DataPaths, write_atomic};
use oshi_core::platform::Platform;
use oshi_core::scope::AccessLevel;
use oshi_core::user::{Identity, User, UserRole};
use oshi_store::{Db, users};

const PERSONALITY_TEMPLATE: &str = include_str!("../../../assets/character/personality.example.md");

/// External id of the owner in terminal chats.
pub const TERMINAL_OWNER: &str = "owner";

#[derive(Args)]
pub struct InitArgs {
    /// Her name
    #[arg(long, default_value = "Oshi")]
    name: String,
    /// Her time zone (IANA, e.g. Europe/Rome). Defaults to this machine's zone.
    #[arg(long)]
    timezone: Option<String>,
    /// Your name, for the owner account
    #[arg(long, default_value = "Owner")]
    owner: String,
    /// OpenAI-compatible base URL (llama.cpp, Ollama, vLLM, LM Studio, OpenRouter...)
    #[arg(long, default_value = "http://127.0.0.1:8080/v1")]
    llm_url: String,
    /// Chat model name as the server knows it
    #[arg(long, default_value = "default")]
    model: String,
    /// Environment variable with the provider API key, if it needs one
    #[arg(long)]
    api_key_env: Option<String>,
    /// Embedding model for long memory (leave empty to use keyword recall)
    #[arg(long)]
    embedding_model: Option<String>,
    /// Address the API listens on
    #[arg(long, default_value = "127.0.0.1:7420")]
    bind: String,
    /// Overwrite an existing config
    #[arg(long)]
    force: bool,
}

fn local_timezone() -> String {
    if let Ok(tz) = std::env::var("TZ")
        && tz.parse::<chrono_tz::Tz>().is_ok()
    {
        return tz;
    }
    if let Ok(s) = std::fs::read_to_string("/etc/timezone")
        && s.trim().parse::<chrono_tz::Tz>().is_ok()
    {
        return s.trim().to_string();
    }
    if let Ok(link) = std::fs::read_link("/etc/localtime") {
        let s = link.to_string_lossy();
        if let Some(idx) = s.find("zoneinfo/") {
            let name = &s[idx + "zoneinfo/".len()..];
            if name.parse::<chrono_tz::Tz>().is_ok() {
                return name.to_string();
            }
        }
    }
    "UTC".into()
}

pub fn run(paths: &DataPaths, a: InitArgs) -> anyhow::Result<()> {
    let root = paths.root.display().to_string();
    if paths.config_file().exists() && !a.force {
        bail!(oshi_i18n::ta("cli-init-exists", &[("path", &root)]));
    }
    paths.ensure().context("create data directory")?;

    let mut cfg = EngineConfig::default();
    cfg.server.bind = a.bind;
    cfg.character.name = a.name.clone();
    cfg.character.timezone = a.timezone.unwrap_or_else(local_timezone);
    cfg.llm.providers.insert(
        "local".into(),
        ProviderConfig {
            base_url: a.llm_url,
            api_key_env: a.api_key_env,
            ..Default::default()
        },
    );
    cfg.llm.chat = ModelRoute {
        provider: "local".into(),
        model: a.model,
        ..Default::default()
    };
    cfg.llm.embedding =
        a.embedding_model
            .filter(|m| !m.trim().is_empty())
            .map(|m| EmbeddingRoute {
                provider: "local".into(),
                model: m,
                dimensions: None,
            });
    cfg.validate()?;
    write_atomic(&paths.config_file(), cfg.to_toml()?.as_bytes())?;

    if !paths.personality().exists() {
        write_atomic(&paths.personality(), PERSONALITY_TEMPLATE.as_bytes())?;
    }

    // Owner user, terminal identity and owner key.
    let db = Db::open(&paths.database())?;
    let now = chrono::Utc::now();
    let owner_name = a.owner;
    let token = db.call_blocking(|c| {
        let owner = match users::owner(c)? {
            Some(o) => o,
            None => {
                let u = User {
                    id: UserId::new(),
                    display_name: owner_name.clone(),
                    role: UserRole::Owner,
                    locale: cfg.locale.default.clone(),
                    timezone: Some(cfg.character.timezone.clone()),
                    enabled: true,
                    created_at: now,
                    features: Default::default(),
                };
                users::create(c, &u)?;
                u
            }
        };
        users::link_identity(
            c,
            &Identity {
                platform: Platform::new(Platform::TERMINAL),
                external_id: TERMINAL_OWNER.into(),
                user_id: owner.id,
                display_name: Some(owner.display_name.clone()),
                username: None,
            },
        )?;
        let mut req = oshi_auth::NewKey::new("cli", AccessLevel::Owner);
        req.user_id = Some(owner.id);
        Ok(oshi_auth::issue(c, req, now)?.token)
    })?;
    write_atomic(&paths.cli_key(), token.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(paths.cli_key(), std::fs::Permissions::from_mode(0o600));
        let _ =
            std::fs::set_permissions(paths.config_file(), std::fs::Permissions::from_mode(0o600));
    }

    println!("{}", oshi_i18n::ta("cli-init-done", &[("path", &root)]));
    println!(
        "{}",
        oshi_i18n::ta(
            "cli-init-owner-key",
            &[("path", &paths.cli_key().display().to_string())]
        )
    );
    println!("  {token}");
    println!(
        "{}",
        oshi_i18n::ta(
            "cli-init-next",
            &[("personality", &paths.personality().display().to_string())]
        )
    );
    Ok(())
}
