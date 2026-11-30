//! `oshi init`: creates a working instance in one step.

use anyhow::{Context, bail};
use clap::Args;
use oshi_core::config::{EmbeddingRoute, EngineConfig, ModelRoute, ProviderConfig};
use oshi_core::paths::{DataPaths, write_atomic};
use oshi_core::platform::Platform;
use oshi_core::scope::AccessLevel;
use oshi_core::user::Identity;
use oshi_store::{Db, logins, users};

const PERSONALITY_TEMPLATE: &str = include_str!("../../../assets/character/personality.example.md");

/// External id of the owner in terminal chats.
pub const TERMINAL_OWNER: &str = "owner";

/// The test login of the settings UI.
pub const TEST_LOGIN: (&str, &str) = ("admin", "admin");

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
    /// Create the test login admin / admin (owner) for the settings UI
    #[arg(long)]
    test_login: bool,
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

/// Personality template, default scenes, the owner user with the terminal
/// identity, and the owner key in `cli.key`.
fn seed(paths: &DataPaths, cfg: &EngineConfig, owner_name: &str) -> anyhow::Result<(Db, String)> {
    if !paths.personality().exists() {
        write_atomic(&paths.personality(), PERSONALITY_TEMPLATE.as_bytes())?;
    }
    // Her room, a café and a park, so novel mode works out of the box.
    oshi_runtime::scenes::seed_defaults(paths)?;

    let db = Db::open(&paths.database())?;
    let now = chrono::Utc::now();
    let token = db.call_blocking(|c| {
        let owner = users::ensure_owner(
            c,
            owner_name,
            &cfg.locale.default,
            Some(cfg.character.timezone.clone()),
            now,
        )?;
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
    Ok((db, token))
}

/// First start without `oshi init` (Docker sets `OSHI_AUTO_INIT=1`): a
/// small `oshi.toml`, everything else from env and defaults. The owner
/// signs in to the settings UI with the setup code from the log.
pub fn auto(paths: &DataPaths) -> anyhow::Result<bool> {
    if paths.config_file().exists() {
        return Ok(false);
    }
    paths.ensure().context("create data directory")?;
    let layers = oshi_core::env::LayeredConfig::load(paths)?;
    let cfg = layers.effective().clone();
    let tz = if layers.env().is_locked("character.timezone") {
        None
    } else {
        Some(local_timezone())
    };
    let mut text = String::from(
        "# Created on first start. Settings saved in the UI are written here;\n\
         # values set in the environment win over this file.\n",
    );
    if let Some(tz) = &tz {
        text.push_str(&format!("\n[character]\ntimezone = \"{tz}\"\n"));
    }
    write_atomic(&paths.config_file(), text.as_bytes())?;
    let mut cfg = cfg;
    if let Some(tz) = tz {
        cfg.character.timezone = tz;
    }
    seed(paths, &cfg, "Owner")?;
    eprintln!(
        "{}",
        oshi_i18n::ta(
            "cli-init-auto",
            &[("path", &paths.root.display().to_string())]
        )
    );
    Ok(true)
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

    let (db, token) = seed(paths, &cfg, &a.owner)?;
    let now = chrono::Utc::now();
    // A web UI login: the test login, or a setup code for the first visit.
    let (user, password) = TEST_LOGIN;
    let test_login = if a.test_login {
        let hash = oshi_auth::login::hash_password(password)?;
        db.call_blocking(|c| {
            if logins::by_username(c, user)?.is_some() {
                return Ok(false);
            }
            oshi_auth::login::create(c, user, hash, AccessLevel::Owner, None, now)?;
            Ok(true)
        })?;
        true
    } else {
        false
    };
    let setup_code = db.call_blocking(|c| oshi_auth::setup::ensure(c, &paths.setup_code()))?;

    println!("{}", oshi_i18n::ta("cli-init-done", &[("path", &root)]));
    println!(
        "{}",
        oshi_i18n::ta(
            "cli-init-owner-key",
            &[("path", &paths.cli_key().display().to_string())]
        )
    );
    println!("  {token}");
    if test_login {
        println!(
            "{}",
            oshi_i18n::ta(
                "cli-init-test-login",
                &[("username", user), ("password", password)]
            )
        );
    }
    if let Some(code) = &setup_code {
        println!(
            "{}",
            oshi_i18n::ta("cli-init-setup-code", &[("code", code)])
        );
    }
    println!(
        "{}",
        oshi_i18n::ta(
            "cli-init-next",
            &[("personality", &paths.personality().display().to_string())]
        )
    );
    println!(
        "{}",
        oshi_i18n::ta(
            "cli-init-settings-ui",
            &[("url", &format!("http://{}/settings/", cfg.server.bind))]
        )
    );
    Ok(())
}
