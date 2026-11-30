//! Rendering JavaScript-heavy pages in a headless Chrome over the Chrome
//! DevTools Protocol (e.g. the `chromedp/headless-shell` image on :9222).
//!
//! Each render gets a fresh browser context that is thrown away after.
//! Every request the page makes passes the same SSRF check as a direct
//! fetch (`Fetch.requestPaused`); images, media and fonts are not loaded.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use url::Url;

use crate::ssrf::{self, Policy};

/// Time given to scripts after the load event.
const SETTLE: Duration = Duration::from_millis(1200);

#[derive(Debug, Clone)]
pub struct Rendered {
    pub url: Url,
    pub title: String,
    pub html: String,
}

#[derive(Debug)]
pub enum RenderError {
    Endpoint(String),
    Protocol(String),
    Navigate(String),
    Refused(ssrf::Refusal),
    Timeout,
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenderError::Endpoint(e) => write!(f, "render endpoint: {e}"),
            RenderError::Protocol(e) => write!(f, "devtools: {e}"),
            RenderError::Navigate(e) => write!(f, "navigation failed: {e}"),
            RenderError::Refused(r) => write!(f, "refused: {r}"),
            RenderError::Timeout => write!(f, "timed out"),
        }
    }
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The browser WebSocket of a DevTools endpoint. Chrome only answers
/// requests whose Host is an IP or `localhost`, so that is what is sent,
/// and the address from `render_url` is used to connect.
async fn browser_ws_url(
    http: &reqwest::Client,
    endpoint: &Url,
) -> Result<(Url, String), RenderError> {
    let version = endpoint
        .join("/json/version")
        .map_err(|e| RenderError::Endpoint(e.to_string()))?;
    let v: Value = http
        .get(version)
        .header("Host", "localhost")
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|e| RenderError::Endpoint(e.to_string()))?
        .json()
        .await
        .map_err(|e| RenderError::Endpoint(e.to_string()))?;
    let ws = v
        .get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .ok_or_else(|| RenderError::Endpoint("no webSocketDebuggerUrl".into()))?;
    let path = Url::parse(ws)
        .map_err(|e| RenderError::Endpoint(e.to_string()))?
        .path()
        .to_string();
    let mut url = endpoint.clone();
    let scheme = if endpoint.scheme() == "https" {
        "wss"
    } else {
        "ws"
    };
    url.set_scheme(scheme)
        .map_err(|_| RenderError::Endpoint("bad render_url".into()))?;
    url.set_path(&path);
    url.set_query(None);
    let agent = v
        .get("User-Agent")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok((url, agent))
}

struct Cdp {
    ws: Ws,
    next: u64,
    session: Option<String>,
    policy: Policy,
    /// Host check results, so a page with 100 requests to one CDN costs one lookup.
    hosts: HashMap<String, bool>,
    loaded: bool,
}

impl Cdp {
    async fn send(
        &mut self,
        method: &str,
        params: Value,
        in_session: bool,
    ) -> Result<u64, RenderError> {
        self.next += 1;
        let mut msg = json!({ "id": self.next, "method": method, "params": params });
        if in_session && let Some(s) = &self.session {
            msg["sessionId"] = json!(s);
        }
        self.ws
            .send(Message::Text(msg.to_string().into()))
            .await
            .map_err(|e| RenderError::Protocol(e.to_string()))?;
        Ok(self.next)
    }

