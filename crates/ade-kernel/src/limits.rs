//! Which engines have used up their quota, until when, and which one stands in meanwhile.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use serde::{Deserialize, Serialize};

use crate::settings::{canonical_driver_id, BotProfile, UserSettings};

const FILE: &str = "limits.json";
/// First and longest wait when the engine does not say when its quota is back.
const FIRST_GUESS_MS: u64 = 15 * 60_000;
const LONGEST_GUESS_MS: u64 = 5 * 3_600_000;
/// A shorter wait is a hiccup of the service and no used-up quota.
const HICCUP_MS: u64 = 2 * 60_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    pub until_ms: u64,
    /// The engine said so. Otherwise the time is a guess.
    pub exact: bool,
    pub words: String,
    /// Guesses in a row that were too short.
    #[serde(default)]
    guesses: u32,
    /// Chats that were told who stands in.
    #[serde(default)]
    told: BTreeSet<String>,
}

/// Shared by all projects and chats, because a subscription is.
pub struct Limits {
    dir: PathBuf,
    by_driver: Mutex<BTreeMap<String, Limit>>,
}

impl Limits {
    pub fn of(settings_path: &Path) -> Arc<Self> {
        static ALL: OnceLock<Mutex<BTreeMap<PathBuf, Arc<Limits>>>> = OnceLock::new();
        let dir = settings_path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let mut all = ALL.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
        all.entry(dir.clone())
            .or_insert_with(|| {
                let raw = std::fs::read(dir.join(FILE)).unwrap_or_default();
                let known = serde_json::from_slice(&raw).unwrap_or_default();
                Arc::new(Self { dir, by_driver: Mutex::new(known) })
            })
            .clone()
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Limit>> {
        self.by_driver.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, limits: &BTreeMap<String, Limit>) {
        let saved = serde_json::to_vec_pretty(limits)
            .map_err(|e| e.to_string())
            .and_then(|raw| crate::memory::write_regular_atomic(&self.dir, FILE, &raw));
        if let Err(e) = saved {
            tracing::warn!(error = %e, "the usage limits of the engines were not saved");
        }
    }

    /// Notes an error of an engine. Returns when its quota is back, or `None` for a mere hiccup.
    pub fn note(&self, driver: &str, words: &str, wait_ms: Option<u64>, now_ms: u64) -> Option<u64> {
        let wait_ms = wait_ms.or_else(|| ade_harness::reset_after_ms(words)).filter(|w| *w > 0);
        if !ade_harness::is_quota_error(words) && wait_ms.is_none_or(|w| w < HICCUP_MS) {
            return None;
        }
        let mut limits = self.lock();
        let old = limits.get(driver);
        let guesses = old.map_or(0, |l| l.guesses);
        let guess = FIRST_GUESS_MS.saturating_mul(1 << guesses.min(8)).min(LONGEST_GUESS_MS);
        let until_ms = now_ms + wait_ms.unwrap_or(guess);
        let running = old.filter(|l| l.until_ms > now_ms);
        let limit = Limit {
            until_ms,
            exact: wait_ms.is_some(),
            words: words.chars().take(300).collect(),
            guesses: if wait_ms.is_some() { 0 } else { guesses + 1 },
            told: running.map(|l| l.told.clone()).unwrap_or_default(),
        };
        limits.insert(driver.to_string(), limit);
        self.save(&limits);
        Some(until_ms)
    }

    /// When the quota of an engine is back, if it is used up now.
    pub fn until(&self, driver: &str, now_ms: u64) -> Option<u64> {
        self.lock().get(driver).map(|l| l.until_ms).filter(|t| *t > now_ms)
    }

    /// Forgets the limit of an engine, because it worked again or the user wants to try it.
    pub fn clear(&self, driver: &str) {
        let mut limits = self.lock();
        if limits.remove(driver).is_some() {
            self.save(&limits);
        }
    }

    pub fn current(&self, now_ms: u64) -> Vec<(String, Limit)> {
        let limits = self.lock();
        limits.iter().filter(|(_, l)| l.until_ms > now_ms).map(|(d, l)| (d.clone(), l.clone())).collect()
    }

    /// Whether a chat hears for the first time that this engine is replaced.
    pub fn tell(&self, driver: &str, channel_id: &str) -> bool {
        let mut limits = self.lock();
        let news = limits.get_mut(driver).is_some_and(|l| l.told.insert(channel_id.to_string()));
        if news {
            self.save(&limits);
        }
        news
    }
}

/// The Bot with the engine that stands in for its own, while that one has no quota. `None` when
/// its own engine can work, or nothing can replace it.
pub fn stand_in(
    settings: &UserSettings,
    installed: &[String],
    limits: &Limits,
    bot: &BotProfile,
    now_ms: u64,
) -> Option<BotProfile> {
    let own = canonical_driver_id(&bot.driver);
    if !settings.fallback.enabled || limits.until(own, now_ms).is_none() {
        return None;
    }
    let ready = settings.ready_api_driver_ids();
    settings.fallback.chain.iter().find_map(|next| {
        let usable = installed.contains(&next.driver) || ready.contains(&next.driver);
        let free = next.driver != own && usable && limits.until(&next.driver, now_ms).is_none();
        free.then(|| BotProfile {
            driver: next.driver.clone(),
            model_override: next.model.clone(),
            reasoning_effort: next.reasoning_effort.clone(),
            ..bot.clone()
        })
    })
}

/// Whether `driver` may run a task in the name of a Bot that has another engine.
pub fn may_stand_in(settings: &UserSettings, driver: &str) -> bool {
    settings.fallback.enabled && settings.fallback.chain.iter().any(|f| f.driver == driver)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{FallbackEngine, FallbackSettings};

    const NOW: u64 = 1_800_000_000_000;
    const QUOTA: &str = "You've hit your usage limit.";

    fn limits() -> (tempfile::TempDir, Arc<Limits>) {
        let dir = tempfile::tempdir().unwrap();
        let limits = Limits::of(&dir.path().join("settings.json"));
        (dir, limits)
    }

    #[test]
    fn a_limit_ends_when_the_engine_said_or_after_growing_guesses() {
        let (dir, l) = limits();
        assert_eq!(l.note("claude", "HTTP 429 too many requests", None, NOW), None, "a hiccup");
        assert_eq!(l.note("claude", QUOTA, Some(3_600_000), NOW), Some(NOW + 3_600_000));
        assert_eq!(l.until("claude", NOW + 1), Some(NOW + 3_600_000));
        assert_eq!(l.until("claude", NOW + 3_600_000), None);

        let first = l.note("codex", QUOTA, None, NOW).unwrap();
        assert_eq!(first, NOW + FIRST_GUESS_MS);
        assert_eq!(l.note("codex", QUOTA, None, first), Some(first + 2 * FIRST_GUESS_MS));
        l.clear("codex");
        assert_eq!(l.note("codex", QUOTA, None, NOW), Some(first));

        let raw = std::fs::read(dir.path().join(FILE)).unwrap();
        let kept: BTreeMap<String, Limit> = serde_json::from_slice(&raw).unwrap();
        assert_eq!(kept.len(), 2);
        assert!(l.tell("claude", "bot:a") && !l.tell("claude", "bot:a") && l.tell("claude", "bot:b"));
    }

    #[test]
    fn the_first_engine_of_the_chain_that_can_work_stands_in() {
        let (_dir, l) = limits();
        let engine = |driver: &str, model: &str| FallbackEngine {
            driver: driver.into(),
            model: model.into(),
            reasoning_effort: String::new(),
        };
        let mut settings = UserSettings::default();
        let bot = BotProfile { driver: "claude".into(), ..settings.bots[0].clone() };
        let chain = vec![engine("claude", ""), engine("codex", "gpt"), engine("pi", ""), engine("agy", "neon")];
        settings.fallback = FallbackSettings { enabled: true, chain, far: String::new() };
        let installed = ["claude", "codex", "agy"].map(String::from);
        let pick = |s: &UserSettings, now| stand_in(s, &installed, &l, &bot, now).map(|b| (b.driver, b.model_override));

        assert_eq!(pick(&settings, NOW), None, "its own engine works");
        l.note("claude", QUOTA, Some(7_200_000), NOW);
        assert_eq!(pick(&settings, NOW), Some(("codex".into(), "gpt".into())));
        l.note("codex", QUOTA, Some(3_600_000), NOW);
        assert_eq!(pick(&settings, NOW), Some(("agy".into(), "neon".into())), "pi is not installed");
        l.note("agy", QUOTA, Some(3_600_000), NOW);
        assert_eq!(pick(&settings, NOW), None, "nothing is left");
        assert_eq!(pick(&settings, NOW + 3_600_000).unwrap().0, "codex");
        assert_eq!(pick(&settings, NOW + 7_200_000), None, "back to its own engine");
        settings.fallback.enabled = false;
        assert_eq!(pick(&settings, NOW), None);
    }
}
