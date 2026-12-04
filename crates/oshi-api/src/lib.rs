//! HTTP and WebSocket API. Everything outside the engine process (modules,
//! the CLI, the settings UI, custom clients) talks to the engine here.
//! See `docs/api.md` for the route list.

mod auth;
mod error;
mod routes;
mod ui;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::http::{HeaderMap, HeaderValue, Request, Uri, header};
use oshi_auth::limit::RateLimiter;
use oshi_modules::ModuleManager;
use oshi_runtime::Engine;
use oshi_update::Updater;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;

pub use auth::{Auth, AuthCache, ClientIp};
pub use error::{ApiError, ApiResult};
pub use routes::auth::prepare_setup;
pub use routes::updates::apply_inner as apply_update;

#[derive(Clone)]
pub struct ApiState {
    pub engine: Engine,
    pub modules: Arc<ModuleManager>,
    pub updater: Arc<Updater>,
    pub auth_cache: Arc<AuthCache>,
    /// Open event streams per module, to notice disconnects.
    pub(crate) module_streams: Arc<Mutex<HashMap<String, usize>>>,
    /// Set by `POST /v1/updates/apply`; the CLI exits with the restart code.
    pub restart: Arc<tokio::sync::Notify>,
    /// Failed logins and setup codes per username and client address.
    pub limiter: Arc<RateLimiter>,
}

impl ApiState {
    pub fn new(engine: Engine, modules: Arc<ModuleManager>, updater: Arc<Updater>) -> Self {
        follow_ui_platforms(&engine, &modules);
        Self {
            engine,
            modules,
            updater,
            auth_cache: Arc::new(AuthCache::default()),
            module_streams: Arc::new(Mutex::new(HashMap::new())),
            restart: Arc::new(tokio::sync::Notify::new()),
            limiter: Arc::new(RateLimiter::new()),
        }
    }
}

/// Tells the engine which platforms enabled UI-only modules serve, now
/// and after every module change. Their browser clients post as users.
fn follow_ui_platforms(engine: &Engine, modules: &Arc<ModuleManager>) {
    sync_ui_platforms(engine, modules);
    sync_module_secrets(engine, modules);
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let mut rx = modules.subscribe_changes();
    let (engine, modules) = (engine.clone(), Arc::downgrade(modules));
    rt.spawn(async move {
        while rx.changed().await.is_ok() {
            let Some(m) = modules.upgrade() else { break };
            sync_ui_platforms(&engine, &m);
            sync_module_secrets(&engine, &m);
        }
    });
}

/// Module secrets (bot tokens, API keys) the debug log masks wherever
/// they show up.
pub(crate) fn sync_module_secrets(engine: &Engine, modules: &ModuleManager) {
    engine.set_debug_secrets("modules", modules.secret_values());
}

/// Platforms of UI-only modules, and what their extensions let clients
/// show: stickers by emoji, and photos when an extension turns on images.
fn sync_ui_platforms(engine: &Engine, modules: &ModuleManager) {
    let list = modules.ui_platforms();
    let mut all = HashMap::new();
    for (module, platforms) in &list {
        let exts = modules.extensions_of(module);
        let mut caps = Vec::new();
        let stickers: Vec<String> = exts
            .iter()
            .flat_map(|x| x.spec.stickers.iter().map(|s| s.emoji.trim().to_string()))
            .collect();
        if !stickers.is_empty() {
            caps.push(oshi_core::module::capability::STICKERS.to_string());
        }
        if exts
            .iter()
            .any(|x| x.spec.attachments.iter().any(|a| a == "image"))
        {
            caps.push(oshi_core::module::capability::PHOTOS.to_string());
        }
        if exts
            .iter()
            .any(|x| x.spec.attachments.iter().any(|a| a == "audio"))
        {
            caps.push(oshi_core::module::capability::AUDIO_IN.to_string());
        }
        for p in platforms {
            all.insert(p.clone(), (caps.clone(), stickers.clone()));
        }
    }
    engine.set_client_caps(all);
    engine.set_ui_platforms(list);
}

/// Whether a browser origin may call the API under the current config:
/// one of the UI domains (`public_url`, `chat_url`, `novel_url`,
/// `settings_url`) or an entry of `server.cors_origins`.
pub fn origin_allowed(engine: &Engine, origin: &str) -> bool {
    let allowed = engine.server_config().allowed_origins();
    allowed.iter().any(|a| a == "*")
        || oshi_core::config::origin_of(origin).is_some_and(|o| allowed.contains(&o))
}

/// CORS that reads the config on every request, so saved domains apply at once.
fn cors(engine: Engine) -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(move |origin: &HeaderValue, _| {
            origin.to_str().is_ok_and(|o| origin_allowed(&engine, o))
        }))
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
        .allow_methods(tower_http::cors::Any)
}

/// Headers for stored files served on the engine's origin: no sniffing,
/// and a sandbox so a file opened directly cannot run script here.
pub(crate) fn file_headers(h: &mut HeaderMap) {
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'; style-src 'unsafe-inline'"),
    );
}

/// The request path for logs, without the query and without the secret
/// part of signed and feed URLs.
fn log_path(uri: &Uri) -> String {
    let path = uri.path();
    for prefix in [
        "/v1/calendar/her/",
        "/v1/novel/background/",
        "/v1/live2d/files/",
        "/v1/avatars/files/",
    ] {
        if path.starts_with(prefix) {
            return format!("{prefix}…");
        }
    }
    path.to_string()
}

/// The API, with the UI parts of enabled modules for every other path.
pub fn router(state: ApiState) -> Router {
    let trace = TraceLayer::new_for_http().make_span_with(|req: &Request<_>| {
        tracing::debug_span!("request", method = %req.method(), path = %log_path(req.uri()))
    });
    routes::all()
        .fallback(ui::serve)
        .with_state(state.clone())
        .layer(cors(state.engine.clone()))
        .layer(trace)
}

/// Serves the API until `shutdown` resolves.
pub async fn serve(
    state: ApiState,
    bind: SocketAddr,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> oshi_core::Result<()> {
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|e| oshi_core::Error::unavailable(format!("cannot listen on {bind}: {e}")))?;
    tracing::info!(%bind, "api listening");
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(|e| oshi_core::Error::internal(format!("server: {e}")))
}
