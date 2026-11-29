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
use axum::extract::{Request, State};
use axum::handler::Handler;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use oshi_modules::ModuleManager;
use oshi_runtime::Engine;
use oshi_update::Updater;
use tower::ServiceExt;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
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

/// `<data>/ui` at `/ui` while `server.serve_ui` is on and a UI is installed.
async fn ui(State(s): State<ApiState>, req: Request) -> Response {
    let dir = s.engine.paths().ui_dir();
    let index = dir.join("index.html");
    if !s.engine.server_config().serve_ui || !index.exists() {
        return StatusCode::NOT_FOUND.into_response();
    }
    match ServeDir::new(&dir)
        .fallback(ServeFile::new(index))
        .oneshot(req)
        .await
    {
        Ok(r) => r.into_response(),
        Err(never) => match never {},
    }
}

pub fn router(state: ApiState) -> Router {
    routes::all()
        .with_state(state.clone())
        .nest_service("/ui", ui.with_state(state.clone()))
        .layer(cors(state.engine.clone()))
        .layer(TraceLayer::new_for_http())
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
