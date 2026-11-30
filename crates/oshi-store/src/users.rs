//! Users, platform identities, per-user feature switches and relationships.

use std::collections::BTreeMap;

use oshi_core::Result;
use oshi_core::emotion::Relationship;
use oshi_core::ids::UserId;
use oshi_core::platform::Platform;
use oshi_core::user::{Identity, User, UserRole};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::util::{SqlResultExt, fmt_ts, opt_ts, parse_id, parse_ts};

fn row_user(r: &Row<'_>) -> rusqlite::Result<User> {
    let id: String = r.get("id")?;
    let role: String = r.get("role")?;
    let created: String = r.get("created_at")?;
    Ok(User {
        id: parse_id(&id)?,
        display_name: r.get("display_name")?,
        role: UserRole::parse(&role),
        locale: r.get("locale")?,
        timezone: r.get("timezone")?,
        enabled: r.get::<_, i64>("enabled")? != 0,
        created_at: parse_ts(&created),
        features: BTreeMap::new(),
    })
}

fn load_features(c: &Connection, user: &mut User) -> Result<()> {
    let mut st = c
        .prepare_cached("SELECT feature, enabled FROM user_features WHERE user_id = ?1")
        .db()?;
    let rows = st
        .query_map([user.id.to_string()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0))
        })
        .db()?;
    for row in rows {
        let (f, on) = row.db()?;
        user.features.insert(f, on);
    }
    Ok(())
}

pub fn create(c: &Connection, u: &User) -> Result<()> {
    c.execute(
        "INSERT INTO users (id, display_name, role, locale, timezone, enabled, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            u.id.to_string(),
            u.display_name,
            u.role.as_str(),
            u.locale,
            u.timezone,
            u.enabled as i64,
            fmt_ts(&u.created_at)
        ],
    )
    .db()?;
    for (f, on) in &u.features {
        set_feature(c, &u.id, f, Some(*on))?;
    }
    upsert_relationship(c, &Relationship::new(u.id))?;
    Ok(())
}

pub fn get(c: &Connection, id: &UserId) -> Result<Option<User>> {
    let mut u = c
        .query_row(
            "SELECT * FROM users WHERE id = ?1",
            [id.to_string()],
            row_user,
        )
        .optional()
        .db()?;
    if let Some(u) = u.as_mut() {
        load_features(c, u)?;
    }
    Ok(u)
}

pub fn list(c: &Connection) -> Result<Vec<User>> {
    let mut st = c.prepare("SELECT * FROM users ORDER BY created_at").db()?;
    let mut users: Vec<User> = st
        .query_map([], row_user)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()?;
    for u in &mut users {
        load_features(c, u)?;
    }
    Ok(users)
}

