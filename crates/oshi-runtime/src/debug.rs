//! Debug mode in the engine (`logging.debug`): the writer that stores
//! entries off the hot path, the masking every entry passes on its way,
//! and the `logs/debug-<date>.jsonl` files.
//!
//! Entries reach the writer through a bounded channel. The writer masks
//! each one once and writes the same masked entry to the table and to the
//! file, so neither can hold a key the other hid. Old entries go after
//! `logging.debug_days`, and the oldest go first while the table or the
//! files take more than `logging.debug_max_mb`.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use chrono::{DateTime, Duration, NaiveDate, Utc};
use oshi_core::config::{EngineConfig, LoggingConfig};
use oshi_core::debug::{DebugEntry, DebugLog, DebugScope, kind};
use oshi_core::env::EnvVars;
use oshi_core::ids::{ChatId, UserId};
use oshi_core::paths::DataPaths;
use oshi_core::time::SharedClock;
use oshi_core::{Error, Result};
use oshi_store::debug_log::{self, DebugDb, DebugQuery};
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};

use crate::Engine;

/// Entries waiting for the writer; more are dropped and counted.
const CHANNEL: usize = 4096;
/// Entries the writer stores in one transaction.
const BATCH: usize = 256;
/// Entries between two checks of the size cap.
const PRUNE_EVERY: usize = 500;
const MASK: &str = "••••";

// ---- masking --------------------------------------------------------------

/// Keys whose values are secrets wherever they appear in a body.
fn secret_key(k: &str) -> bool {
    let k = k.to_ascii_lowercase().replace('-', "_");
    matches!(
        k.as_str(),
        "api_key"
            | "apikey"
            | "x_api_key"
            | "authorization"
            | "proxy_authorization"
            | "password"
            | "passwd"
            | "pass"
            | "secret"
            | "client_secret"
            | "token"
            | "access_token"
            | "refresh_token"
            | "id_token"
            | "bot_token"
            | "session"
            | "session_key"
            | "cookie"
            | "set_cookie"
            | "code"
            | "link_code"
            | "invite"
            | "invite_code"
            | "setup_code"
            | "signature"
            | "sig"
            | "private_key"
    ) || k.ends_with("_token")
        || k.ends_with("_password")
        || k.ends_with("_secret")
        || k.ends_with("_api_key")
}

struct Pattern {
    re: Regex,
    with: &'static str,
}

/// Secrets recognised by their shape in any text.
static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    let p = |re: &str, with: &'static str| Pattern {
        re: Regex::new(re).expect("debug mask pattern"),
        with,
    };
    vec![
        // PEM private keys
        p(
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----",
            "-----PRIVATE KEY ••••-----",
        ),
        // Engine API keys and login sessions: oshi_<prefix>_<secret>
        p(r"\boshi_([0-9a-f]{12})_[0-9A-Za-z_-]{8,}", "oshi_${1}_••••"),
        // Authorization header values. Plain words after "basic" or
        // "token" in prose stay; a header line or a bearer value goes.
        p(
            r#"(?i)\b(authorization|proxy-authorization)(["']?\s*[:=]\s*["']?)[^"'\r\n,}]+"#,
            "${1}${2}••••",
        ),
        p(r"(?i)\b(bearer)\s+[A-Za-z0-9._~+/=-]{16,}", "${1} ••••"),
        // OpenAI, OpenRouter, Anthropic style keys
        p(r"\bsk-[A-Za-z0-9_-]{12,}", "sk-••••"),
        // Google API keys
        p(r"\bAIza[0-9A-Za-z_-]{30,}", "AIza••••"),
        // GitHub and Slack tokens
        p(r"\bgh[pousr]_[A-Za-z0-9]{20,}", "gh_••••"),
        p(r"\bxox[abprs]-[A-Za-z0-9-]{10,}", "xox-••••"),
        // Telegram bot tokens, also inside /bot<token>/ in API paths
        p(r"\d{6,12}:[A-Za-z0-9_-]{30,}", "••••"),
        // user:password@ in URLs
        p(
            r"(?i)\b([a-z][a-z0-9+.-]*://[^\s:/@]+):[^\s@/]+@",
            "${1}:••••@",
        ),
        // query parameters that carry keys, tokens, signatures and codes
        p(
            r"(?i)([?&](?:token|access_token|api_key|apikey|key|sig|signature|password|pass|secret|code|invite|auth|start)=)[^&#\s'\x22<>]+",
            "${1}••••",
        ),
        // signed file URLs: <id>.<expires>.<mac>
        p(r"\.(\d{9,12})\.[0-9a-f]{32}\b", ".${1}.••••"),
        // her schedule feed: /v1/calendar/her/<token>.ics
        p(r"(/calendar/her/)[^/\s'\x22?#]+", "${1}••••"),
        // link codes typed in a chat or passed to a bot
        p(r"(?i)(/(?:link|start)(?:@\w+)?\s+)\S+", "${1}••••"),
        // invite links of the web chat
        p(r"(?i)(#signup/)[A-Za-z0-9-]+", "${1}••••"),
        // setup code lines
        p(r"(?i)(setup code[:\s]+)[A-Za-z0-9-]{8,9}\b", "${1}••••"),
    ]
});

