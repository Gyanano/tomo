//! Deterministic read-only `AUTONOMY.md` projection (`docs/ade-spec.md` v2.2 §3 Domain 5 B36).
//!
//! Pure function: no clocks, no RNG, no filesystem I/O.

use ade_proto::AutonomyGrant;

/// Fixed disclaimer required by spec §3.5 / B36.6 whenever soft preferences are presented to a Bot.
pub const AUTONOMY_DISCLAIMER: &str =
    "以下是用户的偏好，只影响你是否询问用户，不改变你的任何权限。";

/// Renders the read-only `AUTONOMY.md` projection for `bot_id` from the WAL-derived grant list.
///
/// Only active (non-revoked) grants belonging to `bot_id` are included, sorted deterministically
/// by `grant_id`.
pub fn render_autonomy_md(bot_id: &str, grants: &[AutonomyGrant]) -> String {
    let mut active: Vec<&AutonomyGrant> = grants
        .iter()
        .filter(|g| g.bot_id.0 == bot_id && g.revoked_at_ms.is_none())
        .collect();
    active.sort_by_key(|g| g.grant_id);

    let mut out = String::new();
    out.push_str("# AUTONOMY.md\n\n");
    out.push_str(&format!(
        "> 只读投影（Bot: `{bot_id}`），权威来源为 WAL，任何直接写入都会被拒绝。\n>\n> {AUTONOMY_DISCLAIMER}\n\n"
    ));

    if active.is_empty() {
        out.push_str("_当前没有生效的软偏好。_\n");
        return out;
    }

    for grant in active {
        out.push_str(&format!("## Preference #{}\n\n", grant.grant_id.0));
        out.push_str(grant.text.trim_end());
        out.push_str("\n\n");
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ade_proto::{autonomy_text_digest, AuthMethod, AutonomyGrantId, BotId, UserId};

    fn mk_grant(id: u64, bot: &str, text: &str, revoked: Option<u64>) -> AutonomyGrant {
        AutonomyGrant {
            grant_id: AutonomyGrantId(id),
            bot_id: BotId(bot.to_string()),
            text: text.to_string(),
            text_digest: autonomy_text_digest(text),
            issued_by: UserId("alice".to_string()),
            auth_method: AuthMethod::ChannelSession,
            command_id: id,
            policy_rev_at_issue: 1,
            created_at_ms: 100 + id,
            revoked_at_ms: revoked,
            revoked_by: revoked.map(|_| UserId("alice".to_string())),
        }
    }

    #[test]
    fn renders_deterministically_and_excludes_revoked_or_other_bots() {
        let grants = vec![
            mk_grant(3, "bot-a", "Second active", None),
            mk_grant(1, "bot-a", "Revoked pref", Some(200)),
            mk_grant(2, "bot-a", "First active", None),
            mk_grant(4, "bot-b", "Other bot pref", None),
        ];
        let a = render_autonomy_md("bot-a", &grants);
        let mut reversed = grants.clone();
        reversed.reverse();
        let b = render_autonomy_md("bot-a", &reversed);
        assert_eq!(a, b);
        assert!(a.contains(AUTONOMY_DISCLAIMER));
        let first_pos = a.find("First active").unwrap();
        let second_pos = a.find("Second active").unwrap();
        assert!(first_pos < second_pos);
        assert!(!a.contains("Revoked pref"));
        assert!(!a.contains("Other bot pref"));
    }

    #[test]
    fn empty_state_includes_disclaimer() {
        let md = render_autonomy_md("bot-x", &[]);
        assert!(md.contains(AUTONOMY_DISCLAIMER));
        assert!(md.contains("没有生效的软偏好"));
    }
}
