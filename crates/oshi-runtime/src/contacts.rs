//! Contacts: every person she knows. Users have one each, with the same id
//! as the user, holding what she feels about them and her notes; people
//! who exist only in her life are contacts without a user
//! (`oshi_store::contacts`).
//!
//! What a contact shows depends on who asks. The owner, the person
//! themselves and the person who told her about someone see everything.
//! Anyone else hears what she would say about a friend: the name, who
//! they are to her, how she knows them, where her own people live and her
//! plans with them, never her notes or memories. People she learned about
//! in someone else's chats are not found at all.

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::feature;
use oshi_core::ids::{ChatId, ContactId, MemoryId, UserId};
use oshi_core::platform::{ChatKind, Platform};
use oshi_core::text::{clean_name, fold_words, truncate_chars};
use oshi_core::tool::{ToolOwner, ToolSpec};
use oshi_core::user::{User, UserRole};
use oshi_core::{Error, Result};
use oshi_memory::{PersonDraft, TranscriptLine};
use oshi_store::contacts::{self as store, Bond, Contact, ContactSource};
use oshi_store::{MemoryRecord, users};
use oshi_travel::{Place, PlaceRole};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;

use crate::Engine;
use crate::prompt::{describe_relationship, seen_at};

pub const LOOK_UP: &str = "look_up_person";
/// New people one consolidation may add at most.
const MAX_NEW: usize = 3;
/// Characters of her notes a card shows at most.
const CARD_NOTES: usize = 600;
/// Memories a card shows at most.
const CARD_MEMORIES: usize = 4;
/// Aliases a contact keeps at most.
const MAX_ALIASES: usize = 8;

/// An app she can reach someone on, from their accounts and logins.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct App {
    pub platform: Platform,
    /// Username or name on that app, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

/// When she last saw or talked to someone, and where or doing what.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Seen {
    pub at: DateTime<Utc>,
    /// The app, `novel` in person, or the title of what they did together.
    pub how: String,
}

/// One of her activities with someone.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlanBrief {
    pub id: oshi_core::ids::ActivityId,
    pub title: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// `planned`, `running`, `done` or `cancelled`.
    pub status: String,
}

/// An entry of a user's own calendar.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EventBrief {
    pub title: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub all_day: bool,
}

/// A contact with what is worked out from elsewhere.
#[derive(Debug, Clone, Serialize)]
pub struct ContactView {
    #[serde(flatten)]
    pub contact: Contact,
    /// The place they live at, when one is set.
    pub home: Option<Place>,
    pub apps: Vec<App>,
    pub last_talked: Option<Seen>,
    pub last_seen: Option<Seen>,
    /// Her plans with them that are not over.
    pub upcoming: Vec<PlanBrief>,
    /// What they did together lately, newest first.
    pub recent: Vec<PlanBrief>,
    /// The next entries of a user's calendar.
    pub events: Vec<EventBrief>,
    pub preference: f32,
    pub memory_count: usize,
    /// The user she learned about them from.
    pub learned_from_name: Option<String>,
    /// For users.
    pub role: Option<UserRole>,
    pub enabled: Option<bool>,
}

/// How much of a contact the person asking may hear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Full,
    Public,
    Hidden,
}

/// Who asks, for [`reach`].
#[derive(Debug, Clone, Copy)]
pub struct Asker {
    pub user: Option<UserId>,
    pub owner: bool,
    /// A private chat; in groups everyone reads the answer.
    pub private: bool,
}

impl Asker {
    pub fn owner() -> Self {
        Self {
            user: None,
            owner: true,
            private: true,
        }
    }

    /// Nobody in particular, as in a group: for what she plans on her own
    /// and may tell anyone about later.
    pub fn anyone() -> Self {
        Self {
            user: None,
            owner: false,
            private: false,
        }
    }

    pub fn in_chat(user: Option<&User>, kind: ChatKind) -> Self {
        Self {
            user: user.map(|u| u.id),
            owner: user.is_some_and(|u| u.role == UserRole::Owner),
            private: kind == ChatKind::Private,
        }
    }
}

/// What `who` may hear about `k`. People she learned about in someone's
/// chats are known only in private chats with that person and with the
/// owner; once that person is deleted and kept as a contact, only with
/// the owner. Everyone else is known by name everywhere; the whole card is
/// for the owner, the person themselves and whoever told her, in private.
pub fn reach(k: &Contact, who: &Asker) -> Reach {
    let theirs = |u: Option<UserId>| u.is_some() && u == who.user;
    if k.learned_from.is_some() && !(who.private && (who.owner || theirs(k.learned_from))) {
        return Reach::Hidden;
    }
    if k.learned_from_contact.is_some() && !(who.private && who.owner) {
        return Reach::Hidden;
    }
    if !who.private {
        return Reach::Public;
    }
    if who.owner || theirs(k.user_id) || theirs(k.learned_from) {
        Reach::Full
    } else {
        Reach::Public
    }
}

/// Whether `who` may hear where `k` lives: with the whole card, or for
/// her own people, whose homes are hers to tell. A user's home is theirs,
/// and someone hidden has none.
pub fn home_shared(k: &Contact, who: &Asker) -> bool {
    match reach(k, who) {
        Reach::Full => true,
        Reach::Public => k.user_id.is_none(),
        Reach::Hidden => false,
    }
}