/// `text` with every secret it holds masked: the values in `known`, and
/// keys, tokens, codes and passwords recognised by their shape.
pub fn mask_text(text: &str, known: &[String]) -> String {
    let mut out = text.to_string();
    for s in known {
        if s.chars().count() >= 6 && out.contains(s.as_str()) {
            out = out.replace(s.as_str(), MASK);
        }
    }
    for p in PATTERNS.iter() {
        if p.re.is_match(&out) {
            out = p.re.replace_all(&out, p.with).into_owned();
        }
    }
    out
}

/// Masks every string in `v`, and the whole value of secret keys and of
/// `headers` objects.
pub fn mask_value(v: &mut Value, known: &[String]) {
    match v {
        Value::String(s) => {
            let masked = mask_text(s, known);
            if masked != *s {
                *s = masked;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|x| mask_value(x, known)),
        Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                if secret_key(k) {
                    blank(val);
                } else if k.eq_ignore_ascii_case("headers") && val.is_object() {
                    if let Value::Object(h) = val {
                        h.values_mut().for_each(blank);
                    }
                } else {
                    mask_value(val, known);
                }
            }
        }
        _ => {}
    }
}

/// Replaces every non-empty string inside `v` with the mask.
fn blank(v: &mut Value) {
    match v {
        Value::String(s) if !s.is_empty() => *s = MASK.into(),
        Value::Array(items) => items.iter_mut().for_each(blank),
        Value::Object(map) => map.values_mut().for_each(blank),
        _ => {}
    }
}

/// The summary and body of an entry, masked.
pub fn mask_entry(e: &mut DebugEntry, known: &[String]) {
    e.summary = mask_text(&e.summary, known);
    mask_value(&mut e.body, known);
}

/// Secret values from the config: provider keys, the keys `api_key_env`
/// names, and extra provider headers.
pub fn known_secrets(cfg: &EngineConfig, env: &EnvVars) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in cfg.llm.providers.values() {
        out.extend(p.resolve_api_key_in(env));
        out.extend(p.api_key.clone().filter(|k| !k.is_empty()));
        out.extend(p.headers.values().filter(|v| !v.is_empty()).cloned());
    }
    out
}

/// Every known secret once, longer first, so a key that contains another
/// is masked whole.
fn merge_secrets(lists: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = lists
        .values()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out.sort_by_key(|s| std::cmp::Reverse(s.len()));
    out
}

// ---- files ----------------------------------------------------------------

/// `debug-<date>.jsonl`, then `debug-<date>.2.jsonl` and on when a part is full.
fn file_name(date: NaiveDate, part: u32) -> String {
    if part <= 1 {
        format!("debug-{date}.jsonl")
    } else {
        format!("debug-{date}.{part}.jsonl")
    }
}

