//! Reads from the words of an engine that its quota is used up, and when it comes back.

use chrono::{DateTime, Datelike, Duration, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone};

/// A notice of an engine is short. Longer text is an answer that merely speaks of limits.
const MAX_NOTICE_CHARS: usize = 600;
const WINDOWS: [&str; 9] =
    ["usage", "session", "daily", "weekly", "monthly", "5-hour", "quota", "third-party", "opus"];

/// Whether `text` says that a quota is used up. Expects an error or a notice, not free text.
pub fn is_quota_error(text: &str) -> bool {
    let text = text.to_lowercase().replace('’', "'");
    if ["quota reached", "quota exceeded", "exhausted your quota", "out of credits", "insufficient_quota", "usage_limit_reached"]
        .iter()
        .any(|w| text.contains(w))
    {
        return true;
    }
    let hit = text.contains("hit your") || text.contains("reached your");
    let reached = text.contains("limit reached") || text.contains("limit exceeded");
    text.contains("limit") && (hit || reached) && (WINDOWS.iter().any(|w| text.contains(w)) || text.contains("your limit"))
}

/// Whether an answer is nothing but such a notice. Some engines end without an error then.
pub fn is_quota_notice(answer: &str) -> bool {
    let answer = answer.trim();
    answer.chars().count() <= MAX_NOTICE_CHARS && answer.lines().count() <= 3 && is_quota_error(answer)
}

/// Milliseconds until the quota is back, as far as `text` says so.
pub fn reset_after_ms(text: &str) -> Option<u64> {
    let now = Local::now();
    reset_after(text, now.with_timezone(&now.offset().fix()))
}

fn reset_after(text: &str, now: DateTime<FixedOffset>) -> Option<u64> {
    let text = text.to_lowercase();
    let mut found: Option<Duration> = None;
    for (at, _) in text.match_indices("reset").chain(text.match_indices("try again")).chain(text.match_indices("retry after")) {
        let rest = &text[at..];
        let rest = rest.strip_prefix("try again").or(rest.strip_prefix("retry after")).unwrap_or_else(|| {
            rest.trim_start_matches("reset").trim_start_matches('s').trim_start_matches("_at")
        });
        let wait = wait_in(rest).or_else(|| Some(moment(rest, now)? - now));
        // Of several limits the last one to end counts.
        found = found.max(wait.filter(|w| *w > Duration::zero() && *w < Duration::days(40)));
    }
    found.and_then(|w| u64::try_from(w.num_milliseconds()).ok())
}

/// Splits into words and numbers: `2h30m` becomes `2 h 30 m`.
fn tokens(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut last = ' ';
    for c in text.chars().take(120) {
        let joins = c.is_ascii_digit() && last.is_ascii_digit() || c.is_alphabetic() && last.is_alphabetic();
        if joins {
            out.last_mut().expect("the token before").push(c);
        } else if !c.is_whitespace() {
            out.push(c.to_string());
        }
        last = c;
    }
    out
}

/// `in 7d 8h`, `in 2 hours and 5 minutes`, `: 30`.
fn wait_in(rest: &str) -> Option<Duration> {
    let rest = rest.trim_start_matches([' ', ':', '=']);
    let seconds_only = rest.starts_with(|c: char| c.is_ascii_digit());
    let rest = rest.strip_prefix("in ").or(seconds_only.then_some(rest))?;
    let words = tokens(rest);
    let mut sum = Duration::zero();
    let mut n = 0;
    while let Some(number) = words.get(n).and_then(|w| w.parse::<i64>().ok()) {
        let part = match words.get(n + 1).map(String::as_str) {
            Some("d" | "day" | "days") => Duration::days(number),
            Some("h" | "hr" | "hrs" | "hour" | "hours") => Duration::hours(number),
            Some("m" | "min" | "mins" | "minute" | "minutes") => Duration::minutes(number),
            Some("s" | "sec" | "secs" | "second" | "seconds") => Duration::seconds(number),
            Some("ms") => Duration::milliseconds(number),
            _ => return None,
        };
        sum += part;
        n += 2;
        while matches!(words.get(n).map(String::as_str), Some("," | "and")) {
            n += 1;
        }
    }
    (sum > Duration::zero()).then_some(sum)
}

