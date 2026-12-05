//! Places and travel times.
//!
//! Places are TOML files in `<data>/character/places/`, like scenes. Her
//! home and workplace are places with a role; a person's home is a place
//! with their contact id. Scenes say which place they are at.
//!
//! Real places are routed through a MOTIS server (`travel.router_url`,
//! Transitous by default): one `/plan` gives walking, cycling, driving and
//! public transport. Answers are kept per pair of points, weekday and half
//! hour (`oshi_travel::cache`), every request counts against
//! `travel.max_requests_per_day`, and one runs at a time. Without a lookup
//! real trips fall back to a rough guess from the distance. Made-up places
//! need no network: the board gives the distance.
//!
//! `travel_time` is her tool for it, behind the `travel` feature. The same
//! work is [`Engine::journey`] for the API, the CLI and novel mode.
//!
//! A person's home follows the contact rules (`contacts::home_shared`):
//! someone who may not know where a person lives does not see that home
//! in the tool, and naming it gets a plain "you do not know" with no
//! lookup of the name.

use std::path::{Path, PathBuf};
use std::time::Duration as StdDuration;

use chrono::{DateTime, Duration, Utc};
use oshi_core::character::TravelMeans;
use oshi_core::feature;
use oshi_core::ids::ContactId;
use oshi_core::paths::write_atomic;
use oshi_core::text::{clean_name, is_slug, slugify, truncate_chars};
use oshi_core::tool::{ToolOwner, ToolSpec};
use oshi_core::{Error, Result};
use oshi_life::Activity;
use oshi_store::settings;
use oshi_travel::cache::{self, DailyCount, KeptPlan};
use oshi_travel::motis::{self, GeoMatch, Planned};
use oshi_travel::place::{self as places_mod, possessive_home, role_of};
use oshi_travel::route::{self, Endpoint, Journey, RouteOption, Source};
use oshi_travel::{Mode, Place, PlaceKind, PlaceRole, Point, TravelError, geo};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::Engine;
use crate::contacts::{Asker, Reach, home_shared, reach};

pub const TRAVEL_TIME: &str = "travel_time";
const COUNT_KEY: &str = "travel.requests";
const PLAN_PREFIX: &str = "travel.plan.";
/// Answers from the router are read up to this size.
const MAX_ANSWER: usize = 4 << 20;
/// Places the engine saves from addresses she was told, at most.
const MAX_LEARNED: usize = 100;
/// Places named in the tool description, at most.
const MAX_IN_TOOL: usize = 15;

/// Who asks the router, as Transitous wants it: app, version, contact.
fn user_agent() -> String {
    format!(
        "OshiEngine/{} (+https://github.com/oshiengine/oshi-engine)",
        oshi_core::ENGINE_VERSION
    )
}

#[derive(Default)]
pub(crate) struct TravelState {
    /// One router request at a time.
    pub lookup: tokio::sync::Mutex<()>,
}

// ---- place files ----------------------------------------------------------

fn file(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.toml"))
}

/// A place file holds everything but the id, which is the file name.
fn read_one(path: &Path) -> Result<Place> {
    let id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let raw = std::fs::read_to_string(path).map_err(|e| Error::from(e).context(path.display()))?;
    let bad = |e: &dyn std::fmt::Display| Error::invalid(format!("{}: {e}", path.display()));
    let mut v: serde_json::Value = toml::from_str(&raw).map_err(|e| bad(&e))?;
    if let Some(o) = v.as_object_mut() {
        o.insert("id".into(), serde_json::Value::String(id));
    }
    let p: Place = serde_json::from_value(v).map_err(|e| bad(&e))?;
    p.validate().map_err(|e| e.context(path.display()))?;
    Ok(p)
}

/// Every valid place, her home and work first, then by name.
pub fn list(dir: &Path) -> Vec<Place> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("toml") {
            continue;
        }
        match read_one(&p) {
            Ok(pl) => out.push(pl),
            Err(err) => tracing::warn!(error = %err, "place skipped"),
        }
    }
    let rank = |p: &Place| match (p.role, p.contact.is_some(), p.learned) {
        (Some(PlaceRole::Home), false, _) => 0,
        (Some(PlaceRole::Work), _, _) => 1,
        (_, _, false) => 2,
        _ => 3,
    };
    out.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