/// The date and part of a debug file name.
fn parse_name(name: &str) -> Option<(NaiveDate, u32)> {
    let rest = name.strip_prefix("debug-")?.strip_suffix(".jsonl")?;
    let (date, part) = match rest.split_once('.') {
        Some((d, p)) => (d, p.parse().ok()?),
        None => (rest, 1),
    };
    Some((NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?, part))
}

/// Debug files in `dir`, oldest first, with their sizes.
pub fn debug_files(dir: &Path) -> Vec<(PathBuf, NaiveDate, u32, u64)> {
    let mut out: Vec<(PathBuf, NaiveDate, u32, u64)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let (date, part) = parse_name(&name)?;
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            Some((e.path(), date, part, size))
        })
        .collect();
    out.sort_by_key(|f| (f.1, f.2));
    out
}

/// What the writer and the routes share.
pub(crate) struct Shared {
    /// Known secret values by where they come from: `config`, `calendars`,
    /// `modules`.
    pub secrets: RwLock<BTreeMap<String, Vec<String>>>,
    pub days: std::sync::atomic::AtomicU32,
    pub max_bytes: std::sync::atomic::AtomicU64,
    /// The writer and a purge or clear take turns on the files.
    pub files: Mutex<()>,
    pub dir: PathBuf,
    pub clock: SharedClock,
    /// Her last day whose plan went to the log.
    pub day_noted: Mutex<Option<NaiveDate>>,
}

impl Shared {
    fn max_bytes(&self) -> u64 {
        self.max_bytes
            .load(std::sync::atomic::Ordering::Relaxed)
            .max(1 << 20)
    }

    fn days(&self) -> i64 {
        self.days.load(std::sync::atomic::Ordering::Relaxed).max(1) as i64
    }

    /// Parts stay small next to the cap, so the oldest one can go.
    fn part_limit(&self) -> u64 {
        (self.max_bytes() / 8).max(64 * 1024)
    }

    fn append(&self, batch: &[DebugEntry]) {
        let Ok(_files) = self.files.lock() else {
            return;
        };
        let mut by_date: BTreeMap<NaiveDate, Vec<&DebugEntry>> = BTreeMap::new();
        for e in batch {
            by_date.entry(e.at.date_naive()).or_default().push(e);
        }
        let existing = debug_files(&self.dir);
        for (date, entries) in by_date {
            let mut lines = String::new();
            for e in entries {
                if let Ok(l) = serde_json::to_string(e) {
                    lines.push_str(&l);
                    lines.push('\n');
                }
            }
            let last = existing
                .iter()
                .filter(|f| f.1 == date)
                .map(|f| (f.2, f.3))
                .max();
            let part = match last {
                Some((p, size)) if size + lines.len() as u64 > self.part_limit() && size > 0 => {
                    p + 1
                }
                Some((p, _)) => p,
                None => 1,
            };
            let path = self.dir.join(file_name(date, part));
            if let Err(e) = append_to(&path, lines.as_bytes()) {
                tracing::warn!(file = %path.display(), error = %e, "could not write the debug file");
            }
        }
    }

    /// Files older than the age cap, then the oldest while over the size cap.
    fn prune_files(&self, now: DateTime<Utc>) -> usize {
        let Ok(_files) = self.files.lock() else {
            return 0;
        };
        let oldest = (now - Duration::days(self.days())).date_naive();
        let mut files = debug_files(&self.dir);
        let mut removed = 0;
        files.retain(|f| {
            if f.1 < oldest && std::fs::remove_file(&f.0).is_ok() {
                removed += 1;
                return false;
            }
            true
        });
        let mut total: u64 = files.iter().map(|f| f.3).sum();
        for f in &files {
            if total <= self.max_bytes() {
                break;
            }
            if std::fs::remove_file(&f.0).is_ok() {
                total = total.saturating_sub(f.3);
                removed += 1;
            }
        }
        removed
    }

