//! Built-in TOMO platform skills. They are compiled into the binary, copied to
//! `~/.tomo/builtin-skills` at startup, and advertised to every Bot unless switched off.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Skill discovery source label for the built-in root.
pub const BUILTIN_SKILL_SOURCE: &str = "builtin";
/// Skill names with this prefix are reserved for built-in skills.
pub const BUILTIN_SKILL_PREFIX: &str = "tomo-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuiltinSkillDef {
    pub name: &'static str,
    pub description: &'static str,
    /// Full `SKILL.md` text, including the frontmatter.
    pub body: &'static str,
}

const BUILTIN_SKILLS: &[BuiltinSkillDef] = &[
    BuiltinSkillDef {
        name: "tomo-teamwork",
        description: "Lead a task with teammates. Decide what to delegate, create missing roles, assign parallel tasks, and check the result.",
        body: include_str!("../builtin-skills/tomo-teamwork/SKILL.md"),
    },
    BuiltinSkillDef {
        name: "tomo-handoff",
        description: "Write the closing message of a task, and read shared contracts and sibling results.",
        body: include_str!("../builtin-skills/tomo-handoff/SKILL.md"),
    },
    BuiltinSkillDef {
        name: "tomo-memory",
        description: "Save durable facts, topic notes, and deliverables in your own bot workspace.",
        body: include_str!("../builtin-skills/tomo-memory/SKILL.md"),
    },
    BuiltinSkillDef {
        name: "tomo-review",
        description: "Propose a read-only cross-review of an attempt by another model or teammate.",
        body: include_str!("../builtin-skills/tomo-review/SKILL.md"),
    },
    BuiltinSkillDef {
        name: "tomo-schedule",
        description: "Propose a recurring follow-up task that runs on a daily, weekly, or interval schedule.",
        body: include_str!("../builtin-skills/tomo-schedule/SKILL.md"),
    },
    BuiltinSkillDef {
        name: "tomo-recover",
        description: "Decide what to do after a turn was interrupted, for your own task or for work that you dispatched.",
        body: include_str!("../builtin-skills/tomo-recover/SKILL.md"),
    },
    BuiltinSkillDef {
        name: "tomo-clarify",
        description: "Decide when to ask the human a structured question, and phrase options with clear now/later tradeoffs.",
        body: include_str!("../builtin-skills/tomo-clarify/SKILL.md"),
    },
];

pub fn all_builtin_skills() -> &'static [BuiltinSkillDef] {
    BUILTIN_SKILLS
}

pub fn is_builtin_skill_name(name: &str) -> bool {
    BUILTIN_SKILLS.iter().any(|s| s.name == name)
}

/// True for any name a user skill may not take, whatever its letter case.
pub fn is_reserved_skill_name(name: &str) -> bool {
    name.get(..BUILTIN_SKILL_PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(BUILTIN_SKILL_PREFIX))
}

/// `~/.tomo/builtin-skills`, or `None` when `HOME` is unset or relative.
pub fn builtin_skills_dir() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").filter(|v| !v.is_empty())?);
    home.is_absolute()
        .then(|| home.join(".tomo").join("builtin-skills"))
}

/// Writes every built-in `SKILL.md` as a read-only file and returns the root directory.
pub fn materialize_builtin_skills() -> Result<PathBuf, String> {
    let root = builtin_skills_dir().ok_or_else(|| "HOME is not an absolute path".to_string())?;
    if let Some(tomo_home) = root.parent() {
        ensure_real_dir(tomo_home)?;
    }
    materialize_builtin_skills_in(&root)?;
    Ok(root)
}

/// Startup wrapper: a failure is logged and never stops the server.
pub fn materialize_builtin_skills_or_warn() {
    if let Err(err) = materialize_builtin_skills() {
        tracing::warn!(error = %err, "failed to materialize built-in TOMO skills");
    }
}

pub(crate) fn materialize_builtin_skills_in(root: &Path) -> Result<(), String> {
    ensure_real_dir(root)?;
    for skill in BUILTIN_SKILLS {
        let dir = root.join(skill.name);
        ensure_real_dir(&dir)?;
        write_read_only(&dir, skill.body)?;
    }
    Ok(())
}

fn ensure_real_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("failed to create '{}': {e}", dir.display()))?;
    let meta = std::fs::symlink_metadata(dir)
        .map_err(|e| format!("failed to inspect '{}': {e}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("'{}' is not a regular directory", dir.display()));
    }
    Ok(())
}

/// Replaces `SKILL.md` atomically, so a running Bot never reads a partial file. The rename also
/// replaces a read-only or symlinked target without writing through it.
fn write_read_only(dir: &Path, body: &str) -> Result<(), String> {
    let path = dir.join("SKILL.md");
    let is_current = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
        && std::fs::read(&path).is_ok_and(|b| b == body.as_bytes());
    if is_current {
        return set_read_only(&path);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| format!("failed to create temp file in '{}': {e}", dir.display()))?;
    tmp.write_all(body.as_bytes())
        .and_then(|()| tmp.flush())
        .map_err(|e| format!("failed to write '{}': {e}", path.display()))?;
    #[cfg(unix)]
    set_read_only(tmp.path())?;
    tmp.persist(&path)
        .map_err(|e| format!("failed to replace '{}': {}", path.display(), e.error))?;
    Ok(())
}

#[cfg(unix)]
fn set_read_only(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))
        .map_err(|e| format!("failed to chmod '{}': {e}", path.display()))
}

