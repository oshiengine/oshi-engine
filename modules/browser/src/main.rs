//! Browser module process: says hello with `web_search` and `read_page`,
//! answers `tool_invoke` events and reloads its settings when they change.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use oshi_browser::settings::Settings;
use oshi_browser::{Browser, tools};
use oshi_core::event::{EngineEvent, EventEnvelope};
use oshi_core::module::env;
use oshi_core::time::{Clock, SystemClock};
use oshi_core::tool::ToolResult;
use oshi_module_sdk::{ModuleClient, ModuleHello};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let client = ModuleClient::from_env().context("this program is started by `oshi serve`")?;
    let data = std::env::var_os(env::DATA_DIR).map(PathBuf::from);
    if data.is_none() {
        tracing::warn!(
            "{} is not set; rate limits are kept in memory only",
            env::DATA_DIR
        );
    }
    let settings = wait_for_settings(&client).await;
    log_settings(&settings);
    let browser = Arc::new(Browser::new(settings, data)?);
    let hello = ModuleHello {
        module_id: client.module_id().to_string(),
        version: env!("CARGO_PKG_VERSION").into(),
        platforms: Vec::new(),
        tools: tools::specs(),
        features: vec![(tools::FEATURE.to_string(), false)],
        capabilities: Vec::new(),
        stickers: Vec::new(),
        link_url: None,
    };
    let c = client.clone();
    client
        .run(hello, move |env| {
            let browser = browser.clone();
            let client = c.clone();
            async move { on_event(browser, client, env) }
        })
        .await;
    Ok(())
}

async fn wait_for_settings(client: &ModuleClient) -> Settings {
    let mut delay = Duration::from_secs(1);
    loop {
        match client.settings::<Settings>().await {
            Ok(s) => return s,
            Err(e) => tracing::warn!(error = %e, "waiting for settings"),
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(30));
    }
}

fn log_settings(s: &Settings) {
    tracing::info!(
        backend = ?s.search_backend,
        render = !s.render_url.trim().is_empty(),
        per_hour = s.per_user_per_hour,
        per_day = s.per_user_per_day,
        global_per_minute = s.global_per_minute,
        "browser settings"
    );
}

/// The event loop must not wait for a page to load, so every call runs
/// in its own task.
fn on_event(browser: Arc<Browser>, client: ModuleClient, env: EventEnvelope) {
    match env.event {
        EngineEvent::ToolInvoke {
            call_id,
            module_id,
            tool,
            arguments,
            user_id,
            ..
        } if module_id == client.module_id() => {
            tokio::spawn(async move {
                let user = user_id.map(|u| u.to_string());
                let out = browser
                    .invoke(&tool, &arguments, user.as_deref(), SystemClock.now())
                    .await;
                let result = ToolResult {
                    call_id,
                    ok: out.ok,
                    content: out.content,
                };
                if let Err(e) = client.tool_result(&result).await {
                    tracing::warn!(tool = %tool, error = %e, "could not hand back a tool result");
                }
            });
        }
        EngineEvent::ModuleSettingsChanged { module_id } if module_id == client.module_id() => {
            tokio::spawn(async move {
                match client.settings::<Settings>().await {
                    Ok(s) => {
                        log_settings(&s);
                        if let Err(e) = browser.apply(s) {
                            tracing::warn!(error = %e, "could not apply new settings");
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "could not reload settings"),
                }
            });
        }
        _ => {}
    }
}
