use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::UserId;
use crate::platform::Platform;

/// Rank of a user inside this engine instance.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum UserRole {
    /// Unknown sender accepted by the guest policy.
    Guest,
    #[default]
    Member,
    Admin,
    Owner,
}

impl UserRole {
    pub fn as_str(self) -> &'static str {
        match self {
            UserRole::Guest => "guest",
            UserRole::Member => "member",
            UserRole::Admin => "admin",
            UserRole::Owner => "owner",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "owner" => UserRole::Owner,
            "admin" => UserRole::Admin,
            "guest" => UserRole::Guest,
            _ => UserRole::Member,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: UserId,
    pub display_name: String,
    pub role: UserRole,
    /// BCP 47 language tag, e.g. `en`.
    pub locale: String,
    /// IANA time zone, used to avoid messaging people at night.
    pub timezone: Option<String>,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    /// Per-user feature switches. Missing entries fall back to the defaults
    /// in `[users]` config.
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
}

/// Link between a platform account and an engine user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub platform: Platform,
    pub external_id: String,
    pub user_id: UserId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}