    /// Rewrites the files without the lines about these people and chats.
    fn purge_files(&self, users: &[UserId], chats: &[ChatId]) -> usize {
        let Ok(_files) = self.files.lock() else {
            return 0;
        };
        let mut removed = 0;
        for (path, ..) in debug_files(&self.dir) {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let mut kept = String::with_capacity(text.len());
            let mut n = 0;
            for line in text.lines() {
                let about = serde_json::from_str::<DebugEntry>(line).is_ok_and(|e| {
                    e.user_id.is_some_and(|u| users.contains(&u))
                        || e.chat_id.is_some_and(|c| chats.contains(&c))
                });
                if about {
                    n += 1;
                } else {
                    kept.push_str(line);
                    kept.push('\n');
                }
            }
            if n == 0 {
                continue;
            }
            let res = if kept.is_empty() {
                std::fs::remove_file(&path)
            } else {
                oshi_core::paths::write_atomic(&path, kept.as_bytes())
                    .map_err(|e| std::io::Error::other(e.to_string()))
            };
            match res {
                Ok(()) => removed += n,
                Err(e) => {
                    tracing::warn!(file = %path.display(), error = %e, "could not purge the debug file")
                }
            }
        }
        removed
    }

    fn clear_files(&self) -> usize {
        let Ok(_files) = self.files.lock() else {
            return 0;
        };
        debug_files(&self.dir)
            .into_iter()
            .filter(|f| std::fs::remove_file(&f.0).is_ok())
            .count()
    }
}

fn append_to(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let new = !path.exists();
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    if new {
        let _ = oshi_core::paths::make_private(path, false);
    }
    f.write_all(bytes)
}

// ---- the writer -----------------------------------------------------------

/// The debug log of one engine.
pub(crate) struct DebugState {
    pub log: DebugLog,
    pub db: Option<DebugDb>,
    pub shared: Arc<Shared>,
}

impl DebugState {
    /// Opens the debug database and starts the writer. Debug mode stays
    /// off until `cfg.debug`. Without a database nothing is collected.
    pub fn start(paths: &DataPaths, clock: SharedClock, cfg: &LoggingConfig) -> Self {
        let log = DebugLog::new(clock.clone());
        let shared = Arc::new(Shared {
            secrets: RwLock::new(BTreeMap::new()),
            days: std::sync::atomic::AtomicU32::new(cfg.debug_days),
            max_bytes: std::sync::atomic::AtomicU64::new(cfg.debug_max_mb.saturating_mul(1 << 20)),
            files: Mutex::new(()),
            dir: paths.logs_dir(),
            clock,
            day_noted: Mutex::new(None),
        });
        let db = match DebugDb::open(&paths.debug_db()) {
            Ok(db) => Some(db),
            Err(e) => {
                tracing::warn!(error = %e, "cannot open the debug log; debug mode will record nothing");
                None
            }
        };
        if let Some(db) = &db {
            let (tx, rx) = sync_channel(CHANNEL);
            let (db, s) = (db.clone(), shared.clone());
            match std::thread::Builder::new()
                .name("oshi-debug".into())
                .spawn(move || writer(db, s, rx))
            {
                Ok(_) => log.connect(tx),
                Err(e) => tracing::warn!(error = %e, "cannot start the debug writer"),
            }
        }
        log.set_on(cfg.debug);
        Self { log, db, shared }
    }

    /// A saved config: switch, caps and the secrets to mask.
    pub fn apply(&self, cfg: &EngineConfig, env: &EnvVars) {
        let was = self.log.is_on();
        if let Ok(mut s) = self.shared.secrets.write() {
            s.insert("config".into(), known_secrets(cfg, env));
        }
        self.shared
            .days
            .store(cfg.logging.debug_days, std::sync::atomic::Ordering::Relaxed);
        self.shared.max_bytes.store(
            cfg.logging.debug_max_mb.saturating_mul(1 << 20),
            std::sync::atomic::Ordering::Relaxed,
        );
        self.log.set_on(cfg.logging.debug);
        if was != cfg.logging.debug {
            tracing::info!(on = cfg.logging.debug, "debug mode");
            // On: the first entry says so. Off: nothing more is written.
            if let Some(d) = self.log.when_on() {
                d.record(
                    kind::DEBUG,
                    None,
                    None,
                    "debug mode on",
                    json!({ "days": cfg.logging.debug_days, "max_mb": cfg.logging.debug_max_mb }),
                );
            }
        }
    }
}

