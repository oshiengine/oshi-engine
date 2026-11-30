//! HTTP for calendar sources. A source added by a person may only reach
//! public addresses: the check runs on IP literals, on every redirect and
//! inside the DNS resolver, so a name cannot pass the check and then
//! connect somewhere private. Sources added by an admin may opt out.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::Method;
use url::{Host, Url};

/// Largest response read, so a huge or endless body cannot fill memory.
pub const MAX_BODY: usize = 16 << 20;
const MAX_REDIRECTS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// The address is not allowed.
    Refused(String),
    /// The server wants other credentials.
    Auth,
    Status(u16),
    Network(String),
    TooLarge,
    BadUrl(String),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::Refused(a) => write!(f, "{a} is a private or local address"),
            FetchError::Auth => f.write_str("the server refused the username or password"),
            FetchError::Status(s) => write!(f, "the server answered HTTP {s}"),
            FetchError::Network(e) => write!(f, "could not reach the server: {e}"),
            FetchError::TooLarge => write!(f, "the calendar is larger than {} MB", MAX_BODY >> 20),
            FetchError::BadUrl(u) => write!(f, "`{u}` is not an http(s) or webcal address"),
        }
    }
}

impl std::error::Error for FetchError {}

/// `webcal://` and `webcals://` are how calendar links open apps; they are
/// plain https.
pub fn parse_url(input: &str) -> Result<Url, FetchError> {
    let t = input.trim();
    let fixed = if let Some(r) = t
        .strip_prefix("webcals://")
        .or_else(|| t.strip_prefix("webcal://"))
    {
        format!("https://{r}")
    } else {
        t.to_string()
    };
    let url = Url::parse(&fixed).map_err(|_| FetchError::BadUrl(t.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(FetchError::BadUrl(t.to_string()));
    }
    Ok(url)
}
/// Ports a calendar on a public address may use: web ports, and the
/// usual CalDAV ones (Radicale 5232, Apple 8008). Others stay closed so
/// the fetcher cannot probe services.
pub const PORTS: [u16; 6] = [80, 443, 5232, 8008, 8080, 8443];

pub struct Fetcher {
    http: reqwest::Client,
    allow_private: bool,
}

/// What came back.
pub struct Response {
    pub status: u16,
    pub url: Url,
    pub body: String,
}

impl Fetcher {
    pub fn new(allow_private: bool, timeout: Duration) -> Self {
        let mut b = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!(
                "OshiEngine/",
                env!("CARGO_PKG_VERSION"),
                " (calendar)"
            ));
        if !allow_private {
            // Direct only: through a proxy the address check would see the
            // proxy, not the calendar server.
            b = b.dns_resolver(Arc::new(PublicResolver)).no_proxy();
        }
        Self {
            http: b.build().unwrap_or_default(),
            allow_private,
        }
    }

    fn check(&self, url: &Url) -> Result<(), FetchError> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(FetchError::BadUrl(url.to_string()));
        }
        if self.allow_private {
            return Ok(());
        }
        let port = url.port_or_known_default().unwrap_or(0);
        if !PORTS.contains(&port) {
            return Err(FetchError::Refused(format!("port {port}")));
        }
        match url.host() {
            Some(Host::Ipv4(ip)) if !is_public(IpAddr::V4(ip)) => {
                Err(FetchError::Refused(ip.to_string()))
            }
            Some(Host::Ipv6(ip)) if !is_public(IpAddr::V6(ip)) => {
                Err(FetchError::Refused(ip.to_string()))
            }
            Some(Host::Domain(d)) if is_local_name(d) => Err(FetchError::Refused(d.to_string())),
            None => Err(FetchError::BadUrl(url.to_string())),
            _ => Ok(()),
        }
    }

    /// Sends a request and follows redirects by hand, keeping the method.
    /// Credentials go only to the origin they were given for.
    pub async fn send(
        &self,
        method: &str,
        url: &Url,
        auth: Option<(&str, &str)>,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<Response, FetchError> {
        let method =
            Method::from_bytes(method.as_bytes()).map_err(|_| FetchError::BadUrl(method.into()))?;
        let origin = url.origin();
        let mut url = url.clone();
        for _ in 0..=MAX_REDIRECTS {
            self.check(&url)?;
            let mut req = self.http.request(method.clone(), url.clone());
            for (k, v) in headers {
                req = req.header(*k, *v);
            }
            if let Some((u, p)) = auth
                && url.origin() == origin
                && !u.is_empty()
            {
                req = req.basic_auth(u, Some(p));
            }
            if let Some(b) = body {
                req = req.body(b.to_string());
            }
            let resp = req.send().await.map_err(network)?;
            let status = resp.status();
            if status.is_redirection()
                && let Some(loc) = resp.headers().get(reqwest::header::LOCATION)
            {
                let loc = loc
                    .to_str()
                    .map_err(|_| FetchError::BadUrl("redirect".into()))?;
                url = url
                    .join(loc)
                    .map_err(|_| FetchError::BadUrl(loc.to_string()))?;
                continue;
            }
            if status.as_u16() == 401 || status.as_u16() == 403 {
                return Err(FetchError::Auth);
            }
            let body = read_capped(resp).await?;
            return Ok(Response {
                status: status.as_u16(),
                url,
                body,
            });
        }
        Err(FetchError::Network("too many redirects".into()))
    }

    /// GET that must answer 2xx.
    pub async fn get(&self, url: &Url, auth: Option<(&str, &str)>) -> Result<String, FetchError> {
        let r = self
            .send(
                "GET",
                url,
                auth,
                &[("accept", "text/calendar, */*;q=0.5")],
                None,
            )
            .await?;
        if !(200..300).contains(&r.status) {
            return Err(FetchError::Status(r.status));
        }
        Ok(r.body)
    }
}

