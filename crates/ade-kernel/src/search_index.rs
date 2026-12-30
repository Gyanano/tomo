use std::collections::HashSet;
use std::path::Path;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchDocument {
    pub doc_id: String,
    /// `"bot_file" | "chat_message" | "work_item"`
    pub kind: String,
    pub bot_id: String,
    pub channel_id: String,
    pub work_item_id: Option<u64>,
    pub title: String,
    pub body: String,
    pub source_path: String,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub trust: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub doc_id: String,
    pub kind: String,
    pub bot_id: Option<String>,
    pub channel_id: Option<String>,
    pub work_item_id: Option<u64>,
    pub title: String,
    pub snippet: String,
    pub source_path: Option<String>,
    pub score: f64,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub trust: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStats {
    pub added_or_updated: usize,
    pub removed: usize,
    pub total_docs: usize,
}

pub struct SearchIndex {
    conn: Connection,
}

fn sha256_hex(doc: &SearchDocument) -> String {
    let mut hasher = Sha256::new();
    hasher.update(doc.kind.as_bytes());
    hasher.update(b"\0");
    hasher.update(doc.bot_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(doc.channel_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(doc.title.as_bytes());
    hasher.update(b"\0");
    hasher.update(doc.body.as_bytes());
    hasher.update(b"\0");
    hasher.update(doc.source_path.as_bytes());
    hasher.update(b"\0");
    hasher.update(doc.trust.as_bytes());
    hex::encode(hasher.finalize())
}

fn opt_non_empty(s: String) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn make_snippet(body: &str, query: &str, max_chars: usize) -> String {
    let flat: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = flat.chars().collect();
    // Match body's per-char Unicode lowercasing so contextual Greek sigma (ΟΣ -> οσ vs ος) aligns.
    let q_lower: String = query.trim().chars().flat_map(char::to_lowercase).collect();
    let start_char = if !q_lower.is_empty() {
        // Build lowercase string + byte->original-char-index map so Unicode case expansion
        // (e.g. Turkish 'İ' -> "i\u{0307}") can never push slice indices past `chars.len()`.
        let mut flat_lower = String::with_capacity(flat.len());
        let mut byte_to_char: Vec<usize> = Vec::with_capacity(flat.len());
        for (idx, ch) in chars.iter().enumerate() {
            for lc in ch.to_lowercase() {
                let mut buf = [0u8; 4];
                let enc = lc.encode_utf8(&mut buf);
                flat_lower.push_str(enc);
                for _ in 0..enc.len() {
                    byte_to_char.push(idx);
                }
            }
        }
        if let Some(byte_pos) = flat_lower.find(&q_lower) {
            let match_char = byte_to_char.get(byte_pos).copied().unwrap_or(0);
            match_char.saturating_sub(28).min(chars.len())
        } else {
            0
        }
    } else {
        0
    };
    let end_char = (start_char + max_chars).min(chars.len());
    let slice: String = chars[start_char..end_char].iter().collect();
    let prefix = if start_char > 0 { "…" } else { "" };
    let suffix = if end_char < chars.len() { "…" } else { "" };
    format!("{prefix}{slice}{suffix}")
}

/// Converts arbitrary user query text into a safe FTS5 MATCH query string.
/// Quotes each term so special characters (`-`, `:`, `(`, `*`, `"`) never break syntax.
pub fn sanitize_fts_query(raw: &str) -> Option<String> {
    let mut terms = Vec::new();
    let mut cur = String::new();
    for ch in raw.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            cur.push(ch);
        } else if !cur.is_empty() {
            terms.push(format!("\"{}\"*", cur.replace('"', "")));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        terms.push(format!("\"{}\"*", cur.replace('"', "")));
    }
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" AND "))
    }
}

impl SearchIndex {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create search index dir: {e}"))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| format!("failed to open search db {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Self::init_schema(conn)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory()
            .map_err(|e| format!("failed to open in-memory search db: {e}"))?;
        Self::init_schema(conn)
    }

