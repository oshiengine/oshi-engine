//! Serves the web UI parts of enabled modules (`[ui]` in the manifest).
//!
//! On the main domain: chat at `/`, novel at `/novel/`, settings at
//! `/settings/`, other parts at `/<module id>/`. A request whose host is
//! the own domain of a part (`server.chat_url`, `novel_url`,
//! `settings_url`) gets only that part, at the root. The API stays at
//! `/v1` everywhere. The config is read on every request, so saved
//! domains and `server.serve_ui` apply at once.
//!
//! Paths that are not files get the part's index.html, so a client-side
//! app can route. Paths with a file extension that do not exist are 404.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use oshi_core::Error;
use oshi_core::config::ServerConfig;
use oshi_modules::UiPart;
use serde_json::{Value, json};
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

use crate::{ApiError, ApiState};

/// Headers passed on to the file service.
const PASS_HEADERS: [HeaderName; 5] = [
    header::IF_NONE_MATCH,
    header::IF_MODIFIED_SINCE,
    header::IF_UNMODIFIED_SINCE,
    header::RANGE,
    header::ACCEPT_ENCODING,
];

/// Host the browser asked for, lowercased, without a default port.
/// `X-Forwarded-Host` first, since some proxies rewrite `Host`.
fn request_host(headers: &HeaderMap, req_uri: &axum::http::Uri) -> Option<String> {
    let raw = headers
        .get("x-forwarded-host")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .or_else(|| headers.get(header::HOST).and_then(|v| v.to_str().ok()))
        .map(str::to_string)
        .or_else(|| req_uri.authority().map(|a| a.to_string()))?;
    let host = raw.trim().to_ascii_lowercase();
    let host = host
        .strip_suffix(":80")
        .or_else(|| host.strip_suffix(":443"))
        .unwrap_or(&host)
        .to_string();
    let ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c));
    ok.then_some(host)
}

/// The part that owns `host` as its own domain. `None` when no part, or
/// more than one, claims it; the host then works like the main domain.
fn own_domain_part<'a>(
    cfg: &ServerConfig,
    parts: &'a [UiPart],
    host: Option<&str>,
) -> Option<&'a UiPart> {
    let host = host?;
    let mut hits = parts
        .iter()
        .filter(|p| p.standalone && cfg.own_host(&p.part).as_deref() == Some(host));
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}

/// Where a part lives: its own URL, else `public_url` + route, else the route.
pub(crate) fn part_url(cfg: &ServerConfig, p: &UiPart) -> (String, bool) {
    if p.standalone
        && cfg.own_host(&p.part).is_some()
        && let Some(u) = cfg.part_url(&p.part)
    {
        return (format!("{}/", u.trim_end_matches('/')), true);
    }
    let route = if p.route == "/" {
        "/".to_string()
    } else {
        format!("{}/", p.route)
    };
    match cfg.public_base() {
        Some(base) => (format!("{base}{route}"), false),
        None => (route, false),
    }
}