fn save(dir: &Path, p: &Place) -> Result<()> {
    p.validate()?;
    let mut v = serde_json::to_value(p)?;
    if let Some(o) = v.as_object_mut() {
        o.remove("id");
    }
    let text = toml::to_string_pretty(&v)?;
    std::fs::create_dir_all(dir)?;
    write_atomic(&file(dir, &p.id), text.as_bytes())?;
    Ok(())
}

/// A place as sent to `POST /v1/places` and `PUT /v1/places/{id}`.
#[derive(Debug, Clone, Deserialize)]
pub struct PlaceInput {
    /// Only for create; made from the name when missing.
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub kind: PlaceKind,
    #[serde(default)]
    pub role: Option<PlaceRole>,
    /// Whose home it is; `user` (a user id) still works.
    #[serde(default, alias = "user")]
    pub contact: Option<ContactId>,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub learned: bool,
}

/// What a trip request asks.
#[derive(Debug, Clone)]
pub struct TripRequest {
    /// Where from; `None` for where she is now.
    pub from: Option<String>,
    pub to: String,
    pub mode: Option<Mode>,
    pub depart_at: Option<DateTime<Utc>>,
    /// Who travels: her means, or someone on foot.
    pub means: TravelMeans,
    /// Save an address she was told as a place.
    pub learn: bool,
}

/// `GET /v1/travel`: what lookups are left today and where they go.
#[derive(Debug, Clone, Serialize)]
pub struct TravelUsage {
    pub enabled: bool,
    pub router_url: Option<String>,
    pub requests_today: u32,
    pub max_requests_per_day: u32,
    pub map_tiles_url: Option<String>,
}

/// A trip in progress in novel mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trip {
    /// Scene ids.
    pub from: String,
    pub to: String,
    pub mode: Mode,
    pub depart: DateTime<Utc>,
    pub arrive: DateTime<Utc>,
    /// She and the user go together (`go_to`).
    #[serde(default)]
    pub together: bool,
}

impl Trip {
    pub fn active(&self, now: DateTime<Utc>) -> bool {
        now < self.arrive
    }

    /// Two records of the same walk together.
    pub fn same(&self, other: &Trip) -> bool {
        self.together && other.together && self.depart == other.depart && self.to == other.to
    }

    pub fn minutes(&self) -> i64 {
        (self.arrive - self.depart).num_minutes().max(1)
    }
}

fn point_of(p: &Place) -> Option<(f64, f64)> {
    match p.point()? {
        Point::Geo { lat, lon } => Some((lat, lon)),
        Point::Board { .. } => None,
    }
}

/// Options from a looked-up plan, door to door.
fn routed(plan: &Planned, depart: DateTime<Utc>) -> Vec<RouteOption> {
    let mut out = Vec::new();
    let min = |s: u32, f: f64, add: f64| geo::round_min(s as f64 * f / 60.0 + add);
    let mut push = |mode, minutes, distance_m| {
        out.push(RouteOption {
            mode,
            minutes,
            distance_m,
            transit: None,
            estimate: false,
        })
    };
    if let Some(d) = plan.walk {
        push(Mode::Walk, min(d.seconds, 1.0, 0.0), d.distance_m);
    }
    if let Some(d) = plan.bike {
        push(
            Mode::Bike,
            min(d.seconds, 1.0, geo::LOCK_BIKE_MIN),
            d.distance_m,
        );
    }
    if let Some(d) = plan.car {
        push(
            Mode::Car,
            min(d.seconds, geo::TRAFFIC, geo::PARK_CAR_MIN),
            d.distance_m,
        );
        push(
            Mode::Taxi,
            min(d.seconds, geo::TRAFFIC, geo::TAXI_WAIT_MIN),
            d.distance_m,
        );
        push(
            Mode::Motorbike,
            min(d.seconds, 1.0, geo::PARK_SCOOTER_MIN),
            d.distance_m,
        );
    }
    // Waiting for the first connection counts: the time is until arrival.
    if let Some(t) = plan.transit_after(depart) {
        let wait = (t.info.leave_at - depart).num_seconds().max(0) as f64;
        out.push(RouteOption {
            mode: Mode::Transit,
            minutes: geo::round_min((t.seconds as f64 + wait) / 60.0),
            distance_m: None,
            transit: Some(t.info.clone()),
            estimate: false,
        });
    }
    out
}

impl Engine {
    // ---- places -------------------------------------------------------------

    fn places_dir(&self) -> PathBuf {
        self.inner.paths.places_dir()
    }

