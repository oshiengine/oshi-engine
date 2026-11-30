//! Which addresses a page fetch may reach.
//!
//! Only http and https on a few ports, and only hosts whose every address
//! is public. Hosts named in `allow_private_hosts` skip the address and
//! port checks. The check runs on every redirect hop, again in the DNS
//! resolver of the fetch client (so a name cannot resolve one way for the
//! check and another way for the connection), and on every request the
//! headless renderer makes.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use url::{Host, Url};

/// Ports a public page may use. Other ports need `allow_private_hosts`.
pub const ALLOWED_PORTS: [u16; 4] = [80, 443, 8080, 8443];

/// Names that never point at the public internet.
const LOCAL_SUFFIXES: [&str; 6] = [
    "localhost",
    "local",
    "internal",
    "home.arpa",
    "lan",
    "localdomain",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Not a URL at all.
    BadUrl,
    /// Not http or https.
    Scheme(String),
    /// `user:password@` in the URL.
    Credentials,
    Port(u16),
    /// A loopback, private, link-local or otherwise non-public address.
    Private(String),
    /// The name did not resolve.
    Resolve(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::BadUrl => write!(f, "not a web address"),
            Refusal::Scheme(s) => write!(f, "scheme {s} is not allowed"),
            Refusal::Credentials => write!(f, "credentials in the address"),
            Refusal::Port(p) => write!(f, "port {p} is not allowed"),
            Refusal::Private(h) => write!(f, "{h} is not a public address"),
            Refusal::Resolve(h) => write!(f, "{h} did not resolve"),
        }
    }
}

impl std::error::Error for Refusal {}

/// Hosts the owner allows even though they are private.
#[derive(Debug, Clone, Default)]
pub struct Policy {
    /// Lowercase host names or IP addresses. `*.example.lan` also covers
    /// every subdomain of `example.lan`.
    allow: Vec<String>,
}

impl Policy {
    pub fn new<I, S>(allow: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let allow = allow
            .into_iter()
            .map(|h| normalize_host(h.as_ref()))
            .filter(|h| !h.is_empty())
            .collect();
        Self { allow }
    }

    /// True when `host` (a name or an IP, as in a URL) is on the allow list.
    pub fn allows(&self, host: &str) -> bool {
        let host = normalize_host(host);
        self.allow.iter().any(|a| match a.strip_prefix("*.") {
            Some(base) => host == base || host.ends_with(&format!(".{base}")),
            None => *a == host,
        })
    }
}

/// Lowercase, without brackets around IPv6 and without a trailing dot.
fn normalize_host(h: &str) -> String {
    h.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

/// Parses what the model gave as a URL. A missing scheme means https.
pub fn parse_url(input: &str) -> Result<Url, Refusal> {
    let s = input
        .trim()
        .trim_matches(|c| c == '<' || c == '>' || c == '"');
    if s.is_empty() || s.chars().any(char::is_whitespace) {
        return Err(Refusal::BadUrl);
    }
    let with_scheme = if s.contains("://") {
        s.to_string()
    } else {
        format!("https://{s}")
    };
    Url::parse(&with_scheme).map_err(|_| Refusal::BadUrl)
}

/// What the URL check found out about the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// On the allow list: every check is skipped.
    Allowed,
    /// An IP literal that is public.
    Ip(IpAddr),
    /// A name that still has to be resolved and checked.
    Name(String),
}

/// Checks everything that does not need DNS: scheme, credentials, port,
/// local names and IP literals. URL parsing has already turned decimal,
/// octal and hex IPv4 forms (`http://2130706433/`) into dotted ones.
pub fn check_url(url: &Url, policy: &Policy) -> Result<Target, Refusal> {
    match url.scheme() {
        "http" | "https" => {}
        other => return Err(Refusal::Scheme(other.to_string())),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Refusal::Credentials);
    }
    let host = url.host().ok_or(Refusal::BadUrl)?;
    let host_str = match &host {
        Host::Domain(d) => normalize_host(d),
        Host::Ipv4(ip) => ip.to_string(),
        Host::Ipv6(ip) => ip.to_string(),
    };
    if policy.allows(&host_str) {
        return Ok(Target::Allowed);
    }
    let target = match host {
        Host::Ipv4(ip) => public_or_refuse(IpAddr::V4(ip)).map(Target::Ip)?,
        Host::Ipv6(ip) => public_or_refuse(IpAddr::V6(ip)).map(Target::Ip)?,
        Host::Domain(_) if is_local_name(&host_str) => return Err(Refusal::Private(host_str)),
        Host::Domain(_) => Target::Name(host_str),
    };
    let port = url.port_or_known_default().ok_or(Refusal::BadUrl)?;
    if !ALLOWED_PORTS.contains(&port) {
        return Err(Refusal::Port(port));
    }
    Ok(target)
}