/// One line, no markup, at most `max` characters.
fn line(s: &str, max: usize) -> String {
    let flat: String = s
        .chars()
        .filter(|c| !matches!(c, '{' | '}' | '<' | '>' | '`' | '*' | '[' | ']' | '#'))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    truncate_chars(&flat.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

/// `MM-DD` or `YYYY-MM-DD`, checked.
pub fn parse_birthday(s: &str) -> Option<String> {
    let t = s.trim();
    let ok = match t.len() {
        5 => NaiveDate::parse_from_str(&format!("2000-{t}"), "%Y-%m-%d").is_ok(),
        10 => NaiveDate::parse_from_str(t, "%Y-%m-%d").is_ok(),
        _ => false,
    };
    ok.then(|| t.to_string())
}

/// "4 May", "4 May 1998", with "today" or "tomorrow" when it is.
fn birthday_text(b: &str, today: NaiveDate) -> String {
    let (year, md) = match b.len() {
        10 => (Some(&b[..4]), &b[5..]),
        _ => (None, b),
    };
    let Ok(d) = NaiveDate::parse_from_str(&format!("2000-{md}"), "%Y-%m-%d") else {
        return b.to_string();
    };
    let mut out = d.format("%-d %B").to_string();
    if let Some(y) = year {
        out.push(' ');
        out.push_str(y);
    }
    let is = |day: NaiveDate| day.month() == d.month() && day.day() == d.day();
    if is(today) {
        out.push_str(", today");
    } else if today.succ_opt().is_some_and(is) {
        out.push_str(", tomorrow");
    }
    out
}

/// Edit distance of two short words, capped.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// How well `query` names `k`: 3 a name or alias exactly, 2 every word of
/// the query in one, 1 every word close in spelling, 0 not at all.
pub fn match_score(k: &Contact, query: &str) -> u8 {
    let q = fold_words(query);
    if q.is_empty() {
        return 0;
    }
    let mut best = 0;
    for n in k.names() {
        let n = fold_words(n);
        if n.is_empty() {
            continue;
        }
        let score = if n == q {
            3
        } else if q.iter().all(|w| n.contains(w)) {
            2
        } else if q.iter().all(|w| {
            let max = match w.chars().count() {
                0..=3 => 0,
                4..=7 => 1,
                _ => 2,
            };
            max > 0 && n.iter().any(|x| distance(w, x) <= max)
        }) {
            1
        } else {
            0
        };
        best = best.max(score);
    }
    best
}

/// Whether `text` names `k`: every word of a name or alias of three
/// letters or more, as whole words.
fn names_in(k: &Contact, words: &[String]) -> bool {
    k.names().any(|n| {
        let n = fold_words(n);
        n.iter().map(|w| w.chars().count()).sum::<usize>() >= 3
            && n.iter().all(|w| words.contains(w))
    })
}

fn double<'de, D, T>(d: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// Relationship numbers to change.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct BondPatch {
    pub affection: Option<f32>,
    pub trust: Option<f32>,
    pub familiarity: Option<f32>,
    pub irritation: Option<f32>,
    pub priority_bias: Option<f32>,
}

impl BondPatch {
    fn apply(&self, b: &mut Bond) {
        let unit = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        if let Some(v) = self.affection {
            b.affection = unit(v);
        }
        if let Some(v) = self.trust {
            b.trust = unit(v);
        }
        if let Some(v) = self.familiarity {
            b.familiarity = unit(v);
        }
        if let Some(v) = self.irritation {
            b.irritation = unit(v);
        }
        if let Some(v) = self.priority_bias.filter(|v| v.is_finite()) {
            b.priority_bias = v.clamp(-1.0, 1.0);
        }
    }
}

/// A new contact or a change to one, from the owner. Fields left out stay.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ContactPatch {
    pub name: Option<String>,
    pub aliases: Option<Vec<String>>,
    pub relation: Option<String>,
    pub how_met: Option<String>,
    pub home_text: Option<String>,
    /// A place id, or null to take the place away.
    #[serde(default, deserialize_with = "double")]
    pub home_place: Option<Option<String>>,
    /// `MM-DD` or `YYYY-MM-DD`, or null.
    #[serde(default, deserialize_with = "double")]
    pub birthday: Option<Option<String>>,
    pub bond: Option<BondPatch>,
    pub notes: Option<String>,
}

impl Engine {
    /// Tells admins a contact changed.
    fn contact_event(&self, id: ContactId, change: &str, name: &str) {
        self.inner.bus.publish(
            Audience::Admin,
            EngineEvent::ContactChanged {
                id,
                change: change.into(),
                name: name.into(),
            },
        );
    }

    // ---- reading ----------------------------------------------------------

    pub async fn contact_list(&self) -> Result<Vec<Contact>> {
        self.inner.db.call(|c| store::list(c)).await
    }

    pub async fn contact(&self, id: ContactId) -> Result<Option<Contact>> {
        self.inner.db.call(move |c| store::get(c, &id)).await
    }

    pub async fn contact_of_user(&self, user: UserId) -> Result<Option<Contact>> {
        self.inner.db.call(move |c| store::by_user(c, &user)).await
    }

