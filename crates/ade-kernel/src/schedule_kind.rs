//! Schedule recurrence type shared by the scheduler (behind the `server` feature) and the chat
//! store, which compiles without that feature.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleKind {
    Daily { hour: u8, minute: u8 },
    Weekly { weekday: u8, hour: u8, minute: u8 },
    IntervalMinutes { every_minutes: u32 },
}