/// `5am (Asia/Shanghai)`, `at Jan 5th, 2027 6:06 PM`, `Mon 9:00`, `at 2026-12-16T04:00:00Z`. A time
/// without a zone, or with the name of one, is that of this computer: engines print the local zone.
fn moment(rest: &str, now: DateTime<FixedOffset>) -> Option<DateTime<FixedOffset>> {
    let rest = rest.trim_start_matches([' ', ':', '"', '·']);
    let rest = ["at ", "on ", "after "].iter().find_map(|p| rest.strip_prefix(p)).unwrap_or(rest);
    let first = rest.split(|c: char| c.is_whitespace() || c == '"' || c == ')').next()?;
    if let Ok(t) = DateTime::parse_from_rfc3339(&first.trim_end_matches('.').to_uppercase()) {
        return Some(t);
    }
    let words = tokens(rest);
    let number = |n: usize| words.get(n).and_then(|w| w.parse::<u32>().ok());
    let is = |n: usize, w: &str| words.get(n).is_some_and(|x| x == w);
    let mut n = 0;
    let (mut month, mut day, mut year, mut weekday, mut time) = (None, None, None, None, None);
    while n < words.len() && time.is_none() {
        let word = words[n].as_str();
        if let Some(value) = number(n) {
            let minutes = is(n + 1, ":").then(|| number(n + 2)).flatten();
            let after = if minutes.is_some() { n + 3 } else { n + 1 };
            let half = words.get(after).map(String::as_str).filter(|w| matches!(*w, "am" | "pm"));
            if minutes.is_some() || half.is_some() {
                let hour = match half {
                    Some("am") => value % 12,
                    Some(_) => value % 12 + 12,
                    None => value,
                };
                time = NaiveTime::from_hms_opt(hour, minutes.unwrap_or(0), 0);
                n = after + usize::from(half.is_some());
                continue;
            } else if value >= 2000 {
                year = i32::try_from(value).ok();
            } else if month.is_some() && day.is_none() {
                day = Some(value);
            } else {
                return None;
            }
        } else if let Some(m) = month_of(word) {
            month = Some(m);
        } else if let Ok(w) = word.parse::<chrono::Weekday>() {
            weekday = Some(w);
        } else if !matches!(word, "," | "at" | "on" | "st" | "nd" | "rd" | "th") {
            return None;
        }
        n += 1;
    }
    let time = time.or(day.map(|_| NaiveTime::MIN))?;
    let zone = zone_in(&words[n.min(words.len())..]).unwrap_or(*now.offset());
    let here = now.with_timezone(&zone).naive_local();
    let date = |y: i32| Some(NaiveDate::from_ymd_opt(y, month?, day?)?.and_time(time));
    let local: NaiveDateTime = if month.is_some() {
        let this = date(year.unwrap_or(here.year()))?;
        // `resets Jan 2`, said in December.
        if year.is_none() && this < here - Duration::days(1) { date(here.year() + 1)? } else { this }
    } else {
        let mut day = here.date();
        while day.and_time(time) <= here || weekday.is_some_and(|w| day.weekday() != w) {
            day = day.succ_opt()?;
        }
        day.and_time(time)
    };
    zone.from_local_datetime(&local).single()
}

fn month_of(word: &str) -> Option<u32> {
    const MONTHS: [&str; 12] =
        ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
    let at = MONTHS.iter().position(|m| word.len() >= 3 && m.starts_with(word))?;
    u32::try_from(at + 1).ok()
}