fn writer(db: DebugDb, shared: Arc<Shared>, rx: Receiver<DebugEntry>) {
    let mut since_prune = 0usize;
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        while batch.len() < BATCH {
            match rx.try_recv() {
                Ok(e) => batch.push(e),
                Err(_) => break,
            }
        }
        let known = shared
            .secrets
            .read()
            .map(|s| merge_secrets(&s))
            .unwrap_or_default();
        for e in &mut batch {
            mask_entry(e, &known);
        }
        if let Err(e) = db.call_blocking(|c| debug_log::insert_all(c, &mut batch)) {
            tracing::warn!(error = %e, "could not store debug entries");
        }
        shared.append(&batch);
        since_prune += batch.len();
        if since_prune >= PRUNE_EVERY {
            since_prune = 0;
            prune(&db, &shared);
        }
    }
}

fn prune(db: &DebugDb, shared: &Shared) -> usize {
    let now = shared.clock.now();
    let before = now - Duration::days(shared.days());
    let max = shared.max_bytes() as i64;
    let rows = db
        .call_blocking(|c| debug_log::prune(c, before, max))
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "could not prune the debug log");
            0
        });
    rows + shared.prune_files(now)
}

// ---- for the routes -------------------------------------------------------

/// `GET /v1/debug`.
#[derive(Debug, Clone, Serialize)]
pub struct DebugStatus {
    pub enabled: bool,
    /// The switch comes from the env file.
    pub locked: bool,
    pub days: u32,
    pub max_mb: u64,
    pub entries: i64,
    /// What the stored entries take, as the size cap counts them.
    pub bytes: i64,
    /// The database file on disk.
    pub db_bytes: u64,
    pub files: usize,
    pub files_bytes: u64,
    pub oldest: Option<DateTime<Utc>>,
    pub newest: Option<DateTime<Utc>>,
    /// Entries lost because the writer could not keep up, since start.
    pub dropped: u64,
    /// Where the files are.
    pub dir: String,
    pub groups: Vec<(String, i64)>,
}

/// One page of the list: summaries with the size of each body.
#[derive(Debug, Clone, Serialize)]
pub struct DebugRow {
    #[serde(flatten)]
    pub entry: DebugEntry,
    pub bytes: i64,
}

impl Engine {
    pub fn debug_log(&self) -> DebugLog {
        self.inner.debug.log.clone()
    }

    /// A scope for work about one chat or person.
    pub(crate) fn debug_scope(
        &self,
        user: Option<UserId>,
        chat: Option<ChatId>,
        job: impl Into<String>,
    ) -> DebugScope {
        DebugScope {
            user_id: user,
            chat_id: chat,
            job: Some(job.into()),
            log: Some(self.inner.debug.log.clone()),
        }
    }

    /// Puts a job in the queue. In debug mode the entry says why, what the
    /// delay came from (`detail`) and whether it merged into a waiting job.
    pub(crate) fn queue(
        &self,
        job: crate::scheduler::Job,
        why: &str,
        detail: impl FnOnce() -> Value,
    ) {
        self.queue_for(None, job, why, detail)
    }

    /// [`Self::queue`] for a job about `user`, which a reply job does not name.
    pub(crate) fn queue_for(
        &self,
        user: Option<UserId>,
        job: crate::scheduler::Job,
        why: &str,
        detail: impl FnOnce() -> Value,
    ) {
        use crate::scheduler::Pushed;
        let now = self.now();
        let Some(d) = self.inner.debug.log.when_on().cloned() else {
            self.inner.scheduler.push(job);
            return;
        };
        let mut body = job.debug_json(now);
        let (chat, name) = (job.chat_id, job.kind_name());
        let user = user
            .or(job.user())
            .or_else(|| chat.and_then(|c| self.session_user(c)));
        let wait = (job.not_before - now).num_milliseconds().max(0) as f64 / 1000.0;
        body["why"] = json!(why);
        body["detail"] = detail();
        let (k, summary) = match self.inner.scheduler.push(job) {
            Pushed::Added => (kind::QUEUED, format!("{name} queued in {wait:.1} s: {why}")),
            Pushed::Merged(into) => {
                body["merged_into"] = into.debug_json(now);
                (
                    kind::MERGED,
                    format!("{name} merged into the waiting {}: {why}", into.kind_name()),
                )
            }
            Pushed::Replaced(old) => {
                body["replaced"] = old.debug_json(now);
                (
                    kind::QUEUED,
                    format!(
                        "{name} queued in {wait:.1} s, in place of a waiting {}: {why}",
                        old.kind_name()
                    ),
                )
            }
            Pushed::WaitsForCheckBack(cb) => {
                body["waits_for"] = cb.debug_json(now);
                (
                    kind::MERGED,
                    format!("{name} waits for the promised check-back: {why}"),
                )
            }
        };
        d.record(k, user, chat, summary, body);
    }