    /// Every place, her home and work first.
    pub fn places(&self) -> Vec<Place> {
        list(&self.places_dir())
    }

    pub fn place(&self, id: &str) -> Option<Place> {
        if !is_slug(id) {
            return None;
        }
        let p = file(&self.places_dir(), id);
        p.is_file().then(|| read_one(&p).ok()).flatten()
    }

    /// Her home or workplace.
    pub fn role_place(&self, role: PlaceRole) -> Option<Place> {
        self.places().into_iter().find(|p| p.is_her(role))
    }

    /// Ids of the scenes at a place.
    pub fn scenes_at(&self, place: &str) -> Vec<String> {
        self.scenes()
            .into_iter()
            .filter(|s| s.place.as_deref() == Some(place))
            .map(|s| s.id)
            .collect()
    }

    fn new_place_id(&self, wanted: Option<&str>, name: &str) -> Result<String> {
        if let Some(id) = wanted.map(str::trim).filter(|s| !s.is_empty()) {
            if self.place(id).is_some() {
                return Err(Error::conflict(format!("place {id} already exists")));
            }
            return Ok(id.to_string());
        }
        let base = slugify(name).unwrap_or_else(|| "place".into());
        let mut id = base.clone();
        let mut n = 2;
        while file(&self.places_dir(), &id).exists() {
            let suffix = format!("-{n}");
            id = format!("{}{suffix}", &base[..base.len().min(40 - suffix.len())]);
            n += 1;
        }
        Ok(id)
    }

    fn place_from(&self, id: String, input: PlaceInput) -> Place {
        let real = input.kind == PlaceKind::Real;
        Place {
            id,
            name: clean_name(input.name.trim()),
            kind: input.kind,
            role: input.role,
            contact: input.contact,
            address: truncate_chars(&clean_name(input.address.trim()), 200),
            lat: input.lat.filter(|_| real),
            lon: input.lon.filter(|_| real),
            x: input.x.filter(|_| !real),
            y: input.y.filter(|_| !real),
            learned: input.learned,
        }
    }

    /// Saves a place. A role moves to it from the place that had it.
    async fn store_place(&self, p: Place) -> Result<Place> {
        p.validate()?;
        if let Some(k) = p.contact {
            let known = self
                .inner
                .db
                .call(move |c| oshi_store::contacts::get(c, &k))
                .await?;
            if known.is_none() {
                return Err(Error::invalid(format!("there is no contact {k}")));
            }
        }
        let dir = self.places_dir();
        if let Some(role) = p.role {
            for mut other in list(&dir) {
                if other.id != p.id && other.role == Some(role) && other.contact == p.contact {
                    other.role = None;
                    other.contact = None;
                    save(&dir, &other)?;
                }
            }
        }
        save(&dir, &p)?;
        Ok(p)
    }

    /// Saves a place as it is; its role moves from the place that had it.
    pub(crate) async fn save_place(&self, p: Place) -> Result<Place> {
        self.store_place(p).await
    }

    pub async fn place_create(&self, input: PlaceInput) -> Result<Place> {
        let id = self.new_place_id(input.id.as_deref(), &input.name)?;
        let p = self.place_from(id, input);
        self.store_place(p).await
    }

    pub async fn place_update(&self, id: &str, input: PlaceInput) -> Result<Place> {
        if self.place(id).is_none() {
            return Err(Error::not_found(format!("place {id}")));
        }
        if let Some(other) = input.id.as_deref().filter(|i| *i != id) {
            return Err(Error::invalid(format!(
                "a place keeps its id ({id}); create `{other}` and delete this one to rename it"
            )));
        }
        let p = self.place_from(id.to_string(), input);
        let p = self.store_place(p).await?;
        // Trips and picker times may differ now.
        self.sync_with(None, "scene_edited").await?;
        Ok(p)
    }