    fn init_schema(conn: Connection) -> Result<Self, String> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS index_meta (
                 doc_id TEXT PRIMARY KEY,
                 content_hash TEXT NOT NULL,
                 trust TEXT NOT NULL DEFAULT ''
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS tomo_fts USING fts5(
                 doc_id UNINDEXED,
                 kind UNINDEXED,
                 bot_id UNINDEXED,
                 channel_id UNINDEXED,
                 work_item_id UNINDEXED,
                 title,
                 body,
                 source_path UNINDEXED,
                 updated_at_ms UNINDEXED,
                 tokenize = 'unicode61 remove_diacritics 2'
             );",
        )
        .map_err(|e| format!("failed to initialize search FTS5 schema: {e}"))?;
        // Idempotent migration for pre-existing search.db created before the `trust` column existed.
        let mut has_trust = false;
        {
            let mut stmt = conn
                .prepare("PRAGMA table_info(index_meta)")
                .map_err(|e| format!("failed to inspect index_meta schema: {e}"))?;
            let cols = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(|e| format!("failed to read index_meta columns: {e}"))?;
            for c in cols {
                if c.map_err(|e| format!("index_meta column error: {e}"))? == "trust" {
                    has_trust = true;
                    break;
                }
            }
        }
        if !has_trust {
            conn.execute(
                "ALTER TABLE index_meta ADD COLUMN trust TEXT NOT NULL DEFAULT ''",
                [],
            )
            .map_err(|e| format!("failed to migrate index_meta.trust column: {e}"))?;
        }
        Ok(Self { conn })
    }

    pub fn doc_count(&self) -> Result<usize, String> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM index_meta", [], |row| row.get(0))
            .map_err(|e| format!("failed to count indexed docs: {e}"))?;
        Ok(count.max(0) as usize)
    }

    /// Incrementally synchronizes `docs` against `index_meta` using SHA-256 content hashes.
    pub fn sync_documents(&mut self, docs: &[SearchDocument]) -> Result<SyncStats, String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("failed to begin search sync tx: {e}"))?;

        let mut existing = std::collections::HashMap::<String, String>::new();
        {
            let mut stmt = tx
                .prepare("SELECT doc_id, content_hash FROM index_meta")
                .map_err(|e| format!("failed to read index_meta: {e}"))?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                .map_err(|e| format!("failed to iterate index_meta: {e}"))?;
            for r in rows {
                let (id, hash) = r.map_err(|e| format!("index_meta row error: {e}"))?;
                existing.insert(id, hash);
            }
        }

        let mut seen = HashSet::with_capacity(docs.len());
        let mut added_or_updated = 0usize;

        {
            let mut del_fts = tx
                .prepare("DELETE FROM tomo_fts WHERE doc_id = ?1")
                .map_err(|e| e.to_string())?;
            let mut ins_fts = tx
                .prepare(
                    "INSERT INTO tomo_fts (doc_id, kind, bot_id, channel_id, work_item_id, title, body, source_path, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )
                .map_err(|e| e.to_string())?;
            let mut upsert_meta = tx
                .prepare(
                    "INSERT INTO index_meta (doc_id, content_hash, trust) VALUES (?1, ?2, ?3)
                     ON CONFLICT(doc_id) DO UPDATE SET content_hash = excluded.content_hash, trust = excluded.trust",
                )
                .map_err(|e| e.to_string())?;

            for doc in docs {
                seen.insert(doc.doc_id.as_str());
                let hash = sha256_hex(doc);
                if existing.get(&doc.doc_id).map(String::as_str) == Some(hash.as_str()) {
                    continue;
                }
                del_fts
                    .execute(params![&doc.doc_id])
                    .map_err(|e| e.to_string())?;
                ins_fts
                    .execute(params![
                        &doc.doc_id,
                        &doc.kind,
                        &doc.bot_id,
                        &doc.channel_id,
                        doc.work_item_id.map(|v| v as i64).unwrap_or(-1),
                        &doc.title,
                        &doc.body,
                        &doc.source_path,
                        doc.updated_at_ms as i64,
                    ])
                    .map_err(|e| e.to_string())?;
                upsert_meta
                    .execute(params![&doc.doc_id, &hash, &doc.trust])
                    .map_err(|e| e.to_string())?;
                added_or_updated += 1;
            }
        }

        let mut removed = 0usize;
        {
            let mut del_fts = tx
                .prepare("DELETE FROM tomo_fts WHERE doc_id = ?1")
                .map_err(|e| e.to_string())?;
            let mut del_meta = tx
                .prepare("DELETE FROM index_meta WHERE doc_id = ?1")
                .map_err(|e| e.to_string())?;
            for old_id in existing.keys() {
                if !seen.contains(old_id.as_str()) {
                    del_fts.execute(params![old_id]).map_err(|e| e.to_string())?;
                    del_meta.execute(params![old_id]).map_err(|e| e.to_string())?;
                    removed += 1;
                }
            }
        }

        tx.commit().map_err(|e| format!("failed to commit search sync: {e}"))?;
        Ok(SyncStats {
            added_or_updated,
            removed,
            total_docs: docs.len(),
        })
    }

    pub fn search(
        &self,
        query: &str,
        kind_filter: Option<&str>,
        bot_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHit>, String> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let max_hits = limit.clamp(1, 50);
        let kind_clean = kind_filter.map(str::trim).filter(|s| !s.is_empty());
        let bot_clean = bot_filter.map(str::trim).filter(|s| !s.is_empty());

        let mut hits = Vec::new();
        let mut seen_ids = HashSet::new();

        // 1. Primary FTS5 BM25 search.
        if let Some(fts_q) = sanitize_fts_query(trimmed) {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT tomo_fts.doc_id, tomo_fts.kind, tomo_fts.bot_id, tomo_fts.channel_id, tomo_fts.work_item_id, tomo_fts.title, tomo_fts.body, tomo_fts.source_path, tomo_fts.updated_at_ms, bm25(tomo_fts) AS rank, COALESCE(m.trust, '')
                     FROM tomo_fts
                     LEFT JOIN index_meta m ON m.doc_id = tomo_fts.doc_id
                     WHERE tomo_fts MATCH ?1
                       AND (?2 IS NULL OR tomo_fts.kind = ?2)
                       AND (?3 IS NULL OR tomo_fts.bot_id = ?3)
                     ORDER BY rank ASC
                     LIMIT ?4",
                )
                .map_err(|e| format!("FTS5 prepare failed: {e}"))?;
            let rows = stmt
                .query_map(
                    params![fts_q, kind_clean, bot_clean, max_hits as i64],
                    |row| {
                        let wid_i64: i64 = row.get(4)?;
                        let body: String = row.get(6)?;
                        let doc_id: String = row.get(0)?;
                        let rank: f64 = row.get(9)?;
                        Ok(SearchHit {
                            doc_id,
                            kind: row.get(1)?,
                            bot_id: opt_non_empty(row.get(2)?),
                            channel_id: opt_non_empty(row.get(3)?),
                            work_item_id: if wid_i64 >= 0 { Some(wid_i64 as u64) } else { None },
                            title: row.get(5)?,
                            snippet: make_snippet(&body, trimmed, 140),
                            source_path: opt_non_empty(row.get(7)?),
                            score: -rank,
                            updated_at_ms: row.get::<_, i64>(8)?.max(0) as u64,
                            trust: opt_non_empty(row.get(10)?),
                        })
                    },
                )
                .map_err(|e| format!("FTS5 query failed: {e}"))?;
            for r in rows {
                let hit = r.map_err(|e| format!("FTS5 row error: {e}"))?;
                seen_ids.insert(hit.doc_id.clone());
                hits.push(hit);
            }
        }

        // 2. Parameterized LIKE fallback (essential for 1-2 char CJK substrings).
        if hits.len() < max_hits {
            let escaped = trimmed
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            let pattern = format!("%{escaped}%");
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT tomo_fts.doc_id, tomo_fts.kind, tomo_fts.bot_id, tomo_fts.channel_id, tomo_fts.work_item_id, tomo_fts.title, tomo_fts.body, tomo_fts.source_path, tomo_fts.updated_at_ms, COALESCE(m.trust, '')
                     FROM tomo_fts
                     LEFT JOIN index_meta m ON m.doc_id = tomo_fts.doc_id
                     WHERE (tomo_fts.title LIKE ?1 ESCAPE '\\' OR tomo_fts.body LIKE ?1 ESCAPE '\\')
                       AND (?2 IS NULL OR tomo_fts.kind = ?2)
                       AND (?3 IS NULL OR tomo_fts.bot_id = ?3)
                     ORDER BY tomo_fts.updated_at_ms DESC
                     LIMIT ?4",
                )
                .map_err(|e| format!("fallback LIKE prepare failed: {e}"))?;
            let rows = stmt
                .query_map(
                    params![pattern, kind_clean, bot_clean, max_hits as i64],
                    |row| {
                        let wid_i64: i64 = row.get(4)?;
                        let body: String = row.get(6)?;
                        Ok(SearchHit {
                            doc_id: row.get(0)?,
                            kind: row.get(1)?,
                            bot_id: opt_non_empty(row.get(2)?),
                            channel_id: opt_non_empty(row.get(3)?),
                            work_item_id: if wid_i64 >= 0 { Some(wid_i64 as u64) } else { None },
                            title: row.get(5)?,
                            snippet: make_snippet(&body, trimmed, 140),
                            source_path: opt_non_empty(row.get(7)?),
                            score: 0.1,
                            updated_at_ms: row.get::<_, i64>(8)?.max(0) as u64,
                            trust: opt_non_empty(row.get(9)?),
                        })
                    },
                )
                .map_err(|e| format!("fallback LIKE query failed: {e}"))?;
            for r in rows {
                if hits.len() >= max_hits {
                    break;
                }
                let hit = r.map_err(|e| format!("LIKE row error: {e}"))?;
                if seen_ids.insert(hit.doc_id.clone()) {
                    hits.push(hit);
                }
            }
        }

        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(id: &str, kind: &str, title: &str, body: &str, bot: &str) -> SearchDocument {
        SearchDocument {
            doc_id: id.into(),
            kind: kind.into(),
            bot_id: bot.into(),
            channel_id: if bot.is_empty() {
                "superagent".into()
            } else {
                format!("bot:{bot}")
            },
            work_item_id: None,
            title: title.into(),
            body: body.into(),
            source_path: String::new(),
            updated_at_ms: 1000,
            trust: String::new(),
        }
    }

    #[test]
    fn incremental_sync_fts5_cjk_and_special_chars() {
        let mut idx = SearchIndex::open_in_memory().unwrap();
        let docs = vec![
            doc("d1", "bot_file", "Architecture Notes", "SQLite FTS5 incremental sync design", "arch"),
            doc("d2", "chat_message", "UI Discussion", "我们昨天讨论了侧边栏置顶和右键菜单优化", "ui"),
            doc("d3", "work_item", "Fix proxy bug", "HTTPS_PROXY precedence over ALL_PROXY", "ops"),
        ];
        let s1 = idx.sync_documents(&docs).unwrap();
        assert_eq!(s1.added_or_updated, 3);
        assert_eq!(s1.removed, 0);
        assert_eq!(s1.total_docs, 3);

        // Re-syncing identical docs skips writes.
        let s2 = idx.sync_documents(&docs).unwrap();
        assert_eq!(s2.added_or_updated, 0);

        // English FTS5 ranking.
        let hits = idx.search("incremental sync", None, None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].doc_id, "d1");

        // 2-char CJK substring via fallback LIKE.
        let cjk_hits = idx.search("置顶", Some("chat_message"), None, 10).unwrap();
        assert_eq!(cjk_hits.len(), 1);
        assert_eq!(cjk_hits[0].doc_id, "d2");

        // Special FTS5 punctuation must never error.
        let weird = idx.search("foo-bar: (baz)* \"unclosed", None, None, 10).unwrap();
        assert!(weird.is_empty());

        // Removing a doc deletes it from the index.
        let s3 = idx.sync_documents(&docs[..2]).unwrap();
        assert_eq!(s3.removed, 1);
        assert_eq!(idx.doc_count().unwrap(), 2);
    }

    #[test]
    fn make_snippet_and_recall_handle_unicode_lowercase_expansion() {
        let mut idx = SearchIndex::open_in_memory().unwrap();
        let body = format!("{} needle", "İ".repeat(40));
        idx.sync_documents(&[doc("u1", "chat_message", "Unicode", &body, "")]).unwrap();
        let hits = idx.search("needle", None, None, 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].snippet.contains("needle"));
    }

    #[test]
    fn make_snippet_locates_greek_final_sigma_after_long_prefix() {
        let body = format!("{} ΟΣ tail", "a".repeat(200));
        let snippet = make_snippet(&body, "ΟΣ", 140);
        assert!(snippet.contains("ΟΣ"), "snippet missed Greek match: {snippet}");
    }

    #[test]
    fn search_index_persists_trust_and_migrates_legacy_schema() {
        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("legacy-search.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE index_meta (doc_id TEXT PRIMARY KEY, content_hash TEXT NOT NULL);
                 CREATE VIRTUAL TABLE tomo_fts USING fts5(
                     doc_id UNINDEXED, kind UNINDEXED, bot_id UNINDEXED, channel_id UNINDEXED,
                     work_item_id UNINDEXED, title, body, source_path UNINDEXED, updated_at_ms UNINDEXED,
                     tokenize = 'unicode61 remove_diacritics 2'
                 );",
            )
            .unwrap();
        }
        let mut idx = SearchIndex::open(&db_path).unwrap();
        let mut d = doc("chat:42", "chat_message", "superagent", "ExternalAlpha summary", "");
        d.trust = "untrusted_external".into();
        idx.sync_documents(&[d]).unwrap();
        let hits = idx.search("ExternalAlpha", None, None, 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].trust.as_deref(), Some("untrusted_external"));
    }
}