#[cfg(not(unix))]
fn set_read_only(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// True when every enabled built-in skill can be read from disk by a CLI turn.
pub fn builtin_skills_are_readable(disabled: &[String]) -> bool {
    let Some(root) = builtin_skills_dir() else {
        return false;
    };
    BUILTIN_SKILLS
        .iter()
        .filter(|s| !disabled.iter().any(|d| d == s.name))
        .all(|s| {
            std::fs::read(root.join(s.name).join("SKILL.md"))
                .is_ok_and(|b| b == s.body.as_bytes())
        })
}

fn body_without_frontmatter(raw: &str) -> &str {
    raw.strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .map_or(raw, |(_, body)| body)
        .trim()
}

/// Builds the `<tomo_skills>` prompt block. With `inline_bodies` it carries the skill text itself,
/// for turns that cannot read the skill files. Returns an empty string when all are disabled.
pub fn build_tomo_skills_prompt_block(disabled: &[String], inline_bodies: bool) -> String {
    let enabled: Vec<&BuiltinSkillDef> = BUILTIN_SKILLS
        .iter()
        .filter(|s| !disabled.iter().any(|d| d == s.name))
        .collect();
    if enabled.is_empty() {
        return String::new();
    }
    let root = builtin_skills_dir();
    let mut out = String::from(
        "<tomo_skills>\nTOMO platform skills. The tools they name work only if they are in your tool list for this turn.\n",
    );
    if !inline_bodies {
        out.push_str("Read the SKILL.md at the given path before using a skill.\n");
    }
    if enabled.iter().any(|s| s.name == "tomo-clarify") {
        out.push_str("When a requirement has multiple viable approaches, read `tomo-clarify` first.\n");
    }
    for skill in enabled {
        out.push_str(&format!("- {}: {}", skill.name, skill.description));
        if let Some(root) = root.as_deref() {
            let path = root.join(skill.name).join("SKILL.md");
            out.push_str(&format!(" (`{}`)", path.display()));
        }
        out.push('\n');
        if inline_bodies {
            out.push_str(&format!(
                "<skill name=\"{}\">\n{}\n</skill>\n",
                skill.name,
                body_without_frontmatter(skill.body)
            ));
        }
    }
    out.push_str("</tomo_skills>\n\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{discover_local_skills_in_roots, parse_skill_frontmatter};

    #[test]
    fn skill_files_match_their_definitions_and_stay_small() {
        assert_eq!(all_builtin_skills().len(), 7);
        for skill in all_builtin_skills() {
            let (name, description, dirs) = parse_skill_frontmatter(skill.body);
            assert_eq!(name.as_deref(), Some(skill.name));
            assert_eq!(description, skill.description);
            assert!(dirs.is_empty());
            assert!(is_reserved_skill_name(skill.name));
            assert!(
                skill.body.len() <= 2_560,
                "{} is {} bytes",
                skill.name,
                skill.body.len()
            );
        }
    }

    #[test]
    fn materialization_writes_read_only_files_and_repairs_tampering() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("builtin-skills");
        materialize_builtin_skills_in(&root).unwrap();

        let path = root.join("tomo-memory").join("SKILL.md");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o444);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        std::fs::write(&path, "tampered").unwrap();
        materialize_builtin_skills_in(&root).unwrap();
        let expected = BUILTIN_SKILLS
            .iter()
            .find(|s| s.name == "tomo-memory")
            .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected.body);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o444);
        }
    }

    #[test]
    fn user_skills_cannot_shadow_builtin_skills() {
        let tmp = tempfile::TempDir::new().unwrap();
        let home = tmp.path();
        let builtin = home.join("builtin");
        materialize_builtin_skills_in(&builtin).unwrap();
        let user = home.join("user");
        for (dir, name) in [
            ("a", "tomo-teamwork"),
            ("b", "TOMO-custom"),
            ("c", "my-skill"),
        ] {
            std::fs::create_dir_all(user.join(dir)).unwrap();
            std::fs::write(
                user.join(dir).join("SKILL.md"),
                format!("---\nname: {name}\ndescription: user copy\n---\nbody\n"),
            )
            .unwrap();
        }

        // Even a user root listed first cannot claim a reserved name.
        for roots in [
            vec![
                (BUILTIN_SKILL_SOURCE, builtin.clone()),
                ("tomo", user.clone()),
            ],
            vec![
                ("tomo", user.clone()),
                (BUILTIN_SKILL_SOURCE, builtin.clone()),
            ],
        ] {
            let found = discover_local_skills_in_roots(&roots, home);
            assert_eq!(found.len(), 8);
            let teamwork = found.iter().find(|s| s.name == "tomo-teamwork").unwrap();
            assert_eq!(teamwork.source, BUILTIN_SKILL_SOURCE);
            assert!(found.iter().all(|s| s.name != "TOMO-custom"));
            assert!(found.iter().any(|s| s.name == "my-skill"));
        }
    }

    #[test]
    fn prompt_block_honors_disabled_skills_and_inline_mode() {
        let all = build_tomo_skills_prompt_block(&[], false);
        assert!(all.starts_with("<tomo_skills>\n"));
        for skill in all_builtin_skills() {
            assert!(all.contains(skill.name));
        }
        assert!(!all.contains("<skill name="));

        let disabled = vec!["tomo-review".to_string()];
        let inline = build_tomo_skills_prompt_block(&disabled, true);
        assert!(!inline.contains("tomo-review"));
        assert!(inline.contains("<skill name=\"tomo-handoff\">\n# Handoff"));
        assert!(!inline.contains("description:"));

        let none: Vec<String> = all_builtin_skills()
            .iter()
            .map(|s| s.name.to_string())
            .collect();
        assert_eq!(build_tomo_skills_prompt_block(&none, true), "");
    }
}