/// `GET /v1/ui`: the UI parts and where each one is, so a part can link
/// to the others. Public.
pub async fn info(State(s): State<ApiState>) -> Json<Value> {
    let cfg = s.engine.server_config();
    let parts: Vec<Value> = if cfg.serve_ui {
        s.modules
            .ui_parts()
            .iter()
            .map(|p| {
                let (url, own) = part_url(&cfg, p);
                json!({
                    "id": p.part,
                    "module": p.module,
                    "route": p.route,
                    "url": url,
                    "standalone": p.standalone,
                    "own_domain": own,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    Json(json!({
        "version": oshi_core::ENGINE_VERSION,
        "serve_ui": cfg.serve_ui,
        "public_url": cfg.public_base(),
        "parts": parts,
        // Chat and novel pages go idle after this long without input.
        "client_idle_minutes": s.engine.config().users.client_idle_minutes.clamp(1, 1440),
    }))
}

/// `GET /v1/ui/{module}/extensions`: enabled extensions of a UI module
/// with their themes, stickers and attachment kinds, file paths turned
/// into URLs. Public, like the part's own files.
pub async fn extensions(State(s): State<ApiState>, Path(module): Path<String>) -> Json<Value> {
    let list: Vec<Value> = s
        .modules
        .extensions_of(&module)
        .iter()
        .map(|x| {
            let base = format!("/v1/ui/{module}/ext/{}", x.module);
            // Paths in the manifest start with the `files` directory.
            let url = |p: &str| {
                let rel = x
                    .spec
                    .files_dir()
                    .and_then(|f| {
                        std::path::Path::new(p.trim())
                            .strip_prefix(f)
                            .ok()
                            .map(|r| r.to_path_buf())
                    })
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                format!("{base}/{rel}")
            };
            json!({
                "module": x.module,
                "version": x.version.to_string(),
                "themes": x.spec.themes.iter().map(|t| json!({
                    "id": t.id,
                    "name": if t.name.trim().is_empty() { t.id.clone() } else { t.name.clone() },
                    "scheme": t.scheme,
                    "css": url(&t.css),
                })).collect::<Vec<_>>(),
                "stickers": x.spec.stickers.iter().map(|st| json!({
                    "emoji": st.emoji.trim(),
                    "url": url(&st.file),
                })).collect::<Vec<_>>(),
                "attachments": x.spec.attachments,
            })
        })
        .collect();
    Json(json!({ "module": module, "extensions": list }))
}

/// `GET /v1/ui/{module}/ext/{ext}/{*path}`: a file from the `files`
/// directory of an enabled extension of `module`. Nothing else in the
/// extension directory is reachable.
pub async fn extension_file(
    State(s): State<ApiState>,
    Path((module, ext, path)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let host = request_host(req.headers(), req.uri());
    let allowed_type = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .is_some_and(|e| EXTENSION_FILE_TYPES.contains(&e.as_str()));
    let dir = s
        .modules
        .extensions_of(&module)
        .into_iter()
        .find(|x| x.module == ext)
        .and_then(|x| x.files)
        .filter(|_| allowed_type);
    let Some(dir) = dir else {
        return finish(
            plain(StatusCode::NOT_FOUND, "engine-ui-missing"),
            host.as_deref(),
            false,
        );
    };
    let resp = match ServeDir::new(dir)
        .oneshot(file_request(
            req.method(),
            req.headers(),
            &format!("/{path}"),
        ))
        .await
    {
        Ok(r) => r.map(Body::new),
        Err(never) => match never {},
    };
    let mut resp = finish(resp, host.as_deref(), false);
    crate::file_headers(resp.headers_mut());
    resp
}

/// What theme and sticker extensions may serve: styles, images, fonts.
const EXTENSION_FILE_TYPES: [&str; 12] = [
    "css", "svg", "png", "jpg", "jpeg", "gif", "webp", "avif", "woff", "woff2", "ttf", "otf",
];

/// `wasm` allows WebAssembly to compile (no JS eval): the novel part and
/// the avatar preview in the settings part need it for Cubism Core, which
/// carries its runtime as WebAssembly. `tiles`
/// is the map tile origin the settings part may load images from.
fn csp(host: Option<&str>, wasm: bool, tiles: Option<&str>) -> String {
    let connect = match host {
        Some(h) => format!("'self' ws://{h} wss://{h}"),
        None => "'self'".into(),
    };
    let script = if wasm {
        "'self' 'wasm-unsafe-eval'"
    } else {
        "'self'"
    };
    let img = match tiles {
        Some(t) => format!("'self' data: blob: {t}"),
        None => "'self' data: blob:".into(),
    };
    format!(
        "default-src 'self'; script-src {script}; style-src 'self' 'unsafe-inline'; \
         img-src {img}; media-src 'self' data: blob:; font-src 'self' data:; \
         connect-src {connect}; worker-src 'self' blob:; frame-src 'self'; \
         frame-ancestors 'self'; base-uri 'self'; form-action 'self'; object-src 'none'"
    )
}

/// Security and cache headers on every UI response.
fn finish(resp: Response, host: Option<&str>, immutable: bool) -> Response {
    finish_with(resp, host, immutable, false, None)
}

/// Like [`finish`], for a page of `part`. The settings part may show map
/// tiles from `tiles`.
fn finish_part(
    resp: Response,
    host: Option<&str>,
    immutable: bool,
    part: &str,
    tiles: Option<&str>,
) -> Response {
    let tiles = tiles.filter(|_| part == "settings");
    let wasm = part == "novel" || part == "settings";
    finish_with(resp, host, immutable, wasm, tiles)
}

fn finish_with(
    mut resp: Response,
    host: Option<&str>,
    immutable: bool,
    wasm: bool,
    tiles: Option<&str>,
) -> Response {
    let ok = resp.status().is_success();
    let h = resp.headers_mut();
    let set = |h: &mut HeaderMap, k: HeaderName, v: &str| {
        if let Ok(v) = HeaderValue::from_str(v) {
            h.insert(k, v);
        }
    };
    set(h, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(h, header::REFERRER_POLICY, "same-origin");
    set(h, header::X_FRAME_OPTIONS, "SAMEORIGIN");
    set(h, header::CONTENT_SECURITY_POLICY, &csp(host, wasm, tiles));
    let cache = if immutable && ok {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    set(h, header::CACHE_CONTROL, cache);
    resp
}

fn plain(status: StatusCode, key: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        oshi_i18n::t(key),
    )
        .into_response()
}

/// A path whose last segment has a file extension.
fn looks_like_file(rel: &str) -> bool {
    rel.rsplit('/')
        .next()
        .is_some_and(|last| last.rfind('.').is_some_and(|i| i > 0))
}

fn file_request(method: &Method, headers: &HeaderMap, path: &str) -> Request {
    let mut b = Request::builder().method(method.clone()).uri(path);
    for k in &PASS_HEADERS {
        if let Some(v) = headers.get(k) {
            b = b.header(k, v);
        }
    }
    b.body(Body::empty()).unwrap_or_default()
}

/// Serves `rel` (relative to the part's root) from `part`, falling back to
/// its index.html for paths that are not files. `prefix` is where the
/// part is mounted, for directory redirects.
async fn serve_part(
    part: &UiPart,
    prefix: &str,
    rel: &str,
    method: &Method,
    headers: &HeaderMap,
) -> (Response, bool) {
    let rel = rel.trim_start_matches('/');
    if !part.index.is_file() {
        return (plain(StatusCode::NOT_FOUND, "engine-ui-missing"), false);
    }
    let dir = ServeDir::new(&part.root)
        .append_index_html_on_directories(true)
        .redirect_path_prefix(prefix);
    let resp = match dir
        .oneshot(file_request(method, headers, &format!("/{rel}")))
        .await
    {
        Ok(r) => r.map(Body::new),
        Err(never) => match never {},
    };
    if resp.status() != StatusCode::NOT_FOUND || looks_like_file(rel) {
        return (resp, rel.starts_with("assets/"));
    }
    let index = match ServeFile::new(&part.index)
        .oneshot(file_request(method, headers, "/"))
        .await
    {
        Ok(r) => r.map(Body::new),
        Err(never) => match never {},
    };
    (index, false)
}

fn with_query(path: &str, req: &Request) -> String {
    match req.uri().query() {
        Some(q) => format!("{path}?{q}"),
        None => path.to_string(),
    }
}

/// Router fallback: everything that is not an API route.
pub async fn serve(State(s): State<ApiState>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    if path == "/v1" || path.starts_with("/v1/") {
        return ApiError(Error::not_found(format!("no API route {path}"))).into_response();
    }
    let host = request_host(req.headers(), req.uri());
    let host = host.as_deref();
    let cfg = s.engine.server_config();
    if !cfg.serve_ui {
        return finish(plain(StatusCode::NOT_FOUND, "engine-ui-off"), host, false);
    }
    let method = req.method().clone();
    if method != Method::GET && method != Method::HEAD {
        return finish(StatusCode::METHOD_NOT_ALLOWED.into_response(), host, false);
    }
    let headers = req.headers().clone();
    let parts = s.modules.ui_parts();
    let tiles = s.engine.config().travel.tiles_origin();
    let tiles = tiles.as_deref();

    // A part on its own domain is served alone, at the root.
    if let Some(p) = own_domain_part(&cfg, &parts, host) {
        let (resp, immutable) = serve_part(p, "", &path, &method, &headers).await;
        return finish_part(resp, host, immutable, &p.part, tiles);
    }

    // Old bookmarks of the settings UI.
    if path == "/ui" || path.starts_with("/ui/") {
        return finish(
            Redirect::temporary("/settings/").into_response(),
            host,
            false,
        );
    }
    for p in parts.iter().filter(|p| p.route != "/") {
        if path == p.route {
            // Relative asset paths need the trailing slash.
            let to = with_query(&format!("{}/", p.route), &req);
            return finish(Redirect::temporary(&to).into_response(), host, false);
        }
        if let Some(rest) = path.strip_prefix(&format!("{}/", p.route)) {
            let (resp, immutable) = serve_part(p, &p.route, rest, &method, &headers).await;
            return finish_part(resp, host, immutable, &p.part, tiles);
        }
    }
    if let Some(chat) = parts.iter().find(|p| p.route == "/") {
        let (resp, immutable) = serve_part(chat, "", &path, &method, &headers).await;
        return finish_part(resp, host, immutable, &chat.part, tiles);
    }
    if path == "/" {
        let target = parts
            .iter()
            .find(|p| p.part == "settings")
            .or_else(|| parts.first());
        return match target {
            Some(p) => finish(
                Redirect::temporary(&format!("{}/", p.route)).into_response(),
                host,
                false,
            ),
            None => finish(plain(StatusCode::OK, "engine-ui-none"), host, false),
        };
    }
    finish(
        plain(StatusCode::NOT_FOUND, "engine-ui-not-found"),
        host,
        false,
    )
}