pub fn owner(c: &Connection) -> Result<Option<User>> {
    let id: Option<String> = c
        .query_row(
            "SELECT id FROM users WHERE role = 'owner' ORDER BY created_at LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .db()?;
    match id {
        Some(id) => get(c, &id.parse()?),
        None => Ok(None),
    }
}

/// The owner user, created with these values when there is none yet.
pub fn ensure_owner(
    c: &Connection,
    display_name: &str,
    locale: &str,
    timezone: Option<String>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<User> {
    if let Some(o) = owner(c)? {
        return Ok(o);
    }
    let u = User {
        id: UserId::new(),
        display_name: display_name.to_string(),
        role: UserRole::Owner,
        locale: locale.to_string(),
        timezone,
        enabled: true,
        created_at: now,
        features: BTreeMap::new(),
    };
    create(c, &u)?;
    Ok(u)
}

pub fn update(c: &Connection, u: &User) -> Result<()> {
    let n = c
        .execute(
            "UPDATE users SET display_name = ?2, role = ?3, locale = ?4, timezone = ?5, enabled = ?6
             WHERE id = ?1",
            params![
                u.id.to_string(),
                u.display_name,
                u.role.as_str(),
                u.locale,
                u.timezone,
                u.enabled as i64
            ],
        )
        .db()?;
    if n == 0 {
        return Err(oshi_core::Error::not_found(format!("user {}", u.id)));
    }
    Ok(())
}

pub fn delete(c: &Connection, id: &UserId) -> Result<bool> {
    Ok(
        c.execute("DELETE FROM users WHERE id = ?1", [id.to_string()])
            .db()?
            > 0,
    )
}

/// Sets a per-user feature override. `None` removes it so the default applies.
pub fn set_feature(
    c: &Connection,
    user: &UserId,
    feature: &str,
    enabled: Option<bool>,
) -> Result<()> {
    match enabled {
        Some(on) => c
            .execute(
                "INSERT INTO user_features (user_id, feature, enabled) VALUES (?1, ?2, ?3)
                 ON CONFLICT (user_id, feature) DO UPDATE SET enabled = excluded.enabled",
                params![user.to_string(), feature, on as i64],
            )
            .db()?,
        None => c
            .execute(
                "DELETE FROM user_features WHERE user_id = ?1 AND feature = ?2",
                params![user.to_string(), feature],
            )
            .db()?,
    };
    Ok(())
}

pub fn find_by_identity(
    c: &Connection,
    platform: &Platform,
    external_id: &str,
) -> Result<Option<User>> {
    let id: Option<String> = c
        .query_row(
            "SELECT user_id FROM identities WHERE platform = ?1 AND external_id = ?2",
            params![platform.as_str(), external_id],
            |r| r.get(0),
        )
        .optional()
        .db()?;
    match id {
        Some(id) => get(c, &id.parse()?),
        None => Ok(None),
    }
}

/// Links (or re-links) a platform account to a user.
pub fn link_identity(c: &Connection, i: &Identity) -> Result<()> {
    c.execute(
        "INSERT INTO identities (platform, external_id, user_id, display_name, username)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (platform, external_id) DO UPDATE SET
            user_id = excluded.user_id,
            display_name = COALESCE(excluded.display_name, identities.display_name),
            username = COALESCE(excluded.username, identities.username)",
        params![
            i.platform.as_str(),
            i.external_id,
            i.user_id.to_string(),
            i.display_name,
            i.username
        ],
    )
    .db()?;
    Ok(())
}

pub fn unlink_identity(c: &Connection, platform: &Platform, external_id: &str) -> Result<bool> {
    Ok(c.execute(
        "DELETE FROM identities WHERE platform = ?1 AND external_id = ?2",
        params![platform.as_str(), external_id],
    )
    .db()?
        > 0)
}

/// Moves what one user has on a platform (chats, messages) to another user,
/// with the long memories about them. Used when an account that was a
/// guest is linked to an existing user.
pub fn move_platform(
    c: &Connection,
    from: &UserId,
    to: &UserId,
    platform: &Platform,
    with_memories: bool,
) -> Result<()> {
    let p = params![from.to_string(), to.to_string(), platform.as_str()];
    c.execute(
        "UPDATE chats SET user_id = ?2 WHERE user_id = ?1 AND platform = ?3",
        p,
    )
    .db()?;
    c.execute(
        "UPDATE messages SET user_id = ?2 WHERE user_id = ?1 AND platform = ?3",
        p,
    )
    .db()?;
    if with_memories {
        c.execute(
            "UPDATE memories SET user_id = ?2 WHERE user_id = ?1",
            params![from.to_string(), to.to_string()],
        )
        .db()?;
    }
    Ok(())
}

pub fn identities(c: &Connection, user: &UserId) -> Result<Vec<Identity>> {
    let mut st = c
        .prepare("SELECT * FROM identities WHERE user_id = ?1 ORDER BY platform")
        .db()?;
    st.query_map([user.to_string()], |r| {
        let uid: String = r.get("user_id")?;
        let platform: String = r.get("platform")?;
        Ok(Identity {
            platform: Platform::new(platform),
            external_id: r.get("external_id")?,
            user_id: parse_id(&uid)?,
            display_name: r.get("display_name")?,
            username: r.get("username")?,
        })
    })
    .db()?
    .collect::<rusqlite::Result<_>>()
    .db()
}

fn row_rel(r: &Row<'_>) -> rusqlite::Result<Relationship> {
    let uid: String = r.get("user_id")?;
    Ok(Relationship {
        user_id: parse_id(&uid)?,
        affection: r.get::<_, f64>("affection")? as f32,
        trust: r.get::<_, f64>("trust")? as f32,
        familiarity: r.get::<_, f64>("familiarity")? as f32,
        irritation: r.get::<_, f64>("irritation")? as f32,
        priority_bias: r.get::<_, f64>("priority_bias")? as f32,
        last_interaction_at: opt_ts(r.get("last_interaction_at")?),
    })
}

pub fn relationship(c: &Connection, user: &UserId) -> Result<Relationship> {
    Ok(c.query_row(
        "SELECT * FROM relationships WHERE user_id = ?1",
        [user.to_string()],
        row_rel,
    )
    .optional()
    .db()?
    .unwrap_or_else(|| Relationship::new(*user)))
}

pub fn relationships(c: &Connection) -> Result<Vec<Relationship>> {
    let mut st = c.prepare("SELECT * FROM relationships").db()?;
    st.query_map([], row_rel)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

pub fn upsert_relationship(c: &Connection, r: &Relationship) -> Result<()> {
    c.execute(
        "INSERT INTO relationships (user_id, affection, trust, familiarity, irritation, priority_bias, last_interaction_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (user_id) DO UPDATE SET
            affection = excluded.affection, trust = excluded.trust,
            familiarity = excluded.familiarity, irritation = excluded.irritation,
            priority_bias = excluded.priority_bias,
            last_interaction_at = excluded.last_interaction_at",
        params![
            r.user_id.to_string(),
            r.affection as f64,
            r.trust as f64,
            r.familiarity as f64,
            r.irritation as f64,
            r.priority_bias as f64,
            r.last_interaction_at.as_ref().map(fmt_ts)
        ],
    )
    .db()?;
    Ok(())
}