    /// Sends a command and waits for its answer, handling events meanwhile.
    async fn call(
        &mut self,
        method: &str,
        params: Value,
        in_session: bool,
        deadline: Instant,
    ) -> Result<Value, RenderError> {
        let id = self.send(method, params, in_session).await?;
        loop {
            let msg = self.recv(deadline).await?;
            if msg.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(e) = msg.get("error") {
                    return Err(RenderError::Protocol(format!("{method}: {e}")));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            self.event(&msg).await?;
        }
    }

    async fn recv(&mut self, deadline: Instant) -> Result<Value, RenderError> {
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or(RenderError::Timeout)?;
            let next = tokio::time::timeout(left, self.ws.next())
                .await
                .map_err(|_| RenderError::Timeout)?;
            match next {
                Some(Ok(Message::Text(t))) => {
                    return serde_json::from_str(t.as_str())
                        .map_err(|e| RenderError::Protocol(e.to_string()));
                }
                Some(Ok(Message::Close(_))) | None => {
                    return Err(RenderError::Protocol("connection closed".into()));
                }
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(RenderError::Protocol(e.to_string())),
            }
        }
    }

    /// Reads events until `until`, without failing on the deadline.
    async fn pump(&mut self, until: Instant, stop_on_load: bool) -> Result<(), RenderError> {
        while !(stop_on_load && self.loaded) {
            match self.recv(until).await {
                Ok(msg) => self.event(&msg).await?,
                Err(RenderError::Timeout) => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    async fn event(&mut self, msg: &Value) -> Result<(), RenderError> {
        match msg.get("method").and_then(Value::as_str) {
            Some("Page.loadEventFired") => self.loaded = true,
            Some("Fetch.requestPaused") => {
                let p = &msg["params"];
                let id = p["requestId"].as_str().unwrap_or("").to_string();
                let url = p["request"]["url"].as_str().unwrap_or("");
                let kind = p["resourceType"].as_str().unwrap_or("");
                let allowed =
                    !matches!(kind, "Image" | "Media" | "Font") && self.allowed(url).await;
                if allowed {
                    self.send("Fetch.continueRequest", json!({ "requestId": id }), true)
                        .await?;
                } else {
                    self.send(
                        "Fetch.failRequest",
                        json!({ "requestId": id, "errorReason": "BlockedByClient" }),
                        true,
                    )
                    .await?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn allowed(&mut self, raw: &str) -> bool {
        if raw.starts_with("data:") || raw.starts_with("blob:") {
            return true;
        }
        let Ok(url) = Url::parse(raw) else {
            return false;
        };
        let key = format!(
            "{}://{}:{}",
            url.scheme(),
            url.host_str().unwrap_or(""),
            url.port_or_known_default().unwrap_or(0)
        );
        if let Some(&ok) = self.hosts.get(&key) {
            return ok;
        }
        let ok = ssrf::check_resolved(&url, &self.policy).await.is_ok();
        if !ok {
            tracing::debug!(host = %url.host_str().unwrap_or(""), "render request blocked");
        }
        self.hosts.insert(key, ok);
        ok
    }
}

/// Loads `target` in the headless browser at `endpoint` and returns the
/// rendered HTML, cut to `max_chars`. `target` must have passed the SSRF
/// check already; its final address is checked again here.
pub async fn render(
    http: &reqwest::Client,
    endpoint: &Url,
    target: &Url,
    policy: &Policy,
    timeout: Duration,
    max_chars: usize,
) -> Result<Rendered, RenderError> {
    let deadline = Instant::now() + timeout;
    let (ws_url, agent) = browser_ws_url(http, endpoint).await?;
    let mut req = ws_url
        .as_str()
        .into_client_request()
        .map_err(|e| RenderError::Endpoint(e.to_string()))?;
    req.headers_mut().insert(
        "Host",
        "localhost"
            .parse()
            .map_err(|_| RenderError::Endpoint("bad host header".into()))?,
    );
    let left = deadline
        .checked_duration_since(Instant::now())
        .ok_or(RenderError::Timeout)?;
    let (ws, _) = tokio::time::timeout(left, tokio_tungstenite::connect_async(req))
        .await
        .map_err(|_| RenderError::Timeout)?
        .map_err(|e| RenderError::Endpoint(e.to_string()))?;
    let mut cdp = Cdp {
        ws,
        next: 0,
        session: None,
        policy: policy.clone(),
        hosts: HashMap::new(),
        loaded: false,
    };
    // The context goes away when this connection closes, even on a timeout.
    let ctx = cdp
        .call(
            "Target.createBrowserContext",
            json!({ "disposeOnDetach": true }),
            false,
            deadline,
        )
        .await?;
    let ctx_id = ctx["browserContextId"].as_str().unwrap_or("").to_string();
    let result = render_in(&mut cdp, &ctx_id, target, &agent, deadline, max_chars).await;
    let cleanup = Instant::now() + Duration::from_secs(2);
    let _ = cdp
        .call(
            "Target.disposeBrowserContext",
            json!({ "browserContextId": ctx_id }),
            false,
            cleanup,
        )
        .await;
    let _ = cdp.ws.close(None).await;
    result
}

async fn render_in(
    cdp: &mut Cdp,
    ctx_id: &str,
    target: &Url,
    agent: &str,
    deadline: Instant,
    max_chars: usize,
) -> Result<Rendered, RenderError> {
    let t = cdp
        .call(
            "Target.createTarget",
            json!({ "url": "about:blank", "browserContextId": ctx_id }),
            false,
            deadline,
        )
        .await?;
    let target_id = t["targetId"].as_str().unwrap_or("").to_string();
    let a = cdp
        .call(
            "Target.attachToTarget",
            json!({ "targetId": target_id, "flatten": true }),
            false,
            deadline,
        )
        .await?;
    cdp.session = a["sessionId"].as_str().map(str::to_string);
    if cdp.session.is_none() {
        return Err(RenderError::Protocol("no session".into()));
    }
    let ua = if agent.is_empty() {
        crate::fetch::user_agent()
    } else {
        format!("{agent} OshiBrowser/{}", env!("CARGO_PKG_VERSION"))
    };
    cdp.call(
        "Emulation.setUserAgentOverride",
        json!({ "userAgent": ua }),
        true,
        deadline,
    )
    .await?;
    cdp.call(
        "Fetch.enable",
        json!({ "patterns": [{ "urlPattern": "*", "requestStage": "Request" }] }),
        true,
        deadline,
    )
    .await?;
    cdp.call("Page.enable", json!({}), true, deadline).await?;
    let nav = cdp
        .call(
            "Page.navigate",
            json!({ "url": target.as_str() }),
            true,
            deadline,
        )
        .await?;
    if let Some(e) = nav
        .get("errorText")
        .and_then(Value::as_str)
        .filter(|e| !e.is_empty())
    {
        return Err(RenderError::Navigate(e.to_string()));
    }
    // Wait for the load event, then give scripts a moment. Leave two
    // seconds for reading the page.
    let read_by = deadline
        .checked_sub(Duration::from_secs(2))
        .unwrap_or(deadline);
    cdp.pump(read_by, true).await?;
    let settle_until = (Instant::now() + SETTLE).min(read_by);
    cdp.pump(settle_until, false).await?;
    let js = format!(
        "(() => {{ const h = document.documentElement ? document.documentElement.outerHTML : ''; \
         return {{ url: location.href, title: document.title || '', html: h.length > {max_chars} ? h.slice(0, {max_chars}) : h }}; }})()"
    );
    let r = cdp
        .call(
            "Runtime.evaluate",
            json!({ "expression": js, "returnByValue": true }),
            true,
            deadline,
        )
        .await?;
    let v = &r["result"]["value"];
    let url = v["url"]
        .as_str()
        .and_then(|u| Url::parse(u).ok())
        .unwrap_or_else(|| target.clone());
    if url.as_str() != target.as_str() && url.scheme() != "about" {
        ssrf::check_resolved(&url, &cdp.policy)
            .await
            .map_err(RenderError::Refused)?;
    }
    Ok(Rendered {
        url,
        title: v["title"].as_str().unwrap_or("").to_string(),
        html: v["html"].as_str().unwrap_or("").to_string(),
    })
}