/// `(UTC)`, `UTC-8`, `GMT+08:00`.
fn zone_in(words: &[String]) -> Option<FixedOffset> {
    let at = words.iter().take(3).position(|w| matches!(w.as_str(), "utc" | "gmt"))?;
    let number = |n: usize| words.get(n).and_then(|w| w.parse::<i32>().ok());
    let sign = match words.get(at + 1).map(String::as_str) {
        Some("+") => 1,
        Some("-") => -1,
        _ => return FixedOffset::east_opt(0),
    };
    let minutes = words.get(at + 3).is_some_and(|w| w == ":").then(|| number(at + 4)).flatten();
    FixedOffset::east_opt(sign * (number(at + 2)? * 3600 + minutes.unwrap_or(0) * 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Thursday, 31 December 2026, 14:00 in Shanghai.
    fn now() -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339("2026-12-31T14:00:00+08:00").unwrap()
    }

    fn at(text: &str) -> Option<String> {
        let wait = i64::try_from(reset_after(text, now())?).unwrap();
        Some((now() + Duration::milliseconds(wait)).format("%m-%d %H:%M").to_string())
    }

    #[test]
    fn the_end_of_a_limit_is_found_in_the_words_of_every_engine() {
        for (text, end) in [
            // Claude Code
            ("You've hit your weekly limit · resets 5am (Asia/Shanghai)", "01-01 05:00"),
            ("You've hit your usage limit · resets 11:30pm (Asia/Shanghai)", "12-31 23:30"),
            ("You've hit your weekly limit · resets Jan 2 at 2pm (Asia/Shanghai)", "01-02 14:00"),
            ("You've hit your 5-hour limit (resets in 2h) and weekly limit · resets Jan 3 at 3pm", "01-03 15:00"),
            // Codex
            ("You've hit your usage limit. Upgrade to Plus, or try again at 3:06 PM.", "12-31 15:06"),
            ("You've hit your usage limit. Try again at Jan 5th, 2027 6:06 PM.", "01-05 18:06"),
            // Antigravity
            ("⚠ Individual quota reached. Please upgrade your subscription. Resets in 2h30m0s.", "12-31 16:30"),
            // OpenCode
            ("AI_APICallError: OpenCode Go usage limit reached (monthly, resets in 7d 8h).", "01-07 22:00"),
            // Others
            ("Rate limit exceeded, resets in 1 day, 2 hours and 5 minutes", "01-01 16:05"),
            ("Quota resets at 2026-12-31T08:00:00Z", "12-31 16:00"),
            ("limit reached, resets 3:30pm (UTC-8)", "01-01 07:30"),
            ("weekly limit reached, resets Mon 9:00", "01-04 09:00"),
        ] {
            assert_eq!(at(text).as_deref(), Some(end), "{text}");
        }
    }

    #[test]
    fn unclear_words_give_no_time() {
        for text in ["You've hit your usage limit", "resets in 10 months", "reset the counter to 5", "resets Jan 1 2024 at 3pm", ""] {
            assert_eq!(at(text), None, "{text}");
        }
    }

    #[test]
    fn a_used_up_quota_is_told_from_other_text() {
        for text in [
            "You've hit your weekly limit · resets 5am",
            "You’ve hit your limit · resets 3pm",
            "You've hit your usage limit.",
            "⚠ Individual quota reached. Resets in 2h.",
            "⚠ 5-hour third-party usage limit reached.",
            "OpenCode Go usage limit reached (monthly, resets in 7d 8h).",
        ] {
            assert!(is_quota_notice(text), "{text}");
        }
        for text in [
            "I raised the upload limit to 10 MB.",
            "The function returns early when the limit is reached.",
            "Error: 401 Unauthorized",
        ] {
            assert!(!is_quota_error(text), "{text}");
        }
        let essay = format!("{}\nYou've hit your usage limit.", "words ".repeat(200));
        assert!(!is_quota_notice(&essay));
    }
}