    /// Deletes a place; scenes at it are no longer anywhere.
    pub async fn place_delete(&self, id: &str) -> Result<bool> {
        if !is_slug(id) {
            return Ok(false);
        }
        match std::fs::remove_file(file(&self.places_dir(), id)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        for mut s in self.scenes() {
            if s.place.as_deref() == Some(id) {
                s.place = None;
                crate::scenes::save(&self.inner.paths, &s)?;
            }
        }
        self.sync_with(None, "scene_edited").await?;
        Ok(true)
    }

    /// Forgets the homes of a deleted contact.
    pub(crate) fn forget_places(&self, contact: ContactId) {
        let dir = self.places_dir();
        for p in list(&dir) {
            if p.contact == Some(contact)
                && let Err(e) = std::fs::remove_file(file(&dir, &p.id))
            {
                tracing::warn!(error = %e, place = %p.id, "could not remove a person's home");
            }
        }
    }

    // ---- router -------------------------------------------------------------

    pub async fn travel_usage(&self) -> TravelUsage {
        let cfg = self.config().travel;
        let today = self.now().date_naive();
        let count: DailyCount = self
            .inner
            .db
            .call(|c| settings::get(c, COUNT_KEY))
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        TravelUsage {
            enabled: cfg.enabled,
            router_url: cfg.router(),
            requests_today: count.used(today),
            max_requests_per_day: cfg.max_requests_per_day,
            map_tiles_url: Some(cfg.map_tiles_url.trim().to_string()).filter(|u| !u.is_empty()),
        }
    }

    /// Counts one request when today has room.
    async fn take_request(&self) -> Result<bool> {
        let limit = self.config().travel.max_requests_per_day;
        let now = self.now();
        let today = now.date_naive();
        self.inner
            .db
            .call(move |c| {
                let mut count: DailyCount = settings::get(c, COUNT_KEY)?.unwrap_or_default();
                let ok = count.take(today, limit);
                if ok {
                    settings::set(c, COUNT_KEY, &count, now)?;
                }
                Ok(ok)
            })
            .await
    }

    /// One GET to the router; the JSON text, or why not.
    async fn router_get(&self, url: url::Url) -> Result<String> {
        let started = std::time::Instant::now();
        let shown = url.clone();
        let out = self.router_get_now(url).await;
        if let Some(d) = self.inner.debug.log.when_on() {
            let took = started.elapsed().as_millis() as u64;
            let (what, body) = match &out {
                Ok(b) => (
                    format!("{} bytes", b.len()),
                    serde_json::json!({ "url": shown.as_str(), "ms": took, "bytes": b.len() }),
                ),
                Err(e) => (
                    format!("failed: {e}"),
                    serde_json::json!({ "url": shown.as_str(), "ms": took, "error": e.to_string() }),
                ),
            };
            d.record(
                oshi_core::debug::kind::TRAVEL,
                None,
                None,
                format!("router {}: {what} ({took} ms)", shown.path()),
                body,
            );
        }
        out
    }

    async fn router_get_now(&self, url: url::Url) -> Result<String> {
        let cfg = self.config().travel;
        if !self.take_request().await? {
            return Err(Error::rate_limited("too many lookups today"));
        }
        let fetcher = oshi_calendar::Fetcher::with_agent(
            cfg.allow_private,
            StdDuration::from_secs(cfg.fetch_timeout_secs.clamp(1, 120) as u64),
            &user_agent(),
            MAX_ANSWER,
        );
        let r = fetcher
            .send("GET", &url, None, &[("accept", "application/json")], None)
            .await
            .map_err(|e| match e {
                oshi_calendar::FetchError::TooLarge => {
                    Error::unavailable("the answer was too large")
                }
                other => Error::unavailable(other.to_string()),
            })?;
        if !(200..300).contains(&r.status) {
            let detail = serde_json::from_str::<serde_json::Value>(&r.body)
                .ok()
                .and_then(|v| {
                    v["error"]
                        .as_str()
                        .map(|s| truncate_chars(&clean_name(s), 160))
                })
                .map(|e| format!(": {e}"))
                .unwrap_or_default();
            return Err(Error::unavailable(format!(
                "the router answered HTTP {}{detail}",
                r.status
            )));
        }
        Ok(r.body)
    }

    /// Addresses and places matching `text`, nearest to her home first.
    /// Counts against the daily limit.
    pub async fn geocode(&self, text: &str) -> Result<Vec<GeoMatch>> {
        let text = truncate_chars(&motis::geocode_text(text), 200);
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let base = self
            .config()
            .travel
            .router()
            .ok_or_else(|| Error::unavailable("lookups are off"))?;
        let near = self.role_place(PlaceRole::Home).as_ref().and_then(point_of);
        // Local names: towns in addresses are written the local way.
        let url = motis::geocode_url(&base, &text, near, None).map_err(Error::config)?;
        let _one = self.inner.travel.lookup.lock().await;
        let body = self.router_get(url).await?;
        motis::parse_geocode(&body, &text, near).map_err(Error::unavailable)
    }

    /// A plan between two real points: kept, or looked up when `lookup`.
    async fn plan(
        &self,
        from: (f64, f64),
        to: (f64, f64),
        at: DateTime<Utc>,
        need_transit: bool,
        lookup: bool,
    ) -> Result<Planned> {
        let cfg = self.config().travel;
        let tz = self.config().character.tz();
        let now = self.now();
        let slot = cache::slot_start(at, tz);
        let key = format!("{PLAN_PREFIX}{}", cache::plan_key(from, to, slot, tz));
        let pair = format!("{PLAN_PREFIX}{}:", cache::pair_key(from, to));
        let _one = self.inner.travel.lookup.lock().await;
        let k = key.clone();
        let kept: Vec<(String, serde_json::Value)> = self
            .inner
            .db
            .call(move |c| settings::list_prefix(c, &pair))
            .await
            .unwrap_or_default();
        let fresh = |v: &serde_json::Value| {
            serde_json::from_value::<KeptPlan>(v.clone())
                .ok()
                .filter(|p| p.fresh(now, cfg.cache_days))
        };
        let note = |what: &str| {
            if let Some(d) = self.inner.debug.log.when_on() {
                d.record(
                    oshi_core::debug::kind::TRAVEL,
                    None,
                    None,
                    format!("route {what}"),
                    serde_json::json!({ "from": from, "to": to, "slot": slot, "key": k,
                                        "need_transit": need_transit, "lookup": lookup,
                                        "kept_for_pair": kept.len() }),
                );
            }
        };
        if let Some(p) = kept
            .iter()
            .find(|(kk, _)| *kk == k)
            .and_then(|(_, v)| fresh(v))
        {
            note("kept for this half hour");
            return Ok(p.planned(slot));
        }
        if !need_transit && let Some(p) = kept.iter().find_map(|(_, v)| fresh(v)) {
            note("kept for another time, without transit");
            let mut planned = p.planned(slot);
            planned.transit.clear();
            return Ok(planned);
        }
        if !lookup {
            note("not kept, no lookup allowed");
            return Err(Error::unavailable("no kept route"));
        }
        note("not kept, looking it up");
        let base = cfg
            .router()
            .ok_or_else(|| Error::unavailable("lookups are off"))?;
        let url = motis::plan_url(&base, from, to, slot).map_err(Error::config)?;
        let body = self.router_get(url).await?;
        let planned = motis::parse_plan(&body).map_err(Error::unavailable)?;
        if cfg.cache_days > 0 {
            let keep = KeptPlan::keep(&planned, slot, now);
            let days = cfg.cache_days;
            let r = self
                .inner
                .db
                .call(move |c| {
                    settings::set(c, &key, &keep, now)?;
                    // Old answers go when a new one comes in.
                    for (k, v) in settings::list_prefix(c, PLAN_PREFIX)? {
                        let stale = serde_json::from_value::<KeptPlan>(v)
                            .map(|p| !p.fresh(now, days))
                            .unwrap_or(true);
                        if stale {
                            settings::delete(c, &k)?;
                        }
                    }
                    Ok(())
                })
                .await;
            if let Err(e) = r {
                tracing::warn!(error = %e, "could not keep a route");
            }
        }
        Ok(planned)
    }

    // ---- resolving names ----------------------------------------------------

    /// Where she is now: her scene's place in novel mode, the place of the
    /// block of her week she is in, her workplace during work or study,
    /// else home.
    pub fn where_she_is(&self) -> Option<Place> {
        if let Some(p) = self
            .her_scene()
            .and_then(|s| self.scene(&s))
            .and_then(|s| s.place)
            .and_then(|p| self.place(&p))
        {
            return Some(p);
        }
        let block = self.life().block_at(self.now());
        if let Some(p) = block
            .fixed
            .as_ref()
            .filter(|_| block.planned.is_none())
            .and_then(|f| f.place.as_deref())
            .and_then(|id| self.place(id))
        {
            return Some(p);
        }
        if matches!(block.activity, Activity::Work | Activity::Study)
            && let Some(w) = self.role_place(PlaceRole::Work)
        {
            return Some(w);
        }
        self.role_place(PlaceRole::Home)
    }

    /// [`Self::where_she_is`] as told to someone: a home in `private`
    /// keeps its point for the distance, without its name or address.
    fn where_she_is_for(&self, private: &[Place]) -> Option<Place> {
        let p = self.where_she_is()?;
        if !private.iter().any(|q| q.id == p.id) {
            return Some(p);
        }
        Some(Place {
            id: String::new(),
            name: "where you are".into(),
            role: None,
            contact: None,
            address: String::new(),
            learned: false,
            ..p
        })
    }

    /// The places `who` may hear of: hers, the ones she learned and the
    /// homes they may know (`contacts::home_shared`); then, apart, the
    /// homes she may not share with them.
    pub(crate) async fn places_for(&self, who: &Asker) -> (Vec<Place>, Vec<Place>) {
        let all = self.places();
        if all.iter().all(|p| p.contact.is_none()) {
            return (all, Vec::new());
        }
        let people = self.contact_list().await.unwrap_or_default();
        all.into_iter().partition(|p| match p.contact {
            None => true,
            Some(id) => people.iter().any(|k| k.id == id && home_shared(k, who)),
        })
    }

    /// The place `text` names, for `who`. Unknown names are looked up as
    /// addresses when the trip is in the real world, and saved when
    /// `learn`. A `Fictional` world never looks anything up, and neither
    /// does a home `who` may not know.
    pub(crate) async fn resolve(
        &self,
        text: &str,
        world: Option<PlaceKind>,
        learn: bool,
        who: &Asker,
    ) -> std::result::Result<Place, TravelError> {
        let t = clean_name(text.trim());
        let low = t.to_lowercase();
        let (all, private) = self.places_for(who).await;
        if t.is_empty()
            || matches!(
                low.as_str(),
                "here" | "where you are" | "where i am" | "current location" | "now"
            )
        {
            return self.where_she_is_for(&private).ok_or(TravelError::NoStart);
        }
        let unknown = |why: &str| TravelError::Unknown {
            place: t.clone(),
            why: why.to_string(),
        };
        if let Some(role) = role_of(&t) {
            return all
                .into_iter()
                .find(|p| p.is_her(role))
                .ok_or_else(|| unknown(""));
        }
        if let Some(name) = possessive_home(&t) {
            let people = self.contact_list().await.unwrap_or_default();
            let fold = |s: &str| oshi_core::text::fold_words(s).join(" ");
            let named: Vec<&oshi_store::Contact> = people
                .iter()
                .filter(|k| k.names().any(|n| fold(n) == fold(&name)))
                .collect();
            let homes = |k: &&oshi_store::Contact| {
                all.iter()
                    .find(|p| p.contact == Some(k.id) && p.role == Some(PlaceRole::Home))
                    .cloned()
            };
            if let Some(p) = named.iter().find_map(homes) {
                return Ok(p);
            }
            // Someone they know of, with no home she may tell them about.
            if let Some(k) = named.iter().find(|k| reach(k, who) != Reach::Hidden) {
                return Err(TravelError::Home(clean_name(&k.name)));
            }
            // Someone they may not know of: like any place she does not
            // know, and the name is never looked up.
            if !named.is_empty() {
                return Err(unknown(""));
            }
        }
        if let Some(p) = places_mod::find(&all, &t) {
            return Ok(p.clone());
        }
        if places_mod::find_by_name(&private, &t).is_some() {
            return Err(unknown(""));
        }
        let scenes = self.scenes();
        if let Some(p) = crate::whereabouts::scene_for(&t, &scenes)
            .and_then(|s| s.place.as_deref())
            .and_then(|id| all.iter().find(|p| p.id == id))
        {
            return Ok(p.clone());
        }
        if world == Some(PlaceKind::Fictional) || self.config().travel.router().is_none() {
            return Err(unknown(""));
        }
        let found = self
            .geocode(&t)
            .await
            .map_err(|e| unknown(&format!(" and could not look it up ({})", e.message)))?;
        let m = found.into_iter().next().ok_or_else(|| unknown(""))?;
        let name = {
            let n = t
                .trim_start_matches("the ")
                .trim_start_matches("The ")
                .trim();
            truncate_chars(if n.is_empty() { &m.name } else { n }, 80)
        };
        let mut p = Place {
            id: String::new(),
            name,
            kind: PlaceKind::Real,
            role: None,
            contact: None,
            address: truncate_chars(&m.address, 200),
            lat: Some(m.lat),
            lon: Some(m.lon),
            x: None,
            y: None,
            learned: true,
        };
        let learned = all.iter().chain(&private).filter(|p| p.learned).count();
        if learn && learned < MAX_LEARNED {
            match self.new_place_id(None, &p.name) {
                Ok(id) => {
                    p.id = id;
                    if let Err(e) = save(&self.places_dir(), &p) {
                        tracing::warn!(error = %e, "could not save a place she was told");
                        p.id = String::new();
                    } else {
                        tracing::info!(place = %p.id, "saved a place she was told about");
                    }
                }
                Err(e) => tracing::debug!(error = %e, "no id for a place"),
            }
        }
        Ok(p)
    }

    // ---- trips --------------------------------------------------------------

    /// Ways from one place to another and their times, for `means`, with
    /// the places `who` may know of.
    pub async fn journey(
        &self,
        req: TripRequest,
        who: &Asker,
    ) -> std::result::Result<Journey, TravelError> {
        let from = self
            .resolve(req.from.as_deref().unwrap_or(""), None, req.learn, who)
            .await?;
        let to = self
            .resolve(&req.to, Some(from.kind), req.learn, who)
            .await?;
        self.journey_between(&from, &to, &req, true).await
    }

    /// Ways between two places. Without `lookups` real trips use a kept
    /// route or the guess from the distance, with no request.
    pub(crate) async fn journey_between(
        &self,
        from: &Place,
        to: &Place,
        req: &TripRequest,
        lookups: bool,
    ) -> std::result::Result<Journey, TravelError> {
        let worlds = || TravelError::Worlds {
            from: from.name.clone(),
            to: to.name.clone(),
        };
        let (a, b) = (
            from.point().ok_or_else(worlds)?,
            to.point().ok_or_else(worlds)?,
        );
        let straight = geo::straight_m(a, b).ok_or_else(worlds)?;
        if (!from.id.is_empty() && from.id == to.id) || straight < 1.0 {
            return Err(TravelError::Same(to.name.clone()));
        }
        let now = self.now();
        let depart = req.depart_at.filter(|t| *t > now).unwrap_or(now);
        let mut allowed = oshi_travel::available(&req.means);
        let mut note = None;
        if let Some(m) = req.mode {
            if allowed.contains(&m) {
                allowed = vec![m];
            } else {
                note = Some(format!(
                    "You cannot go {}; these are the ways you have.",
                    m.phrase()
                ));
            }
        }
        let router = self.config().travel.router().is_some();
        let (source, options) = match (point_of(from), point_of(to)) {
            (Some(_), Some(_)) if !router => (Source::Estimate, route::estimates(straight)),
            (Some(pa), Some(pb)) => {
                match self
                    .plan(pa, pb, depart, allowed.contains(&Mode::Transit), lookups)
                    .await
                {
                    // Ways the router left out are too long or impossible.
                    Ok(plan) => (Source::Router, routed(&plan, depart)),
                    Err(e) => {
                        tracing::debug!(error = %e, "route lookup failed; guessing");
                        note.get_or_insert(format!("Could not look the route up ({}).", e.message));
                        (Source::Estimate, route::estimates(straight))
                    }
                }
            }
            _ => (Source::Board, route::estimates(straight)),
        };
        let mut options = route::keep(options, &allowed);
        if source == Source::Board {
            for o in &mut options {
                o.estimate = false;
            }
        }
        let pick = route::pick(&options, &req.means);
        Ok(Journey {
            from: Endpoint::of(from),
            to: Endpoint::of(to),
            depart_at: depart,
            source,
            straight_m: straight.round().min(u32::MAX as f64) as u32,
            options,
            pick,
            note,
        })
    }

    /// The trip between two scenes in novel mode, when their places are
    /// apart and it takes at least `travel.novel_min_minutes`.
    pub(crate) async fn scene_trip(
        &self,
        from_scene: &str,
        to_scene: &str,
        means: TravelMeans,
        together: bool,
    ) -> Option<Trip> {
        let place = |s: &str| {
            self.scene(s)
                .and_then(|s| s.place)
                .and_then(|p| self.place(&p))
        };
        let (a, b) = (place(from_scene)?, place(to_scene)?);
        if a.id == b.id {
            return None;
        }
        let req = TripRequest {
            from: None,
            to: String::new(),
            mode: None,
            depart_at: None,
            means,
            learn: false,
        };
        let j = self.journey_between(&a, &b, &req, true).await.ok()?;
        let o = j.chosen()?;
        let now = self.now();
        let arrive = now + Duration::minutes(o.minutes as i64);
        let min = self.config().travel.novel_min_minutes as i64;
        if arrive - now < Duration::minutes(min) {
            return None;
        }
        Some(Trip {
            from: from_scene.to_string(),
            to: to_scene.to_string(),
            mode: o.mode,
            depart: now,
            arrive,
            together,
        })
    }

    /// Minutes and the way to walk from one scene to another without any
    /// lookup: the board, or a guess for real places. For the picker.
    pub(crate) fn scene_distance(
        &self,
        from_scene: &str,
        to_scene: &str,
    ) -> Option<(Mode, u32, bool)> {
        let place = |s: &str| {
            self.scene(s)
                .and_then(|s| s.place)
                .and_then(|p| self.place(&p))
        };
        let (a, b) = (place(from_scene)?, place(to_scene)?);
        if a.id == b.id {
            return None;
        }
        let straight = geo::straight_m(a.point()?, b.point()?)?;
        let options = route::keep(
            route::estimates(straight),
            &oshi_travel::available(&TravelMeans::ON_FOOT),
        );
        let mode = route::pick(&options, &TravelMeans::ON_FOOT)?;
        let o = options.iter().find(|o| o.mode == mode)?;
        Some((mode, o.minutes, a.kind == PlaceKind::Real))
    }

    // ---- what she sees --------------------------------------------------------

    /// `travel_time`, naming the places she knows that `who` may hear of.
    pub(crate) async fn travel_tool(&self, who: &Asker) -> ToolSpec {
        let means = self.config().character.travel;
        let modes: Vec<&str> = oshi_travel::available(&means)
            .into_iter()
            .map(Mode::as_str)
            .collect();
        let known = self
            .places_for(who)
            .await
            .0
            .into_iter()
            .filter(|p| p.contact.is_none() || p.role == Some(PlaceRole::Home))
            .take(MAX_IN_TOOL)
            .map(|p| match (p.role, p.contact.is_some()) {
                (Some(PlaceRole::Home), false) => format!("home ({})", p.name),
                (Some(PlaceRole::Work), _) => format!("work ({})", p.name),
                _ => p.name,
            })
            .collect::<Vec<_>>();
        let known = if known.is_empty() {
            String::new()
        } else {
            format!(" Places you know: {}.", known.join("; "))
        };
        ToolSpec {
            name: TRAVEL_TIME.into(),
            description: format!(
                "Look up how long it takes to get somewhere and the ways you can go. Use it whenever someone asks how far a place is, how long it takes or how you would get there, and answer from its result instead of guessing.{known}"
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "to": {"type": "string", "description": "Where to: a place you know, or a name or address with its town"},
                    "from": {"type": "string", "description": "Where from; leave it out to start where you are now"},
                    "mode": {"type": "string", "enum": modes, "description": "Only this way of travelling"},
                    "depart_at": {"type": "string", "description": "HH:MM, only when leaving later than now"}
                },
                "required": ["to"]
            }),
            owner: ToolOwner::Engine,
            feature: Some(feature::TRAVEL.into()),
        }
    }

    /// Runs `travel_time` for `who` and returns what she reads.
    pub(crate) async fn travel_call(&self, args: &serde_json::Value, who: &Asker) -> String {
        let s = |k: &str| {
            args.get(k)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        let Some(to) = s("to") else {
            return "Say where to.".into();
        };
        let tz = self.config().character.tz();
        let now = self.now();
        let req = TripRequest {
            from: s("from"),
            to,
            mode: s("mode").as_deref().and_then(Mode::parse),
            depart_at: s("depart_at").and_then(|t| crate::whereabouts::parse_until(&t, now, tz)),
            means: self.config().character.travel,
            learn: true,
        };
        match self.journey(req, who).await {
            Ok(j) => {
                let mut text = route::text(&j, tz);
                if let Some(n) = &j.note {
                    text = format!("{n}\n{text}");
                }
                text
            }
            Err(e) => e.sentence(),
        }
    }

    /// Where she lives and how she gets around, for "Right now".
    pub(crate) fn getting_around(&self) -> String {
        let means = self.config().character.travel;
        let home = match self.role_place(PlaceRole::Home) {
            Some(h) if h.kind == PlaceKind::Real && !h.address.trim().is_empty() => {
                format!("You live at {}. ", h.address.trim())
            }
            Some(h) => format!("Your home is {}. ", h.name),
            None => String::new(),
        };
        format!("{home}{}", oshi_travel::means_sentence(&means))
    }
}