fn network(e: reqwest::Error) -> FetchError {
    // The resolver's refusal comes back wrapped in the connect error.
    let mut src: Option<&dyn std::error::Error> = Some(&e);
    while let Some(s) = src {
        if let Some(r) = s.downcast_ref::<FetchError>() {
            return r.clone();
        }
        src = s.source();
    }
    if e.is_timeout() {
        return FetchError::Network("timed out".into());
    }
    FetchError::Network(e.without_url().to_string())
}

async fn read_capped(mut resp: reqwest::Response) -> Result<String, FetchError> {
    if resp.content_length().is_some_and(|n| n as usize > MAX_BODY) {
        return Err(FetchError::TooLarge);
    }
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(network)? {
        if buf.len() + chunk.len() > MAX_BODY {
            return Err(FetchError::TooLarge);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Single-label names (Docker services, `router`) and local suffixes.
pub fn is_local_name(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    !h.contains('.')
        || [
            "localhost",
            "local",
            "internal",
            "lan",
            "localdomain",
            "home.arpa",
        ]
        .iter()
        .any(|s| h == *s || h.ends_with(&format!(".{s}")))
        || h == "metadata.google.internal"
}

/// Resolves only to public addresses.
struct PublicResolver;

impl reqwest::dns::Resolve for PublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let name = name.as_str().to_string();
        Box::pin(async move {
            if is_local_name(&name) {
                return Err(
                    Box::new(FetchError::Refused(name)) as Box<dyn std::error::Error + Send + Sync>
                );
            }
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if addrs.is_empty() {
                return Err(Box::new(FetchError::Network(format!("{name} has no address"))) as _);
            }
            if let Some(bad) = addrs.iter().find(|a| !is_public(a.ip())) {
                return Err(Box::new(FetchError::Refused(format!("{name} ({})", bad.ip()))) as _);
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Globally routable unicast addresses only.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || (a == 100 && (64..128).contains(&b))
        || a == 127
        || (a == 169 && b == 254)
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 192 && b == 88 && c == 99)
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let embedded =
        |hi: u16, lo: u16| Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
    if s[..6] == [0; 6] {
        return !(s[6] == 0 && s[7] <= 1) && is_public_v4(embedded(s[6], s[7]));
    }
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0; 4] {
        return is_public_v4(embedded(s[6], s[7]));
    }
    if s[0] == 0x2002 {
        return is_public_v4(embedded(s[1], s[2]));
    }
    if s[0] & 0xe000 != 0x2000 {
        return false;
    }
    !((s[0] == 0x2001 && s[1] < 0x0200)
        || (s[0] == 0x2001 && s[1] == 0x0db8)
        || (s[0] & 0xfff0) == 0x3ff0)
}
