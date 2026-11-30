//! Calendars: reading a person's calendar (an iCalendar link or a CalDAV
//! account), expanding repeating events, and writing her own schedule as a
//! feed. Everything that depends on time takes it as a parameter.

pub mod caldav;
pub mod expand;
pub mod export;
pub mod ics;
pub mod net;

pub use caldav::{Account, CalendarRef};
pub use expand::{Occurrence, expand};
pub use export::{FeedEvent, write as write_feed};
pub use ics::{RawEvent, When, parse};
pub use net::{FetchError, Fetcher, parse_url};
