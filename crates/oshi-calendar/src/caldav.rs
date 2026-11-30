//! CalDAV (RFC 4791): find a person's calendars and read events in a time
//! range. Works with Nextcloud, iCloud, Fastmail, Radicale, Baïkal and
//! other servers that speak plain CalDAV with a username and password.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::net::{FetchError, Fetcher};

const DAV: &str = "DAV:";
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";

/// A calendar collection on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarRef {
    /// Absolute URL of the collection.
    pub url: String,
    pub name: String,
}

/// What one `<response>` of a multistatus said, from its 200 propstats.
#[derive(Debug, Default)]
struct Entry {
    href: String,
    is_calendar: bool,
    name: Option<String>,
    principal: Option<String>,
    home: Option<String>,
    /// From supported-calendar-component-set; empty when not given.
    components: Vec<String>,
    calendar_data: Option<String>,
}

fn is(n: &roxmltree::Node<'_, '_>, ns: &str, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name && n.tag_name().namespace() == Some(ns)
}

fn multistatus(body: &str) -> Result<Vec<Entry>, FetchError> {
    let doc = roxmltree::Document::parse(body).map_err(|e| {
        FetchError::Network(format!("the server sent XML that cannot be read: {e}"))
    })?;
    let mut out = Vec::new();
    for resp in doc.descendants().filter(|n| is(n, DAV, "response")) {
        let mut e = Entry {
            href: resp
                .children()
                .find(|n| is(n, DAV, "href"))
                .and_then(|n| n.text())
                .unwrap_or_default()
                .trim()
                .to_string(),
            ..Default::default()
        };
        for ps in resp.children().filter(|n| is(n, DAV, "propstat")) {
            let ok = ps
                .children()
                .find(|n| is(n, DAV, "status"))
                .and_then(|n| n.text())
                .is_some_and(|s| s.contains(" 200"));
            if !ok {
                continue;
            }
            for prop in ps.children().filter(|n| is(n, DAV, "prop")) {
                for p in prop.children().filter(|n| n.is_element()) {
                    let href = || {
                        p.descendants()
                            .find(|n| is(n, DAV, "href"))
                            .and_then(|n| n.text())
                            .map(|t| t.trim().to_string())
                    };
                    match (p.tag_name().namespace(), p.tag_name().name()) {
                        (Some(DAV), "resourcetype") => {
                            e.is_calendar = p.children().any(|n| is(&n, CALDAV, "calendar"));
                        }
                        (Some(DAV), "displayname") => {
                            e.name = p
                                .text()
                                .map(|t| t.trim().to_string())
                                .filter(|t| !t.is_empty());
                        }
                        (Some(DAV), "current-user-principal") => e.principal = href(),
                        (Some(CALDAV), "calendar-home-set") => e.home = href(),
                        (Some(CALDAV), "supported-calendar-component-set") => {
                            e.components = p
                                .children()
                                .filter(|n| is(n, CALDAV, "comp"))
                                .filter_map(|n| n.attribute("name").map(str::to_ascii_uppercase))
                                .collect();
                        }
                        (Some(CALDAV), "calendar-data") => {
                            e.calendar_data = p.text().map(str::to_string);
                        }
                        _ => {}
                    }
                }
            }
        }
        out.push(e);
    }
    Ok(out)
}

pub struct Account<'a> {
    pub fetcher: &'a Fetcher,
    pub username: &'a str,
    pub password: &'a str,
}

