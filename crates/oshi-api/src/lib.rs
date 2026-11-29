//! HTTP and WebSocket API. Everything outside the engine process (modules,
//! the CLI, the settings UI, custom clients) talks to the engine here.
//! See `docs/api.md` for the route list.

mod auth;
mod error;
mod routes;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use oshi_modules::ModuleManager;
use oshi_runtime::Engine;
use oshi_update::Updater;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;

pub use auth::{Auth, AuthCache};
pub use error::{ApiError, ApiResult};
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
}

impl ApiState {
    pub fn new(engine: Engine, modules: Arc<ModuleManager>, updater: Arc<Updater>) -> Self {
        Self {
            engine,
            modules,
            updater,
            auth_cache: Arc::new(AuthCache::default()),
            module_streams: Arc::new(Mutex::new(HashMap::new())),
            restart: Arc::new(tokio::sync::Notify::new()),
        }
    }
}

pub fn router(state: ApiState) -> Router {
    let cfg = state.engine.config();
    let cors = if cfg.server.cors_origins.is_empty() {
        CorsLayer::new()
    } else {
        let origins: Vec<axum::http::HeaderValue> = cfg
            .server
            .cors_origins
            .iter()
            .filter_map(|o| o.parse().ok())
            .collect();
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(origins))
            .allow_headers([
                axum::http::header::AUTHORIZATION,
                axum::http::header::CONTENT_TYPE,
            ])
            .allow_methods(tower_http::cors::Any)
    };
    let mut app = routes::all().with_state(state.clone());
    if cfg.server.serve_ui {
        let dir = state.engine.paths().ui_dir();
        if dir.join("index.html").exists() {
            let serve = tower_http::services::ServeDir::new(&dir)
                .fallback(tower_http::services::ServeFile::new(dir.join("index.html")));
            app = app.nest_service("/ui", serve);
        }
    }
    app.layer(cors).layer(TraceLayer::new_for_http())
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
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(|e| oshi_core::Error::internal(format!("server: {e}")))
}