    /// Secret values the engine does not hold in its config, such as the
    /// settings modules keep. Replaces what `source` gave before.
    pub fn set_debug_secrets(&self, source: &str, values: Vec<String>) {
        if let Ok(mut s) = self.inner.debug.shared.secrets.write() {
            s.insert(source.to_string(), values);
        }
    }

    /// Calendar passwords and calendar links (a Google secret address is
    /// a password in a URL), read again after a calendar is saved.
    pub(crate) async fn refresh_calendar_secrets(&self) {
        let list = self
            .inner
            .db
            .call(|c| oshi_store::calendar::list_sources(c, None))
            .await
            .unwrap_or_default();
        let mut values = Vec::new();
        for c in list {
            values.push(c.secret);
            if c.kind == "ics" {
                values.push(c.url);
            }
        }
        self.set_debug_secrets("calendars", values);
    }

    /// The person of a chat with an open session.
    fn session_user(&self, chat: ChatId) -> Option<UserId> {
        self.inner
            .sessions
            .lock()
            .ok()
            .and_then(|s| s.get(&chat).and_then(|s| s.chat.user_id))
    }

    /// Who a job is about, for its debug entries: the person it names, or
    /// the person of its chat.
    pub(crate) async fn job_user(&self, job: &crate::scheduler::Job) -> Option<UserId> {
        if let Some(u) = job.user() {
            return Some(u);
        }
        let chat = job.chat_id?;
        if let Some(u) = self.session_user(chat) {
            return Some(u);
        }
        self.inner
            .db
            .call(move |c| oshi_store::chats::get(c, &chat))
            .await
            .ok()
            .flatten()
            .and_then(|c| c.user_id)
    }

    fn debug_db(&self) -> Result<DebugDb> {
        self.inner
            .debug
            .db
            .clone()
            .ok_or_else(|| Error::unavailable("the debug log could not be opened"))
    }

    pub async fn debug_status(&self) -> Result<DebugStatus> {
        let cfg = self.config().logging;
        let db = self.debug_db()?;
        let (stats, groups) = db
            .call(|c| {
                Ok((
                    debug_log::stats(c)?,
                    debug_log::group_counts(c, &DebugQuery::default())?,
                ))
            })
            .await?;
        let files = debug_files(&self.inner.debug.shared.dir);
        Ok(DebugStatus {
            enabled: self.inner.debug.log.is_on(),
            locked: self.locked_settings().contains_key("logging.debug"),
            days: cfg.debug_days,
            max_mb: cfg.debug_max_mb,
            entries: stats.entries,
            bytes: stats.bytes,
            db_bytes: db.file_bytes(),
            files: files.len(),
            files_bytes: files.iter().map(|f| f.3).sum(),
            oldest: stats.oldest,
            newest: stats.newest,
            dropped: self.inner.debug.log.dropped(),
            dir: self.inner.debug.shared.dir.display().to_string(),
            groups,
        })
    }

    /// Entries newest first, without bodies, and the counts per group for
    /// the same filters.
    pub async fn debug_entries(
        &self,
        q: DebugQuery,
    ) -> Result<(Vec<DebugRow>, Vec<(String, i64)>)> {
        let db = self.debug_db()?;
        db.call(move |c| {
            let rows = debug_log::list(c, &q)?
                .into_iter()
                .map(|(entry, bytes)| DebugRow { entry, bytes })
                .collect();
            Ok((rows, debug_log::group_counts(c, &q)?))
        })
        .await
    }