impl Account<'_> {
    fn auth(&self) -> Option<(&str, &str)> {
        Some((self.username, self.password))
    }

    async fn propfind(
        &self,
        url: &Url,
        depth: &str,
        props: &str,
    ) -> Result<(Url, Vec<Entry>), FetchError> {
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop>{props}</d:prop></d:propfind>"#
        );
        let r = self
            .fetcher
            .send(
                "PROPFIND",
                url,
                self.auth(),
                &[
                    ("depth", depth),
                    ("content-type", "application/xml; charset=utf-8"),
                ],
                Some(&body),
            )
            .await?;
        if r.status != 207 {
            return Err(FetchError::Status(r.status));
        }
        Ok((r.url, multistatus(&r.body)?))
    }

    /// The calendars that hold events, starting from a server address, a
    /// principal, a calendar home or a calendar itself.
    pub async fn discover(&self, base: &Url) -> Result<Vec<CalendarRef>, FetchError> {
        let props =
            "<d:resourcetype/><d:displayname/><d:current-user-principal/><c:calendar-home-set/>";
        let first = self.propfind(base, "0", props).await;
        let (at, entries) = match first {
            Ok(r) => r,
            // Servers often answer only on the well-known path.
            Err(FetchError::Status(_)) => {
                let wk = base
                    .join("/.well-known/caldav")
                    .map_err(|_| FetchError::BadUrl(base.to_string()))?;
                self.propfind(&wk, "0", props).await?
            }
            Err(e) => return Err(e),
        };
        let me = entries.first();
        if me.is_some_and(|e| e.is_calendar) {
            let name = me
                .and_then(|e| e.name.clone())
                .unwrap_or_else(|| at.path().to_string());
            return Ok(vec![CalendarRef {
                url: at.to_string(),
                name,
            }]);
        }
        let mut home = me.and_then(|e| e.home.clone());
        if home.is_none() {
            let principal = me.and_then(|e| e.principal.clone());
            let principal = match principal {
                Some(p) => p,
                None => {
                    let wk = at
                        .join("/.well-known/caldav")
                        .map_err(|_| FetchError::BadUrl(at.to_string()))?;
                    let (_, e) = self.propfind(&wk, "0", props).await?;
                    e.first().and_then(|e| e.principal.clone()).ok_or_else(|| {
                        FetchError::Network("the server did not say where the calendars are".into())
                    })?
                }
            };
            let purl = at
                .join(&principal)
                .map_err(|_| FetchError::BadUrl(principal.clone()))?;
            let (_, e) = self.propfind(&purl, "0", "<c:calendar-home-set/>").await?;
            home = e.first().and_then(|e| e.home.clone());
        }
        let home = home.ok_or_else(|| {
            FetchError::Network("the server did not say where the calendars are".into())
        })?;
        let home = at
            .join(&home)
            .map_err(|_| FetchError::BadUrl(home.clone()))?;
        let (at, list) = self
            .propfind(
                &home,
                "1",
                "<d:resourcetype/><d:displayname/><c:supported-calendar-component-set/>",
            )
            .await?;
        let mut out = Vec::new();
        for e in list {
            if !e.is_calendar
                || !(e.components.is_empty() || e.components.iter().any(|c| c == "VEVENT"))
            {
                continue;
            }
            let Ok(url) = at.join(&e.href) else { continue };
            let name = e.name.unwrap_or_else(|| {
                url.path_segments()
                    .and_then(|mut s| s.rfind(|p| !p.is_empty()).map(str::to_string))
                    .unwrap_or_default()
            });
            out.push(CalendarRef {
                url: url.to_string(),
                name,
            });
        }
        Ok(out)
    }

    /// The iCalendar texts of events in one calendar overlapping
    /// `[from, to)`. Recurring series come whole; the caller expands them.
    pub async fn events(
        &self,
        calendar: &Url,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<String>, FetchError> {
        let fmt = |t: DateTime<Utc>| t.format("%Y%m%dT%H%M%SZ").to_string();
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/><c:calendar-data/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{}" end="{}"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#,
            fmt(from),
            fmt(to)
        );
        let r = self
            .fetcher
            .send(
                "REPORT",
                calendar,
                self.auth(),
                &[
                    ("depth", "1"),
                    ("content-type", "application/xml; charset=utf-8"),
                ],
                Some(&body),
            )
            .await?;
        if r.status != 207 {
            return Err(FetchError::Status(r.status));
        }
        Ok(multistatus(&r.body)?
            .into_iter()
            .filter_map(|e| e.calendar_data)
            .collect())
    }
}
