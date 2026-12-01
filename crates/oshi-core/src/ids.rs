//! Strongly typed identifiers. All of them are UUIDv7, so they sort by
//! creation time and can be used as stable keys across processes.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }
            pub fn as_uuid(&self) -> &Uuid {
                &self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = crate::Error;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(s)
                    .map(Self)
                    .map_err(|e| crate::Error::invalid(format!("{}: {e}", stringify!($name))))
            }
        }
    };
}

id_type!(
    /// A person known to the engine, possibly reachable on several platforms.
    UserId
);
id_type!(
    /// A conversation on one platform (a private chat, a group, a channel).
    ChatId
);
id_type!(MessageId);
id_type!(MemoryId);
id_type!(
    /// One continuous conversation window inside a chat.
    SessionId
);
id_type!(ApiKeyId);
id_type!(
    /// A username and password for the web UI.
    LoginId
);
id_type!(StanceId);
id_type!(IncidentId);
id_type!(
    /// A file stored under `<data>/media/`.
    MediaId
);
id_type!(
    /// A tool invocation, used to route results from modules back to a turn.
    CallId
);
id_type!(
    /// Something she does on top of her day plan, like sushi at 8.
    ActivityId
);
id_type!(
    /// A person she knows. A user's contact has the same id as the user.
    ContactId
);

impl From<UserId> for ContactId {
    fn from(u: UserId) -> Self {
        Self(u.0)
    }
}