fn public_or_refuse(ip: IpAddr) -> Result<IpAddr, Refusal> {
    if is_public(ip) {
        Ok(ip)
    } else {
        Err(Refusal::Private(ip.to_string()))
    }
}

/// Single-label names (`router`, Docker service names) and the reserved
/// local suffixes.
pub fn is_local_name(host: &str) -> bool {
    let host = normalize_host(host);
    if !host.contains('.') {
        return true;
    }
    LOCAL_SUFFIXES
        .iter()
        .any(|s| host == *s || host.ends_with(&format!(".{s}")))
        || host == "metadata.google.internal"
}

/// Resolves the URL's host and checks every address. Returns the
/// addresses to connect to (empty when the host is on the allow list or
/// is an IP literal).
pub async fn check_resolved(url: &Url, policy: &Policy) -> Result<Vec<SocketAddr>, Refusal> {
    match check_url(url, policy)? {
        Target::Allowed | Target::Ip(_) => Ok(Vec::new()),
        Target::Name(name) => {
            let port = url.port_or_known_default().unwrap_or(443);
            resolve_public(&name, port).await
        }
    }
}

/// DNS lookup that fails unless every address is public.
pub async fn resolve_public(name: &str, port: u16) -> Result<Vec<SocketAddr>, Refusal> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((name, port))
        .await
        .map_err(|_| Refusal::Resolve(name.to_string()))?
        .collect();
    if addrs.is_empty() {
        return Err(Refusal::Resolve(name.to_string()));
    }
    if let Some(bad) = addrs.iter().find(|a| !is_public(a.ip())) {
        return Err(Refusal::Private(format!("{name} ({})", bad.ip())));
    }
    Ok(addrs)
}

/// True for globally routable unicast addresses only.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

pub fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0                                   // this network, unspecified
        || a == 10                             // private
        || (a == 100 && (64..128).contains(&b)) // CGNAT, 100.100.100.200 metadata
        || a == 127                            // loopback
        || (a == 169 && b == 254)              // link-local, 169.254.169.254 metadata
        || (a == 172 && (16..32).contains(&b)) // private
        || (a == 192 && b == 0 && c == 0)      // IETF protocol assignments
        || (a == 192 && b == 0 && c == 2)      // documentation
        || (a == 192 && b == 88 && c == 99)    // 6to4 relay
        || (a == 192 && b == 168)              // private
        || (a == 198 && (b == 18 || b == 19))  // benchmarking
        || (a == 198 && b == 51 && c == 100)   // documentation
        || (a == 203 && b == 0 && c == 113)    // documentation
        || a >= 224) // multicast, reserved, broadcast
}

pub fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    // ::ffff:a.b.c.d and the old ::a.b.c.d carry an IPv4 address.
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    if s[..6] == [0; 6] {
        // ::, ::1 and IPv4-compatible addresses.
        let v4 = Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8);
        return !(s[6] == 0 && s[7] <= 1) && is_public_v4(v4);
    }
    // NAT64 64:ff9b::/96 reaches the embedded IPv4 address.
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0; 4] {
        let v4 = Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8);
        return is_public_v4(v4);
    }
    // 6to4 2002::/16 carries an IPv4 address in the next 32 bits.
    if s[0] == 0x2002 {
        let v4 = Ipv4Addr::new((s[1] >> 8) as u8, s[1] as u8, (s[2] >> 8) as u8, s[2] as u8);
        return is_public_v4(v4);
    }
    // Global unicast is 2000::/3; ULA, link-local, site-local, multicast,
    // local NAT64 and discard all fall outside it.
    if s[0] & 0xe000 != 0x2000 {
        return false;
    }
    !((s[0] == 0x2001 && s[1] < 0x0200) // IETF assignments incl. Teredo, ORCHID
        || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
        || (s[0] & 0xfff0) == 0x3ff0) // documentation 3fff::/20
}

/// DNS resolver for the page client: refuses names whose addresses are
/// not public, so the connection goes only where the check said.
#[derive(Debug, Clone)]
pub struct GuardedResolver {
    policy: Arc<Policy>,
}

impl GuardedResolver {
    pub fn new(policy: Arc<Policy>) -> Self {
        Self { policy }
    }
}

impl reqwest::dns::Resolve for GuardedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let name = name.as_str().to_string();
        let policy = self.policy.clone();
        Box::pin(async move {
            if policy.allows(&name) {
                let addrs: Vec<SocketAddr> =
                    tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
                return Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs);
            }
            if is_local_name(&name) {
                return Err(
                    Box::new(Refusal::Private(name)) as Box<dyn std::error::Error + Send + Sync>
                );
            }
            let addrs = resolve_public(&name, 0).await?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}