    /// The contacts a chat with `user` may match names against: every
    /// user, her own people, and the people that user told her about.
    pub(crate) async fn contacts_known_to(&self, user: Option<&User>) -> Vec<Contact> {
        let me = user.map(|u| u.id);
        self.contact_list()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|k| {
                (k.learned_from.is_none() || k.learned_from == me)
                    && k.learned_from_contact.is_none()
            })
            .collect()
    }

    /// The place a contact lives at.
    pub fn contact_home(&self, id: ContactId) -> Option<Place> {
        self.places()
            .into_iter()
            .find(|p| p.contact == Some(id) && p.role == Some(PlaceRole::Home))
    }

    /// Accounts and logins of a user, never stored twice: platforms of
    /// their linked accounts, the web chat for a login, and apps they
    /// wrote from. Not novel mode, which is in person.
    pub async fn contact_apps(&self, user: Option<UserId>) -> Vec<App> {
        let Some(u) = user else {
            return Vec::new();
        };
        let got = self
            .inner
            .db
            .call(move |c| {
                let ids = users::identities(c, &u)?;
                let logins: Vec<String> = oshi_store::logins::list(c)?
                    .into_iter()
                    .filter(|l| l.user_id == Some(u) && !l.disabled)
                    .map(|l| l.username)
                    .collect();
                let chats = oshi_store::chats::private_chats_of(c, &u)?;
                Ok((ids, logins, chats))
            })
            .await;
        let Ok((ids, logins, chats)) = got else {
            return Vec::new();
        };
        let mut out: Vec<App> = Vec::new();
        let mut add = |platform: Platform, account: Option<String>| {
            if crate::novel::is_novel(&platform) {
                return;
            }
            match out.iter_mut().find(|a| a.platform == platform) {
                Some(a) if a.account.is_none() => a.account = account,
                Some(_) => {}
                None => out.push(App { platform, account }),
            }
        };
        for i in ids {
            let account = i
                .username
                .map(|n| format!("@{n}"))
                .or(i.display_name)
                .filter(|n| !n.trim().is_empty());
            add(i.platform, account);
        }
        for l in logins {
            add(Platform::new(Platform::WEBCHAT), Some(l));
        }
        for c in chats {
            add(c.platform, None);
        }
        out
    }

    /// When she last talked with a user: their last message, on which app.
    async fn last_talked(&self, k: &Contact) -> Option<Seen> {
        let u = k.user_id?;
        let (at, p) = self
            .inner
            .db
            .call(move |c| store::last_talked(c, &u))
            .await
            .ok()
            .flatten()?;
        Some(Seen {
            at,
            how: p.to_string(),
        })
    }

    /// When she last saw someone: face to face in novel mode, or the end of
    /// the last thing they did together.
    async fn last_seen(&self, k: &Contact) -> Option<Seen> {
        let (id, user, now) = (k.id, k.user_id, self.now());
        let (met, did) = self
            .inner
            .db
            .call(move |c| {
                let met = match user {
                    Some(u) => store::last_met_novel(c, &u)?,
                    None => None,
                };
                Ok((met, store::last_activity_with(c, &id, now)?))
            })
            .await
            .ok()?;
        let met = met.map(|at| Seen {
            at,
            how: Platform::NOVEL.into(),
        });
        let did = did.map(|(how, at)| Seen { at, how });
        match (met, did) {
            (Some(a), Some(b)) => Some(if a.at >= b.at { a } else { b }),
            (a, b) => a.or(b),
        }
    }

    /// Her activities with someone: those not over, and the last ones
    /// that are, newest first (the engine keeps a few weeks in memory).
    fn plans_with(&self, id: ContactId) -> (Vec<PlanBrief>, Vec<PlanBrief>) {
        let now = self.now();
        let brief = |a: &oshi_life::PlannedActivity| PlanBrief {
            id: a.id,
            title: a.summary(),
            start: a.start,
            end: a.end,
            status: a.status_at(now).as_str().into(),
        };
        let list = self.activity_list();
        let theirs = || {
            list.iter()
                .filter(move |a| a.with.iter().any(|c| c.contact_id == id))
        };
        let upcoming = theirs()
            .filter(|a| a.counts() && a.end > now)
            .map(brief)
            .collect();
        let mut recent: Vec<PlanBrief> = theirs().filter(|a| a.end <= now).map(brief).collect();
        recent.sort_by_key(|a| std::cmp::Reverse(a.start));
        recent.truncate(10);
        (upcoming, recent)
    }

    /// The next week of a user's calendar.
    async fn events_of(&self, user: Option<UserId>) -> Vec<EventBrief> {
        let Some(u) = user else {
            return Vec::new();
        };
        let now = self.now();
        let to = now + chrono::Duration::days(7);
        self.inner
            .db
            .call(move |c| oshi_store::calendar::events_between(c, &u, now, to))
            .await
            .unwrap_or_default()
            .into_iter()
            .take(8)
            .map(|e| EventBrief {
                title: line(&e.summary, 80),
                start: e.start,
                end: e.end,
                all_day: e.all_day,
            })
            .collect()
    }

    pub async fn contact_view(&self, k: Contact) -> Result<ContactView> {
        let home = self.contact_home(k.id);
        let apps = self.contact_apps(k.user_id).await;
        let last_talked = self.last_talked(&k).await;
        let last_seen = self.last_seen(&k).await;
        let (upcoming, recent) = self.plans_with(k.id);
        let events = self.events_of(k.user_id).await;
        let probe = k.clone();
        let (count, learned, user) = self
            .inner
            .db
            .call(move |c| {
                let count = store::memory_count(c, &probe)?;
                let learned = match (probe.learned_from, probe.learned_from_contact) {
                    (Some(u), _) => users::get(c, &u)?.map(|u| u.display_name),
                    (None, Some(k)) => store::get(c, &k)?.map(|k| k.name),
                    (None, None) => None,
                };
                let user = match probe.user_id {
                    Some(u) => users::get(c, &u)?,
                    None => None,
                };
                Ok((count, learned, user))
            })
            .await?;
        Ok(ContactView {
            preference: k.bond.preference(),
            home,
            apps,
            last_talked,
            last_seen,
            upcoming,
            recent,
            events,
            memory_count: count,
            learned_from_name: learned,
            role: user.as_ref().map(|u| u.role),
            enabled: user.as_ref().map(|u| u.enabled),
            contact: k,
        })
    }

    /// Memories tied to a contact, newest first.
    pub async fn contact_memories(&self, id: ContactId, limit: usize) -> Result<Vec<MemoryRecord>> {
        self.inner
            .db
            .call(move |c| match store::get(c, &id)? {
                Some(k) => store::memories_of(c, &k, None, limit),
                None => Err(Error::not_found(format!("contact {id}"))),
            })
            .await
    }

    pub async fn contact_link_memory(&self, id: ContactId, memory: MemoryId) -> Result<bool> {
        self.inner
            .db
            .call(move |c| store::link_memory(c, &id, &memory))
            .await
    }

    pub async fn contact_unlink_memory(&self, id: ContactId, memory: MemoryId) -> Result<bool> {
        self.inner
            .db
            .call(move |c| store::unlink_memory(c, &id, &memory))
            .await
    }

    // ---- notes --------------------------------------------------------------

    fn notes_max(&self) -> usize {
        self.config().memory.profile_max_chars
    }

    /// Her notes about a user, from their contact.
    pub async fn user_profile(&self, user: &UserId) -> Result<String> {
        Ok(self
            .contact_of_user(*user)
            .await?
            .map(|k| k.notes)
            .unwrap_or_default())
    }

    /// The owner's edit of her notes about a user.
    pub async fn set_user_profile(&self, user: &UserId, text: &str) -> Result<String> {
        let u = *user;
        self.inner
            .db
            .call(move |c| store::ensure_for_user(c, &u))
            .await?;
        let k = self
            .contact_of_user(u)
            .await?
            .ok_or_else(|| Error::not_found(format!("user {u}")))?;
        self.set_contact_notes(k.id, text).await
    }

    /// The owner's edit of her notes: cleaned, without the shrink check.
    /// An empty text clears them.
    pub async fn set_contact_notes(&self, id: ContactId, text: &str) -> Result<String> {
        let clean = if text.trim().is_empty() {
            String::new()
        } else {
            oshi_memory::guard_note("", text, self.notes_max() * 2, true)?
        };
        let now = self.now();
        let stored = clean.clone();
        let found = self
            .inner
            .db
            .call(move |c| store::set_notes(c, &id, &stored, now))
            .await?;
        if !found {
            return Err(Error::not_found(format!("contact {id}")));
        }
        Ok(clean)
    }

    /// A rewrite of her notes from the background, refused when the
    /// watcher finds it broken next to the old ones.
    pub(crate) async fn write_notes(&self, k: &Contact, text: &str) -> Result<String> {
        let clean = oshi_memory::guard_note(&k.notes, text, self.notes_max(), false)?;
        let (id, now, stored) = (k.id, self.now(), clean.clone());
        self.inner
            .db
            .call(move |c| store::set_notes(c, &id, &stored, now))
            .await?;
        Ok(clean)
    }

    /// Moves the notes files of before contacts (`memory/users/<id>.md`)
    /// into the contacts, once. Files of people who are gone stay where
    /// they are. A moved file is kept in `memory/users/migrated/`.
    pub(crate) async fn migrate_notes(&self) -> Result<()> {
        let n = self.inner.db.call(|c| store::ensure_all_users(c)).await?;
        if n > 0 {
            tracing::info!(n, "contacts made for users without one");
        }
        let files = oshi_memory::UserProfiles::new(&self.inner.paths, self.notes_max());
        for u in files.users_with_files() {
            let text = files.read(&u)?;
            let prev = files.read_previous(&u)?;
            let now = self.now();
            let found = self
                .inner
                .db
                .call(move |c| store::import_notes(c, &u, &text, &prev, now))
                .await?;
            if !found {
                tracing::warn!(user = %u, "notes file of an unknown user left in place");
                continue;
            }
            files.retire(&u)?;
            tracing::info!(user = %u, "notes moved into the contact");
        }
        Ok(())
    }

    // ---- changes from the owner ---------------------------------------------

    fn apply_patch(&self, k: &mut Contact, p: &ContactPatch) -> Result<()> {
        if let Some(n) = &p.name {
            let n = clean_name(n);
            if n.is_empty() {
                return Err(Error::invalid("name is empty"));
            }
            k.name = n;
        }
        if let Some(list) = &p.aliases {
            let mut out: Vec<String> = Vec::new();
            for a in list {
                let a = clean_name(a);
                if !a.is_empty()
                    && fold_words(&a) != fold_words(&k.name)
                    && !out.iter().any(|o| fold_words(o) == fold_words(&a))
                {
                    out.push(a);
                }
            }
            if out.len() > MAX_ALIASES {
                return Err(Error::invalid(format!("at most {MAX_ALIASES} other names")));
            }
            k.aliases = out;
        }
        if let Some(r) = &p.relation {
            k.relation = line(r, 60);
        }
        if let Some(h) = &p.how_met {
            k.how_met = line(h, 200);
        }
        if let Some(h) = &p.home_text {
            k.home_text = line(h, 120);
        }
        if let Some(b) = &p.birthday {
            k.birthday = match b.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
                Some(b) => Some(parse_birthday(b).ok_or_else(|| {
                    Error::invalid(format!("birthday `{b}` is not MM-DD or YYYY-MM-DD"))
                })?),
                None => None,
            };
        }
        if let Some(b) = &p.bond {
            b.apply(&mut k.bond);
        }
        Ok(())
    }

    /// Makes a place this contact's home, or takes it away.
    async fn set_home_place(&self, id: ContactId, place: Option<&str>) -> Result<()> {
        if let Some(pid) = place {
            let mut p = self
                .place(pid)
                .ok_or_else(|| Error::invalid(format!("there is no place {pid}")))?;
            if p.contact.is_none() && p.role.is_some() {
                return Err(Error::invalid(format!(
                    "{} is her home or work, not someone else's home",
                    p.name
                )));
            }
            p.role = Some(PlaceRole::Home);
            p.contact = Some(id);
            self.save_place(p).await?;
        } else if let Some(mut p) = self.contact_home(id) {
            p.role = None;
            p.contact = None;
            self.save_place(p).await?;
        }
        Ok(())
    }

    /// Adds someone from her life who is not a user.
    pub async fn contact_create(&self, p: ContactPatch) -> Result<Contact> {
        let now = self.now();
        let name = p.name.as_deref().map(clean_name).unwrap_or_default();
        if name.is_empty() {
            return Err(Error::invalid("name is empty"));
        }
        let mut k = Contact::person(&name, ContactSource::Owner, now);
        self.apply_patch(&mut k, &p)?;
        let row = k.clone();
        self.inner.db.call(move |c| store::insert(c, &row)).await?;
        if let Some(Some(place)) = &p.home_place
            && let Err(e) = self.set_home_place(k.id, Some(place)).await
        {
            let id = k.id;
            let _ = self.inner.db.call(move |c| store::delete(c, &id)).await;
            return Err(e);
        }
        if let Some(n) = p.notes.as_deref().filter(|n| !n.trim().is_empty()) {
            k.notes = self.set_contact_notes(k.id, n).await?;
        }
        tracing::info!(contact = %k.id, "contact added");
        self.contact_event(k.id, "added", &k.name);
        Ok(k)
    }

    pub async fn contact_update(&self, id: ContactId, p: ContactPatch) -> Result<Contact> {
        let mut k = self
            .contact(id)
            .await?
            .ok_or_else(|| Error::not_found(format!("contact {id}")))?;
        self.apply_patch(&mut k, &p)?;
        k.updated_at = self.now();
        if let Some(place) = &p.home_place {
            self.set_home_place(id, place.as_deref()).await?;
        }
        let row = k.clone();
        self.inner.db.call(move |c| store::update(c, &row)).await?;
        if let Some(n) = &p.notes {
            self.set_contact_notes(id, n).await?;
        }
        // A user's name may have changed with it.
        let k = self
            .contact(id)
            .await?
            .ok_or_else(|| Error::not_found(format!("contact {id}")))?;
        self.contact_event(id, "changed", &k.name);
        Ok(k)
    }

    /// Deletes someone who is not a user, with the place that was their
    /// home. Memories stay; only the tie to them goes. A user kept as a
    /// contact takes the people she heard of from them along, as deleting
    /// the user would have.
    pub async fn contact_delete(&self, id: ContactId) -> Result<bool> {
        let Some(k) = self.contact(id).await? else {
            return Ok(false);
        };
        if k.user_id.is_some() {
            return Err(Error::conflict(
                "this is a user's contact; it goes when the user is deleted",
            ));
        }
        let along = self
            .inner
            .db
            .call(move |c| {
                let along = store::learned_from_contact(c, &id)?;
                store::delete(c, &id)?;
                Ok(along)
            })
            .await?;
        self.forget_places(id);
        for other in along {
            self.forget_places(other);
        }
        if let Err(e) = self.load_activities().await {
            tracing::warn!(error = %e, "could not reload activities");
        }
        tracing::info!(contact = %id, "contact deleted");
        self.contact_event(id, "deleted", &k.name);
        Ok(true)
    }

    // ---- what she reads -----------------------------------------------------

    /// Facts the owner set about someone, as she reads them with her notes.
    pub(crate) fn contact_facts(&self, k: &Contact) -> String {
        let tz = self.config().character.tz();
        let today = self.now().with_timezone(&tz).date_naive();
        let mut parts: Vec<String> = Vec::new();
        if !k.relation.is_empty() {
            parts.push(format!("Who they are to you: {}.", k.relation));
        }
        if !k.how_met.is_empty() {
            parts.push(format!("How you know them: {}.", k.how_met));
        }
        if !k.aliases.is_empty() {
            parts.push(format!("You also call them {}.", k.aliases.join(", ")));
        }
        if let Some(home) = self.contact_home(k.id) {
            parts.push(format!("They live at {}.", home.label()));
        } else if !k.home_text.is_empty() {
            parts.push(format!("They live in {}.", k.home_text));
        }
        if let Some(b) = &k.birthday {
            parts.push(format!("Birthday: {}.", birthday_text(b, today)));
        }
        parts.join(" ")
    }

    /// "About <user>": the facts and her notes from their contact.
    pub(crate) async fn about_user(&self, user: &User) -> String {
        let Ok(Some(k)) = self.contact_of_user(user.id).await else {
            return String::new();
        };
        let facts = self.contact_facts(&k);
        [facts, k.notes]
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `look_up_person`, offered where the person has `memory`.
    pub(crate) fn look_up_tool() -> ToolSpec {
        ToolSpec {
            name: LOOK_UP.into(),
            description: "Look up someone you know by name: who they are to you, what you know about them, where they live, when you last saw or talked to them, and your plans with them. Use it when a name comes up and you are not sure who it is.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "Their name, or what you call them"}
                },
                "required": ["name"]
            }),
            owner: ToolOwner::Engine,
            feature: Some(feature::MEMORY.into()),
        }
    }

    /// The contacts `name` may mean for `who`, best first. Several when
    /// they match equally well.
    async fn find_people(&self, name: &str, who: &Asker) -> Vec<Contact> {
        let list = self.contact_list().await.unwrap_or_default();
        let me = ["me", "myself", "i", "you", "yourself"];
        if me.contains(&name.trim().to_lowercase().as_str()) {
            return list
                .into_iter()
                .filter(|k| who.user.is_some() && k.user_id == who.user)
                .collect();
        }
        let scored: Vec<(u8, Contact)> = list
            .into_iter()
            .filter(|k| reach(k, who) != Reach::Hidden)
            .map(|k| (match_score(&k, name), k))
            .filter(|(s, _)| *s > 0)
            .collect();
        let best = scored.iter().map(|(s, _)| *s).max().unwrap_or(0);
        scored
            .into_iter()
            .filter(|(s, _)| *s == best)
            .map(|(_, k)| k)
            .collect()
    }

    /// What `look_up_person` answers in a chat of `chat_kind` with `asker`.
    pub async fn look_up(&self, chat_kind: ChatKind, asker: Option<&User>, name: &str) -> String {
        self.look_up_as(&Asker::in_chat(asker, chat_kind), name)
            .await
    }

    /// What `look_up_person` answers `who`.
    pub async fn look_up_as(&self, who: &Asker, name: &str) -> String {
        let name = clean_name(name);
        if name.is_empty() {
            return "Say who.".into();
        }
        let who = *who;
        let found = self.find_people(&name, &who).await;
        match found.as_slice() {
            [] => format!("You do not know anyone called {name}."),
            [one] => self.card(one, &who).await,
            many => {
                let list: Vec<String> = many
                    .iter()
                    .take(6)
                    .map(|k| {
                        if k.relation.is_empty() {
                            k.name.clone()
                        } else {
                            format!("{} ({})", k.name, k.relation)
                        }
                    })
                    .collect();
                format!(
                    "You know more than one person who could be {name}: {}. If it matters, ask which one.",
                    list.join(", ")
                )
            }
        }
    }

    /// A contact as she reads it, as much as `who` may hear.
    pub async fn card(&self, k: &Contact, who: &Asker) -> String {
        let level = reach(k, who);
        if level == Reach::Hidden {
            return format!("You do not know anyone called {}.", k.name);
        }
        let tz = self.config().character.tz();
        let now = self.now();
        let today = now.with_timezone(&tz).date_naive();
        let mut lines: Vec<String> = Vec::new();
        let mut head = k.name.clone();
        if !k.aliases.is_empty() {
            head.push_str(&format!(" (also {})", k.aliases.join(", ")));
        }
        head.push('.');
        if who.user.is_some() && k.user_id == who.user {
            head.push_str(" This is the person you are talking with.");
        }
        if !k.relation.is_empty() {
            head.push_str(&format!(" Who they are to you: {}.", k.relation));
        } else if k.user_id.is_some() {
            head.push_str(" Someone you talk with.");
        }
        lines.push(head);
        if !k.how_met.is_empty() {
            lines.push(format!("How you know them: {}.", k.how_met));
        }
        let full = level == Reach::Full;
        if full && k.told() {
            let (user, kept) = (k.learned_from, k.learned_from_contact);
            let name = self
                .inner
                .db
                .call(move |c| {
                    Ok(match (user, kept) {
                        (Some(u), _) => users::get(c, &u)?.map(|u| u.display_name),
                        (None, Some(k)) => store::get(c, &k)?.map(|k| k.name),
                        (None, None) => None,
                    })
                })
                .await
                .ok()
                .flatten()
                .map(|n| clean_name(&n));
            if let Some(n) = name {
                lines.push(format!("You know of them through {n}."));
            }
        }
        if home_shared(k, who) {
            if let Some(home) = self.contact_home(k.id) {
                lines.push(format!("They live at {}.", home.label()));
            } else if !k.home_text.is_empty() {
                lines.push(format!("They live in {}.", k.home_text));
            }
        }
        if full && let Some(b) = &k.birthday {
            lines.push(format!("Birthday: {}.", birthday_text(b, today)));
        }
        if full {
            let apps = self.contact_apps(k.user_id).await;
            if apps.is_empty() {
                lines.push("They are not on any app you have, so you cannot write to them.".into());
            } else {
                let names: Vec<String> = apps.iter().map(|a| a.platform.to_string()).collect();
                lines.push(format!("You can write to them on: {}.", names.join(", ")));
            }
            if let Some(s) = self.last_talked(k).await {
                lines.push(format!(
                    "Last time they wrote to you: {} on {}.",
                    seen_at(s.at, now, tz),
                    s.how
                ));
            }
        }
        if (full || k.user_id.is_none())
            && let Some(s) = self.last_seen(k).await
        {
            let how = if s.how == Platform::NOVEL {
                "in person".to_string()
            } else {
                format!("for {}", s.how)
            };
            lines.push(format!(
                "Last time you saw them: {} ({how}).",
                seen_at(s.at, now, tz)
            ));
        }
        let (plans, _) = self.plans_with(k.id);
        if !plans.is_empty() {
            let list: Vec<String> = plans
                .iter()
                .take(3)
                .map(|p| {
                    format!(
                        "{} {}",
                        p.start.with_timezone(&tz).format("%a %-d %b %H:%M"),
                        p.title
                    )
                })
                .collect();
            lines.push(format!("Your plans with them: {}.", list.join("; ")));
        }
        if full {
            // Untouched numbers say nothing about someone who is not a user.
            if k.user_id.is_some() || k.bond != Bond::default() {
                lines.push(describe_relationship(
                    &k.bond.relationship(k.user_id.unwrap_or_default()),
                ));
            }
            let notes = k.notes.trim();
            if !notes.is_empty() {
                lines.push(format!(
                    "Your notes:\n{}",
                    truncate_chars(notes, CARD_NOTES)
                ));
            }
            // The owner reads every memory; others only theirs.
            let only = if who.owner { None } else { who.user };
            let probe = k.clone();
            let memories = self
                .inner
                .db
                .call(move |c| store::memories_of(c, &probe, only, CARD_MEMORIES))
                .await
                .unwrap_or_default();
            if !memories.is_empty() {
                let list: Vec<String> = memories
                    .iter()
                    .map(|m| {
                        format!(
                            "- ({}) {}",
                            m.created_at.with_timezone(&tz).format("%-d %b %Y"),
                            m.content
                        )
                    })
                    .collect();
                lines.push(format!("You remember:\n{}", list.join("\n")));
            }
        } else {
            lines.push("That is all you would say about them here.".into());
        }
        lines.join("\n")
    }

    /// `send_message` to someone other than the person she talks with.
    pub(crate) async fn cannot_write_to(&self, current: &User, to: &str) -> Option<String> {
        let to = clean_name(to);
        let words = fold_words(&to);
        let me = ["you", "them", "him", "her", "user"];
        if to.is_empty()
            || words.iter().all(|w| me.contains(&w.as_str()))
            || fold_words(&current.display_name) == words
        {
            return None;
        }
        let who = Asker::in_chat(Some(current), ChatKind::Private);
        let found = self.find_people(&to, &who).await;
        let name = clean_name(&current.display_name);
        Some(match found.first() {
            Some(k) if k.user_id == Some(current.id) => return None,
            Some(k) if k.user_id.is_none() => format!(
                "{} is not on any app you have, so you cannot write to them. Tell them in person, or ask {name} to pass it on.",
                k.name
            ),
            Some(k) => format!("From here you can only write to {name}, not to {}.", k.name),
            None => format!("You do not know anyone called {to}."),
        })
    }

    // ---- after conversations ------------------------------------------------

    /// The people named in a conversation with `user`: new ones become
    /// contacts (at most [`MAX_NEW`]), known ones get the new line in their
    /// notes. Users are left alone; their notes come from their own chats.
    pub(crate) async fn people_from_chat(
        &self,
        user: &User,
        chat_id: ChatId,
        lines: &[TranscriptLine],
        until: DateTime<Utc>,
    ) -> Result<usize> {
        let cfg = self.config();
        let tz = cfg.character.tz();
        let known = self.contacts_known_to(Some(user)).await;
        let known_text = known
            .iter()
            .filter(|k| k.user_id != Some(user.id))
            .take(40)
            .map(|k| {
                if k.relation.is_empty() {
                    k.name.clone()
                } else {
                    format!("{} ({})", k.name, k.relation)
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let router = self.llm();
        let drafts = oshi_memory::maintain::extract_people(
            &router.background,
            &self.inner.prompts,
            oshi_memory::maintain::PeopleInput {
                name: &cfg.character.name,
                user_name: &user.display_name,
                known: &known_text,
                lines,
                tz,
            },
        )
        .await?;
        if let Some(d) = self.inner.debug.log.when_on() {
            d.record(
                oshi_core::debug::kind::CONTACTS,
                Some(user.id),
                Some(chat_id),
                format!(
                    "{} people named in a conversation with {}{}",
                    drafts.len(),
                    user.display_name,
                    if drafts.is_empty() {
                        String::new()
                    } else {
                        format!(
                            ": {}",
                            drafts
                                .iter()
                                .map(|p| p.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    }
                ),
                serde_json::json!({ "drafts": drafts, "known": known_text, "lines": lines.len() }),
            );
        }
        // The chat or person may have been deleted while the model wrote.
        let exists = self
            .inner
            .db
            .call(move |c| oshi_store::chats::get(c, &chat_id))
            .await
            .is_ok_and(|c| c.is_some());
        if !exists || drafts.is_empty() {
            return Ok(0);
        }
        let day = until.with_timezone(&tz).format("%a %-d %b %Y").to_string();
        let mut added = 0;
        let mut changed = 0;
        for d in drafts {
            let hit = known
                .iter()
                .filter(|k| match_score(k, &d.name) == 3)
                .max_by_key(|k| (k.learned_from == Some(user.id), k.user_id.is_none()));
            match hit {
                Some(k) if k.user_id.is_some() => continue,
                Some(k) => {
                    if self.add_to_contact(k, &d, &day).await? {
                        changed += 1;
                    }
                }
                None if added < MAX_NEW => {
                    self.new_contact(user, &d, &day).await?;
                    added += 1;
                }
                None => tracing::debug!(name = %d.name, "too many new people at once"),
            }
        }
        if added + changed > 0 {
            tracing::info!(added, changed, "contacts updated after a conversation");
        }
        Ok(added + changed)
    }

    async fn new_contact(&self, user: &User, d: &PersonDraft, day: &str) -> Result<()> {
        let now = self.now();
        let source = if d.by_her {
            ContactSource::Her
        } else {
            ContactSource::Told
        };
        let mut k = Contact::person(&d.name, source, now);
        k.relation = line(&d.relation, 60);
        if !d.by_her {
            k.learned_from = Some(user.id);
        }
        if !d.note.is_empty() {
            k.notes = format!("{day}: {}", d.note);
        }
        let row = k.clone();
        self.inner.db.call(move |c| store::insert(c, &row)).await?;
        tracing::info!(contact = %k.id, by_her = d.by_her, "new contact from a conversation");
        self.contact_event(k.id, "added", &k.name);
        Ok(())
    }

    /// Adds what a conversation said about a known person. Old dated lines
    /// go first when the notes get too long.
    async fn add_to_contact(&self, k: &Contact, d: &PersonDraft, day: &str) -> Result<bool> {
        let mut k = k.clone();
        let mut changed = false;
        if k.relation.is_empty() && !d.relation.is_empty() {
            k.relation = line(&d.relation, 60);
            k.updated_at = self.now();
            let row = k.clone();
            self.inner.db.call(move |c| store::update(c, &row)).await?;
            self.contact_event(k.id, "changed", &k.name);
            changed = true;
        }
        if d.note.is_empty() || k.notes.to_lowercase().contains(&d.note.to_lowercase()) {
            return Ok(changed);
        }
        let mut lines: Vec<String> = k.notes.lines().map(str::to_string).collect();
        lines.push(format!("{day}: {}", d.note));
        let dated = |l: &str| {
            l.split_once(": ")
                .is_some_and(|(d, _)| NaiveDate::parse_from_str(d, "%a %-d %b %Y").is_ok())
        };
        let max = self.notes_max();
        while lines.join("\n").chars().count() > max {
            match lines.iter().position(|l| dated(l)) {
                Some(i) if i + 1 < lines.len() => {
                    lines.remove(i);
                }
                _ => break,
            }
        }
        let text = lines.join("\n");
        if text.chars().count() > max {
            return Ok(changed);
        }
        let clean = oshi_memory::guard_note(&k.notes, &text, max, true)?;
        let (id, now) = (k.id, self.now());
        self.inner
            .db
            .call(move |c| store::set_notes(c, &id, &clean, now))
            .await?;
        self.contact_event(id, "changed", &k.name);
        Ok(true)
    }

    /// Ties new memories to the people they name, other than the person
    /// they are about.
    pub(crate) async fn link_people(&self, user: Option<&User>, memories: &[MemoryRecord]) {
        if memories.is_empty() {
            return;
        }
        let known = self.contacts_known_to(user).await;
        let me = user.map(|u| u.id);
        let mut links: Vec<(ContactId, MemoryId)> = Vec::new();
        for m in memories {
            let words = fold_words(&m.content);
            for k in &known {
                if k.user_id.is_some() && k.user_id == me {
                    continue;
                }
                if names_in(k, &words) {
                    links.push((k.id, m.id));
                }
            }
        }
        if links.is_empty() {
            return;
        }
        let n = links.len();
        let res = self
            .inner
            .db
            .call(move |c| {
                for (k, m) in links {
                    store::link_memory(c, &k, &m)?;
                }
                Ok(())
            })
            .await;
        match res {
            Ok(()) => tracing::debug!(n, "memories tied to people"),
            Err(e) => tracing::warn!(error = %e, "could not tie memories to people"),
        }
    }
}
