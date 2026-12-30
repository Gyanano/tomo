//! Decides when a running turn is stuck.
//!
//! A turn that keeps producing output is never stopped for being slow. It is stopped when the
//! harness goes silent for the idle limit, when it repeats one identical tool call without doing
//! anything else, or when the very wide overall limit is reached.

use std::time::{Duration, Instant};

use ade_harness::ActorHandler;
use ade_proto::ActorEvent;

use crate::settings::AutomationSettings;

/// Identical consecutive tool calls that count as a loop. Polling a slow job rarely gets here,
/// because each poll is normally followed by text or another call.
const MAX_IDENTICAL_CALLS: u32 = 60;

pub(super) struct TurnWatch {
    started: Instant,
    limit: Duration,
    idle: Duration,
    last_call: String,
    identical_calls: u32,
}

impl TurnWatch {
    /// `admitted_wall_ms` is the kernel ceiling of this turn; the user's setting can only lower it.
    pub(super) fn new(admitted_wall_ms: u64, settings: &AutomationSettings) -> Self {
        let user_limit = Duration::from_secs(u64::from(settings.turn_max_hours) * 3_600);
        Self {
            started: Instant::now(),
            limit: Duration::from_millis(admitted_wall_ms).min(user_limit),
            idle: Duration::from_secs(u64::from(settings.turn_idle_timeout_mins) * 60),
            last_call: String::new(),
            identical_calls: 0,
        }
    }

    pub(super) fn observe(&mut self, event: &ActorEvent) {
        let ActorEvent::ProgressUpdated { summary, .. } = event else {
            return;
        };
        let line = summary.trim_start();
        let is_result = line.starts_with("[tool-out]")
            || line.starts_with("[tool-err]")
            || line.starts_with("[cmd-done]");
        if is_result {
            return;
        }
        if !(line.starts_with("[tool]") || line.starts_with("[cmd]")) {
            self.last_call.clear();
            self.identical_calls = 0;
        } else if line == self.last_call {
            self.identical_calls += 1;
        } else {
            self.last_call = line.to_string();
            self.identical_calls = 1;
        }
    }

    /// Why the turn must stop now, as text for the attempt log. `None` while it may go on.
    pub(super) fn stuck(&self, handler: &dyn ActorHandler) -> Option<String> {
        self.stuck_at(Instant::now(), handler.last_activity())
    }

    fn stuck_at(&self, now: Instant, last_activity: Option<Instant>) -> Option<String> {
        if self.identical_calls >= MAX_IDENTICAL_CALLS {
            let call: String = self.last_call.chars().take(160).collect();
            return Some(format!("repeated the same call {MAX_IDENTICAL_CALLS} times: {call}"));
        }
        if now.duration_since(self.started) >= self.limit {
            return Some(format!("reached the turn limit of {} minutes", self.limit.as_secs() / 60));
        }
        let quiet = now.saturating_duration_since(last_activity?);
        (quiet >= self.idle)
            .then(|| format!("produced no output for {} minutes", self.idle.as_secs() / 60))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch() -> TurnWatch {
        TurnWatch::new(u64::MAX, &AutomationSettings::default())
    }

    fn progress(s: &str) -> ActorEvent {
        ActorEvent::ProgressUpdated {
            summary: s.to_string(),
            percent: None,
        }
    }

    #[test]
    fn active_turns_survive_and_silent_turns_stop() {
        let w = watch();
        let t0 = w.started;
        let at = |mins: u64| t0 + Duration::from_secs(mins * 60);
        assert_eq!(w.stuck_at(at(29), Some(t0)), None);
        assert!(w.stuck_at(at(30), Some(t0)).unwrap().contains("no output"));
        // Hours of work are fine as long as something keeps coming.
        assert_eq!(w.stuck_at(at(7 * 60), Some(at(7 * 60 - 1))), None);
        assert!(w.stuck_at(at(8 * 60), Some(at(8 * 60))).unwrap().contains("turn limit"));
        // Without an activity signal only the overall limit applies.
        assert_eq!(w.stuck_at(at(7 * 60), None), None);
    }

    #[test]
    fn only_uninterrupted_identical_calls_are_a_loop() {
        let mut w = watch();
        for _ in 0..MAX_IDENTICAL_CALLS - 1 {
            w.observe(&progress("[cmd] ls"));
            w.observe(&progress("[cmd-done] exit 0"));
        }
        assert_eq!(w.stuck_at(w.started, None), None);
        w.observe(&progress("[assistant] thinking about it"));
        w.observe(&progress("[cmd] ls"));
        assert_eq!(w.stuck_at(w.started, None), None);
        for _ in 0..MAX_IDENTICAL_CALLS {
            w.observe(&progress("[cmd] ls"));
        }
        assert!(w.stuck_at(w.started, None).unwrap().contains("same call"));
    }
}
