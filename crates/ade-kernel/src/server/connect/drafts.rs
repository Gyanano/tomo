//! Mails that a Bot wrote. Only the user sends them, with a click on what they see.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mail_builder::headers::address::Address;
use mail_builder::MessageBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::mail::{self, Mailbox, Proxy, Unsent};
use super::oauth::Problem;
use super::{lock, now_ms};

const FILE: &str = "mail-drafts.json";
const MAX_PEOPLE: usize = 50;
const MAX_BODY: usize = 100_000;
const MAX_FILES: usize = 10;
const MAX_BYTES: usize = 20 * 1024 * 1024;
const MAX_OPEN: usize = 30;
/// How long the Bot still hears what became of a mail.
const HEARD_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Fate {
    Waiting,
    Sending,
    Failed { problem: Problem, words: String },
    Sent { at_ms: u64 },
    Dropped { at_ms: u64 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Attached {
    name: String,
    size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::server) struct Draft {
    id: u64,
    /// Changes with every new wording, so nobody sends what they did not see.
    version: u64,
    mailbox: String,
    from: String,
    bot_id: String,
    to: Vec<String>,
    cc: Vec<String>,
    subject: String,
    body: String,
    files: Vec<Attached>,
    /// The mail that this one answers, with those before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    thread: Vec<String>,
    #[serde(flatten)]
    fate: Fate,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Book {
    last: u64,
    drafts: Vec<Draft>,
}

pub(super) struct Drafts {
    /// Folder of the settings, which no engine can read.
    dir: PathBuf,
    book: Mutex<Book>,
}

/// What the Bot gives.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Wanted {
    #[serde(default)]
    to: Vec<String>,
    #[serde(default)]
    cc: Vec<String>,
    #[serde(default)]
    subject: String,
    body: String,
    #[serde(default)]
    pub(super) reply_to: Option<u32>,
    #[serde(default)]
    pub(super) folder: String,
    #[serde(default)]
    files: Vec<PathBuf>,
    /// A draft that this one takes the place of.
    #[serde(default)]
    draft: Option<u64>,
}

/// What the user sees and sends.
#[derive(Debug, Deserialize)]
pub(crate) struct Final {
    version: u64,
    to: Vec<String>,
    #[serde(default)]
    cc: Vec<String>,
    subject: String,
    body: String,
}

impl Draft {
    pub(super) fn mailbox(&self) -> &str {
        &self.mailbox
    }

    pub(super) fn bot(&self) -> &str {
        &self.bot_id
    }
}

fn people(raw: Vec<String>) -> Result<Vec<String>, String> {
    let mut all: Vec<String> = Vec::new();
    for one in raw.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        // "Ann <ann@example.com>" is taken too; only the address counts.
        let plain = one.rsplit_once('<').and_then(|(_, a)| a.strip_suffix('>')).unwrap_or(one).trim();
        if !mail::is_address(plain) {
            return Err(format!("{one:?} is not a mail address"));
        }
        if !all.iter().any(|a| a.eq_ignore_ascii_case(plain)) {
            all.push(plain.to_string());
        }
    }
    if all.len() > MAX_PEOPLE {
        return Err(format!("a mail goes to at most {MAX_PEOPLE} addresses"));
    }
    Ok(all)
}

fn one_line(raw: &str) -> String {
    raw.chars().map(|c| if c.is_control() { ' ' } else { c }).take(400).collect::<String>().trim().to_string()
}

/// Reads a file of the Bot, which has to lie in its own folder.
fn own_file(home: &Path, path: &Path) -> Result<(String, Vec<u8>), String> {
    let wrong = || format!("{} is not in your own folder ($TOMO_BOT_HOME); copy it there first", path.display());
    let home = ade_proto::os::canonicalize(home).map_err(|e| e.to_string())?;
    let real = ade_proto::os::canonicalize(&home.join(path)).map_err(|_| wrong())?;
    let (Some(folder), Some(name)) = (real.parent().filter(|p| p.starts_with(&home)), real.file_name().and_then(|n| n.to_str())) else {
        return Err(wrong());
    };
    match crate::memory::read_regular_bytes_capped(folder, name, MAX_BYTES)? {
        Some((bytes, _)) => Ok((name.to_string(), bytes)),
        None => Err(wrong()),
    }
}

impl Drafts {
    pub(super) fn open(settings_path: &Path) -> Self {
        let dir = settings_path.parent().map(Path::to_path_buf).unwrap_or_default();
        let kept = std::fs::read(dir.join(FILE)).ok().and_then(|raw| serde_json::from_slice::<Book>(&raw).ok());
        let mut book = kept.unwrap_or_default();
        // Tomo ended in the middle of it.
        for draft in book.drafts.iter_mut().filter(|d| d.fate == Fate::Sending) {
            draft.fate = Fate::Failed { problem: Problem::MailUnsure, words: String::new() };
        }
        Self { dir, book: Mutex::new(book) }
    }

    fn change<T>(&self, change: impl FnOnce(&mut Book) -> Result<T, String>) -> Result<T, String> {
        let mut book = lock(&self.book);
        let out = change(&mut book)?;
        let old = now_ms().saturating_sub(HEARD_MS);
        book.drafts.retain(|d| !matches!(d.fate, Fate::Sent { at_ms } | Fate::Dropped { at_ms } if at_ms < old));
        let raw = serde_json::to_vec_pretty(&*book).map_err(|e| e.to_string())?;
        crate::memory::write_regular_atomic(&self.dir, FILE, &raw)?;
        Ok(out)
    }

    fn folder(&self, id: u64) -> PathBuf {
        self.dir.join("mail").join(id.to_string())
    }

    // The call only needs references and delivery status, never the body or addresses.
    pub(super) fn for_call(&self, bot: &str) -> Vec<(u64, u64, &'static str)> {
        lock(&self.book).drafts.iter().filter(|d| d.bot_id == bot).map(|d| {
            let state = match d.fate {
                Fate::Waiting => "waiting",
                Fate::Sending => "sending",
                Fate::Failed { .. } => "failed",
                Fate::Dropped { .. } => "dropped",
                Fate::Sent { .. } => "sent",
            };
            (d.id, d.version, state)
        }).collect()
    }

    pub(super) fn open_ones(&self) -> Vec<Draft> {
        let book = lock(&self.book);
        book.drafts.iter().filter(|d| !matches!(d.fate, Fate::Sent { .. } | Fate::Dropped { .. })).cloned().collect()
    }

    pub(super) fn write(&self, mailbox: &str, from: &str, bot: &str, home: &Path, wanted: Wanted, answers: Option<mail::Thread>) -> Result<Value, String> {
        let (mut to, cc) = (people(wanted.to)?, people(wanted.cc)?);
        let mut subject = one_line(&wanted.subject);
        let mut thread = Vec::new();
        if let Some(old) = answers {
            if to.is_empty() {
                to = people(old.to)?;
            }
            if subject.is_empty() {
                let known = old.subject.to_lowercase();
                subject = if known.starts_with("re:") || known.starts_with("回复") { one_line(&old.subject) } else { format!("Re: {}", one_line(&old.subject)) };
            }
            thread = old.before.into_iter().chain(old.id).filter(|id| id.bytes().all(|b| b.is_ascii_graphic())).collect();
        }
        if to.is_empty() || subject.is_empty() || wanted.body.trim().is_empty() {
            return Err("a mail needs someone to go to, a subject and words".to_string());
        }
        if wanted.body.len() > MAX_BODY || wanted.files.len() > MAX_FILES {
            return Err(format!("a mail has at most {MAX_BODY} bytes of words and {MAX_FILES} files"));
        }
        let files = wanted.files.iter().map(|p| own_file(home, p)).collect::<Result<Vec<_>, _>>()?;
        if files.iter().map(|(_, b)| b.len()).sum::<usize>() > MAX_BYTES {
            return Err("the files are larger than 20 MB together".to_string());
        }
        let id = self.change(|book| {
            if book.drafts.iter().filter(|d| matches!(d.fate, Fate::Waiting | Fate::Failed { .. })).count() >= MAX_OPEN {
                return Err("too many drafts wait for the user already".to_string());
            }
            if let Some(old) = wanted.draft {
                let mine = book.drafts.iter().position(|d| d.id == old && d.bot_id == bot && matches!(d.fate, Fate::Waiting | Fate::Failed { .. }));
                book.drafts.remove(mine.ok_or("this draft is no longer open")?);
            }
            book.last += 1;
            let folder = self.folder(book.last);
            for (n, (_, bytes)) in files.iter().enumerate() {
                crate::memory::ensure_private_dir(&folder)?;
                crate::memory::write_regular_atomic(&folder, &n.to_string(), bytes)?;
            }
            book.drafts.push(Draft {
                id: book.last,
                version: now_ms(),
                mailbox: mailbox.to_string(),
                from: from.to_string(),
                bot_id: bot.to_string(),
                to,
                cc,
                subject,
                body: wanted.body.replace("\r\n", "\n"),
                files: files.iter().map(|(name, b)| Attached { name: name.clone(), size: b.len() as u64 }).collect(),
                thread,
                fate: Fate::Waiting,
            });
            Ok(book.last)
        })?;
        if let Some(old) = wanted.draft {
            let _ = std::fs::remove_dir_all(self.folder(old));
        }
        Ok(json!({
            "draft": id, "state": "waiting for the user",
            "note": "The user sees it in their chat with you, can change it, and sends it there or not. It has NOT been sent, and you cannot send it. Say so in one sentence and do not repeat the mail. To change it, call draft_mail again with this number as `draft`.",
        }))
    }

    pub(super) fn drop_one(&self, id: u64) -> Result<(), String> {
        self.change(|book| {
            let draft = book.drafts.iter_mut().find(|d| d.id == id && matches!(d.fate, Fate::Waiting | Fate::Failed { .. }));
            draft.ok_or("this draft is no longer open")?.fate = Fate::Dropped { at_ms: now_ms() };
            Ok(())
        })?;
        let _ = std::fs::remove_dir_all(self.folder(id));
        Ok(())
    }

    /// Takes what the user saw as the last word. From here on no second click sends it again.
    pub(super) fn take(&self, id: u64, last: Final) -> Result<Draft, String> {
        let (to, cc, subject) = (people(last.to)?, people(last.cc)?, one_line(&last.subject));
        if to.is_empty() || subject.is_empty() || last.body.trim().is_empty() || last.body.len() > MAX_BODY {
            return Err("a mail needs someone to go to, a subject and words".to_string());
        }
        self.change(|book| {
            let draft = book.drafts.iter_mut().find(|d| d.id == id && d.version == last.version && matches!(d.fate, Fate::Waiting | Fate::Failed { .. }));
            let draft = draft.ok_or("changed")?;
            (draft.to, draft.cc, draft.subject, draft.body) = (to, cc, subject, last.body);
            draft.fate = Fate::Sending;
            Ok(draft.clone())
        })
    }

    /// Sends a mail that was taken. `Ok` has the line for the chat.
    pub(super) async fn send(&self, draft: &Draft, mailbox: Option<&Mailbox>, proxy: &Proxy, chinese: bool) -> Option<String> {
        let done = match mailbox {
            Some(mailbox) => match self.build(draft) {
                Ok(raw) => {
                    let all: Vec<String> = draft.to.iter().chain(&draft.cc).cloned().collect();
                    mail::send(mailbox, proxy, &all, &raw).await
                }
                Err(e) => Err(Unsent::No(Problem::MailRejected, e)),
            },
            None => Err(Unsent::No(Problem::MailRefused, String::new())),
        };
        let fate = match done {
            Ok(()) => Fate::Sent { at_ms: now_ms() },
            Err(Unsent::No(problem, words)) => Fate::Failed { problem, words: words.chars().take(300).collect() },
            Err(Unsent::Unsure) => Fate::Failed { problem: Problem::MailUnsure, words: String::new() },
        };
        let sent = matches!(fate, Fate::Sent { .. });
        let kept = self.change(|book| {
            if let Some(d) = book.drafts.iter_mut().find(|d| d.id == draft.id) {
                d.fate = fate;
            }
            Ok(())
        });
        if let Err(e) = kept {
            tracing::error!(error = %e, "cannot keep what became of a mail");
        }
        if !sent {
            return None;
        }
        let _ = std::fs::remove_dir_all(self.folder(draft.id));
        let to = draft.to.iter().chain(&draft.cc).cloned().collect::<Vec<_>>().join(", ");
        Some(match chinese {
            true => format!("邮件已发送：「{}」，收件人 {to}。", draft.subject),
            false => format!("Mail sent: \"{}\" to {to}.", draft.subject),
        })
    }

    fn build(&self, draft: &Draft) -> Result<Vec<u8>, String> {
        let list = |all: &[String]| Address::new_list(all.iter().map(|a| a.clone().into()).collect());
        let domain = draft.from.split_once('@').map_or("localhost", |(_, d)| d);
        let mut mail = MessageBuilder::new()
            .from(draft.from.clone())
            .to(list(&draft.to))
            .subject(draft.subject.clone())
            .message_id(format!("{}@{domain}", &super::generate_session_token()[..32]))
            .text_body(draft.body.clone());
        if !draft.cc.is_empty() {
            mail = mail.cc(list(&draft.cc));
        }
        if let Some(last) = draft.thread.last() {
            mail = mail.in_reply_to(last.clone()).references(draft.thread.clone());
        }
        for (n, file) in draft.files.iter().enumerate() {
            let bytes = std::fs::read(self.folder(draft.id).join(n.to_string())).map_err(|e| format!("{}: {e}", file.name))?;
            mail = mail.attachment("application/octet-stream", file.name.clone(), bytes);
        }
        mail.write_to_vec().map_err(|e| e.to_string())
    }

    /// What became of the mails of a Bot, for its next turn.
    pub(super) fn news(&self, bot: &str) -> String {
        let old = now_ms().saturating_sub(HEARD_MS);
        let mut out = String::new();
        for draft in lock(&self.book).drafts.iter().filter(|d| d.bot_id == bot) {
            let fate = match &draft.fate {
                Fate::Waiting => "waits for the user",
                Fate::Sending => "is being sent",
                Fate::Failed { .. } => "could not be sent; the user sees why",
                Fate::Sent { at_ms } if *at_ms > old => "was sent by the user",
                Fate::Dropped { at_ms } if *at_ms > old => "was not wanted by the user",
                _ => continue,
            };
            out.push_str(&format!("- draft {} ({:?} to {}): {fate}\n", draft.id, draft.subject, draft.to.join(", ")));
        }
        out
    }
}