    pub async fn debug_entry(&self, id: i64) -> Result<Option<DebugEntry>> {
        self.debug_db()?.call(move |c| debug_log::get(c, id)).await
    }

    /// Deletes every entry, in the table and in the files.
    pub async fn debug_clear(&self) -> Result<usize> {
        let n = self.debug_db()?.call(|c| debug_log::clear(c)).await?;
        let shared = self.inner.debug.shared.clone();
        tokio::task::spawn_blocking(move || shared.clear_files())
            .await
            .map_err(|e| Error::internal(e.to_string()))?;
        tracing::info!(n, "debug log cleared");
        Ok(n)
    }

    /// Deletes the entries about these people and chats, in the table and
    /// in the files.
    pub(crate) async fn debug_purge(&self, users: Vec<UserId>, chats: Vec<ChatId>) -> usize {
        let Ok(db) = self.debug_db() else {
            return 0;
        };
        let (u, c) = (users.clone(), chats.clone());
        let rows = db
            .call(move |conn| debug_log::purge(conn, &u, &c))
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "could not purge the debug log");
                0
            });
        let shared = self.inner.debug.shared.clone();
        let lines = tokio::task::spawn_blocking(move || shared.purge_files(&users, &chats))
            .await
            .unwrap_or(0);
        rows.max(lines)
    }

    /// Applies the age and size caps now and returns the entries and
    /// files removed. The writer does it as it goes; the life tick calls
    /// this so old entries go while debug mode is off.
    pub async fn debug_prune(&self) -> usize {
        let Ok(db) = self.debug_db() else {
            return 0;
        };
        let shared = self.inner.debug.shared.clone();
        let n = tokio::task::spawn_blocking(move || prune(&db, &shared))
            .await
            .unwrap_or(0);
        if n > 0 {
            tracing::debug!(n, "old debug entries removed");
        }
        n
    }

    /// On the life tick, once a day in debug mode: her plan for today and
    /// what became of each block of her week (where the jitter put it,
    /// whether the skip roll or a holiday left it out).
    pub(crate) fn debug_day(&self, now: DateTime<Utc>) {
        let Some(d) = self.inner.debug.log.when_on() else {
            return;
        };
        let life = self.life();
        let today = now.with_timezone(&life.timezone()).date_naive();
        {
            let Ok(mut noted) = self.inner.debug.shared.day_noted.lock() else {
                return;
            };
            if *noted == Some(today) {
                return;
            }
            *noted = Some(today);
        }
        let plan = life.day_plan(today);
        let tz = life.timezone();
        let line = plan
            .blocks
            .iter()
            .map(|b| format!("{} {}", b.start.with_timezone(&tz).format("%H:%M"), b.label))
            .collect::<Vec<_>>()
            .join(", ");
        d.record(
            kind::DAY,
            None,
            None,
            format!("her day {today}: {line}"),
            serde_json::to_value(&plan).unwrap_or_default(),
        );
        let week = life.week_on(today);
        if !week.is_empty() {
            let skipped: Vec<&str> = week
                .iter()
                .filter(|b| b.skipped || b.holiday)
                .map(|b| b.id.as_str())
                .collect();
            d.record(
                kind::BLOCK,
                None,
                None,
                format!(
                    "{} blocks of her week on {today}{}",
                    week.len(),
                    if skipped.is_empty() {
                        String::new()
                    } else {
                        format!(", left out: {}", skipped.join(", "))
                    }
                ),
                json!({ "date": today, "blocks": week }),
            );
        }
    }

    /// Turns debug mode on or off through the settings, so it stays that
    /// way after a restart.
    pub async fn set_debug(&self, on: bool) -> Result<crate::ConfigApplied> {
        let mut cfg = self.config();
        cfg.logging.debug = on;
        self.apply_config(cfg).await
    }
}
