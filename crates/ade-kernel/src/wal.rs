use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use ade_policy::{ApprovalToken, CapSet, ScopedGrant};
use ade_proto::{
    ActionClass, ActionManifest, ArtifactRef, AttemptId, DeferredLaunchPhase, EffectId,
    EffectPhase, EventEnvelope, GrantId, HeavyPhase, KernelDomainEvent, Principal, RepoInstanceId,
    TokenId, TrustLevel,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::KernelError;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectRecord {
    pub effect_id: EffectId,
    pub attempt_id: AttemptId,
    pub action_class: ActionClass,
    pub target_resource: String,
    pub operation_id: String,
    pub phase: EffectPhase,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeavyReservationRecord {
    pub permit_id: u64,
    pub attempt_id: AttemptId,
    pub phase: HeavyPhase,
    pub os_identity_json: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredArtifactMeta {
    pub content_hash: String,
    pub producer_json: String,
    pub trust: TrustLevel,
    pub quarantined: bool,
    pub tombstoned: bool,
}

pub type DeferredLaunchRecord = (u64, DeferredLaunchPhase, u32, u32, Vec<u64>);

/// Secret-pattern heuristic for patch artifact quarantine (spec §3 Domain 4 / §6.3).
/// Patch text is NEVER rewritten with `[REDACTED]`; hits trigger quarantine + inbox alert.
pub fn patch_contains_secret_indicator(content: &str) -> bool {
    const INDICATORS: &[&str] = &[
        "BEGIN RSA PRIVATE KEY",
        "BEGIN OPENSSH PRIVATE KEY",
        "BEGIN PRIVATE KEY",
        "ghp_",
        "github_pat_",
        "sk-ant-",
        "AKIA",
    ];
    INDICATORS.iter().any(|p| content.contains(p))
}

/// SQLite WAL durable store enforcing atomic Tx1/Tx2/Tx3 and fail-stop semantics on WAL error.
pub struct WalStore {
    conn: Connection,
    halted: AtomicBool,
}

impl WalStore {
    pub fn open(path: &Path) -> Result<Self, KernelError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self, KernelError> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, KernelError> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;

             CREATE TABLE IF NOT EXISTS wal_events (
                 seq_id INTEGER PRIMARY KEY,
                 schema_version INTEGER NOT NULL,
                 event_id INTEGER NOT NULL UNIQUE,
                 envelope_json TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS consumed_tokens (
                 token_id INTEGER PRIMARY KEY,
                 attempt_id INTEGER NOT NULL,
                 attempt_epoch INTEGER NOT NULL,
                 request_id INTEGER NOT NULL,
                 manifest_digest TEXT NOT NULL,
                 policy_revision INTEGER NOT NULL,
                 effect_id INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS scoped_grants (
                 grant_id INTEGER PRIMARY KEY,
                 action_class TEXT NOT NULL,
                 target_pattern TEXT NOT NULL,
                 remaining_uses INTEGER NOT NULL,
                 expires_at_ms INTEGER NOT NULL,
                 policy_revision INTEGER NOT NULL,
                 issued_by_json TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS effect_ledger (
                 effect_id INTEGER PRIMARY KEY,
                 attempt_id INTEGER NOT NULL,
                 action_class TEXT NOT NULL,
                 target_resource TEXT NOT NULL,
                 operation_id TEXT NOT NULL,
                 phase TEXT NOT NULL,
                 detail TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS artifacts (
                 artifact_id TEXT NOT NULL,
                 version INTEGER NOT NULL,
                 content_hash TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 trust TEXT NOT NULL,
                 producer_json TEXT NOT NULL,
                 derived_from_json TEXT NOT NULL,
                 content TEXT NOT NULL,
                 quarantined INTEGER NOT NULL DEFAULT 0,
                 tombstoned INTEGER NOT NULL DEFAULT 0,
                 tombstone_reason TEXT,
                 PRIMARY KEY (artifact_id, version)
             );

             CREATE TABLE IF NOT EXISTS heavy_reservations (
                 permit_id INTEGER PRIMARY KEY,
                 attempt_id INTEGER NOT NULL,
                 phase TEXT NOT NULL,
                 os_identity_json TEXT
             );

             CREATE TABLE IF NOT EXISTS deferred_launches (
                 work_item_id INTEGER PRIMARY KEY,
                 phase TEXT NOT NULL,
                 candidate_count INTEGER NOT NULL,
                 spawn_budget INTEGER NOT NULL DEFAULT 0,
                 verify_recipe_digest TEXT NOT NULL,
                 claimed_attempts_json TEXT NOT NULL DEFAULT '[]'
             );

             CREATE TABLE IF NOT EXISTS kernel_meta (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS open_attentions (
                 attempt_id INTEGER NOT NULL,
                 dedupe_key TEXT NOT NULL,
                 PRIMARY KEY (attempt_id, dedupe_key)
             );",
        )?;
        // Safe additive column migration for existing v2/v3 WAL files.
        let _ = conn.execute(
            "ALTER TABLE deferred_launches ADD COLUMN spawn_budget INTEGER NOT NULL DEFAULT 0",
            [],
        );
        Ok(Self {
            conn,
            halted: AtomicBool::new(false),
        })
    }

    fn check_not_halted(&self) -> Result<(), KernelError> {
        if self.halted.load(Ordering::SeqCst) {
            return Err(KernelError::WalHalted);
        }
        Ok(())
    }

    pub fn is_halted(&self) -> bool {
        self.halted.load(Ordering::SeqCst)
    }

    /// Trip the fail-stop latch (also used in fault-injection tests).
    pub fn trip_halt(&self) {
        self.halted.store(true, Ordering::SeqCst);
    }

    fn record_wal_error<T>(&self, res: Result<T, rusqlite::Error>) -> Result<T, KernelError> {
        match res {
            Ok(v) => Ok(v),
            Err(e) => {
                self.halted.store(true, Ordering::SeqCst);
                Err(KernelError::Wal(e))
            }
        }
    }

    pub fn append_event(&mut self, env: &EventEnvelope) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let json = serde_json::to_string(env)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let res = (|| -> rusqlite::Result<()> {
            tx.execute(
                "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
                params![env.seq_id as i64, env.schema_version as i64, env.event_id as i64, json],
            )?;
            match &env.payload {
                KernelDomainEvent::AttentionRaised { attention } => {
                    if let Some(aid) = attention.attempt_id.or(env.attempt_id) {
                        tx.execute(
                            "INSERT OR IGNORE INTO open_attentions (attempt_id, dedupe_key) VALUES (?1, ?2)",
                            params![aid.0 as i64, &attention.dedupe_key],
                        )?;
                    }
                }
                KernelDomainEvent::AttentionResolved { dedupe_key, .. } => {
                    if let Some(aid) = env.attempt_id {
                        tx.execute(
                            "DELETE FROM open_attentions WHERE attempt_id = ?1 AND dedupe_key = ?2",
                            params![aid.0 as i64, dedupe_key],
                        )?;
                    }
                }
                _ => {}
            }
            tx.commit()
        })();
        self.record_wal_error(res)?;
        Ok(())
    }

    pub fn load_raw_events(&self) -> Result<Vec<(u64, u16, String)>, KernelError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq_id, schema_version, envelope_json FROM wal_events ORDER BY seq_id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    r.get::<_, i64>(1)? as u16,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn persist_scoped_grant(
        &mut self,
        grant: &ScopedGrant,
        env: &EventEnvelope,
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let issued_by = serde_json::to_string(&grant.issued_by)?;
        let action_class = serde_json::to_string(&grant.action_class)?;
        let env_json = serde_json::to_string(env)?;
        let r = (|| -> rusqlite::Result<()> {
            tx.execute(
                "INSERT INTO scoped_grants (grant_id, action_class, target_pattern, remaining_uses, expires_at_ms, policy_revision, issued_by_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    grant.grant_id.0 as i64,
                    action_class,
                    grant.target_pattern,
                    grant.remaining_uses as i64,
                    grant.expires_at_ms as i64,
                    grant.policy_revision as i64,
                    issued_by,
                ],
            )?;
            tx.execute(
                "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
                params![env.seq_id as i64, env.schema_version as i64, env.event_id as i64, env_json],
            )?;
            tx.commit()
        })();
        self.record_wal_error(r)
    }

    pub fn load_scoped_grants(&self) -> Result<Vec<ScopedGrant>, KernelError> {
        let mut stmt = self.conn.prepare(
            "SELECT grant_id, action_class, target_pattern, remaining_uses, expires_at_ms, policy_revision, issued_by_json
             FROM scoped_grants ORDER BY grant_id ASC",
        )?;
        let mut out = Vec::new();
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)? as u64,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)? as u32,
                r.get::<_, i64>(4)? as u64,
                r.get::<_, i64>(5)? as u64,
                r.get::<_, String>(6)?,
            ))
        })?;
        for row in rows {
            let (id, cls_s, pat, rem, exp, rev, by_s) = row?;
            out.push(ScopedGrant {
                grant_id: GrantId(id),
                action_class: serde_json::from_str(&cls_s)?,
                target_pattern: pat,
                remaining_uses: rem,
                expires_at_ms: exp,
                policy_revision: rev,
                issued_by: serde_json::from_str(&by_s)?,
            });
        }
        Ok(out)
    }

    /// Tx1 (OneShotApproval): atomically consume `ApprovalToken` by value + insert `EffectRecord(Intent)` + append event.
    pub fn tx1_consume_token_and_record_intent(
        &mut self,
        token: ApprovalToken,
        manifest: &ActionManifest,
        effect: &EffectRecord,
        env: &EventEnvelope,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let receipt = token.consume(manifest, now_ms)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let digest_hex = hex::encode(receipt.manifest_digest);
        let cls_json = serde_json::to_string(&effect.action_class)?;
        let phase_json = serde_json::to_string(&EffectPhase::Intent)?;
        let env_json = serde_json::to_string(env)?;
        let r = (|| -> rusqlite::Result<()> {
            tx.execute(
                "INSERT INTO consumed_tokens (token_id, attempt_id, attempt_epoch, request_id, manifest_digest, policy_revision, effect_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    receipt.token_id.0 as i64,
                    receipt.attempt_id.0 as i64,
                    receipt.attempt_epoch.0 as i64,
                    receipt.request_id.0 as i64,
                    digest_hex,
                    receipt.policy_revision as i64,
                    effect.effect_id.0 as i64,
                ],
            )?;
            tx.execute(
                "INSERT INTO effect_ledger (effect_id, attempt_id, action_class, target_resource, operation_id, phase, detail)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    effect.effect_id.0 as i64,
                    effect.attempt_id.0 as i64,
                    cls_json,
                    effect.target_resource,
                    effect.operation_id,
                    phase_json,
                    effect.detail,
                ],
            )?;
            tx.execute(
                "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
                params![env.seq_id as i64, env.schema_version as i64, env.event_id as i64, env_json],
            )?;
            tx.commit()
        })();
        self.record_wal_error(r)
    }

    /// Tx1 (AutoAllow): atomically insert `EffectRecord(Intent)` + append event.
    pub fn tx1_record_auto_allow_intent(
        &mut self,
        effect: &EffectRecord,
        env: &EventEnvelope,
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let cls_json = serde_json::to_string(&effect.action_class)?;
        let phase_json = serde_json::to_string(&EffectPhase::Intent)?;
        let env_json = serde_json::to_string(env)?;
        let r = (|| -> rusqlite::Result<()> {
            tx.execute(
                "INSERT INTO effect_ledger (effect_id, attempt_id, action_class, target_resource, operation_id, phase, detail)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    effect.effect_id.0 as i64,
                    effect.attempt_id.0 as i64,
                    cls_json,
                    effect.target_resource,
                    effect.operation_id,
                    phase_json,
                    effect.detail,
                ],
            )?;
            tx.execute(
                "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
                params![env.seq_id as i64, env.schema_version as i64, env.event_id as i64, env_json],
            )?;
            tx.commit()
        })();
        self.record_wal_error(r)
    }

    /// Tx1 (ScopedGrant): atomically deduct grant (bounded by EffectiveCap per F07)
    /// + insert `EffectRecord(Intent)` + append event.
    #[allow(clippy::too_many_arguments)]
    pub fn tx1_deduct_scoped_grant_and_record_intent(
        &mut self,
        grant: &mut ScopedGrant,
        action_class: ActionClass,
        effective_cap: CapSet,
        target: &str,
        policy_revision: u64,
        now_ms: u64,
        protected_branch_patterns: &[String],
        effect: &EffectRecord,
        env: &EventEnvelope,
    ) -> Result<GrantId, KernelError> {
        self.check_not_halted()?;
        let mut candidate = grant.clone();
        let gid = candidate.try_deduct(
            action_class,
            effective_cap,
            target,
            policy_revision,
            now_ms,
            protected_branch_patterns,
        )?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let cls_json = serde_json::to_string(&effect.action_class)?;
        let phase_json = serde_json::to_string(&EffectPhase::Intent)?;
        let env_json = serde_json::to_string(env)?;
        let r = (|| -> rusqlite::Result<()> {
            let changed = tx.execute(
                "UPDATE scoped_grants SET remaining_uses = ?1 WHERE grant_id = ?2 AND remaining_uses = ?3",
                params![
                    candidate.remaining_uses as i64,
                    gid.0 as i64,
                    grant.remaining_uses as i64
                ],
            )?;
            if changed != 1 {
                return Err(rusqlite::Error::StatementChangedRows(changed));
            }
            tx.execute(
                "INSERT INTO effect_ledger (effect_id, attempt_id, action_class, target_resource, operation_id, phase, detail)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    effect.effect_id.0 as i64,
                    effect.attempt_id.0 as i64,
                    cls_json,
                    effect.target_resource,
                    effect.operation_id,
                    phase_json,
                    effect.detail,
                ],
            )?;
            tx.execute(
                "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
                params![env.seq_id as i64, env.schema_version as i64, env.event_id as i64, env_json],
            )?;
            tx.commit()
        })();
        self.record_wal_error(r)?;
        grant.remaining_uses = candidate.remaining_uses;
        Ok(gid)
    }

    /// Tx2: assert `phase == Intent` (blocks blind retry of `Unknown`/`Dispatching`!) and transition to `Dispatching`.
    pub fn tx2_mark_dispatching(
        &mut self,
        effect_id: EffectId,
        env: &EventEnvelope,
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let cur = self.get_effect_phase(effect_id)?;
        if !cur.can_dispatch() {
            return Err(KernelError::EffectNotDispatchable(effect_id.0, cur));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let disp_json = serde_json::to_string(&EffectPhase::Dispatching)?;
        let intent_json = serde_json::to_string(&EffectPhase::Intent)?;
        let env_json = serde_json::to_string(env)?;
        let r = (|| -> rusqlite::Result<()> {
            let changed = tx.execute(
                "UPDATE effect_ledger SET phase = ?1 WHERE effect_id = ?2 AND phase = ?3",
                params![disp_json, effect_id.0 as i64, intent_json],
            )?;
            if changed != 1 {
                return Err(rusqlite::Error::StatementChangedRows(changed));
            }
            tx.execute(
                "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
                params![env.seq_id as i64, env.schema_version as i64, env.event_id as i64, env_json],
            )?;
            tx.commit()
        })();
        self.record_wal_error(r)
    }

    /// Tx3: finalize effect phase (`Committed`, `FailedProven`, `Unknown`, or `CancelledBeforeDispatch`).
    pub fn tx3_finalize_effect(
        &mut self,
        effect_id: EffectId,
        new_phase: EffectPhase,
        detail: &str,
        env: &EventEnvelope,
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let phase_json = serde_json::to_string(&new_phase)?;
        let env_json = serde_json::to_string(env)?;
        let r = (|| -> rusqlite::Result<()> {
            tx.execute(
                "UPDATE effect_ledger SET phase = ?1, detail = ?2 WHERE effect_id = ?3",
                params![phase_json, detail, effect_id.0 as i64],
            )?;
            tx.execute(
                "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
                params![env.seq_id as i64, env.schema_version as i64, env.event_id as i64, env_json],
            )?;
            tx.commit()
        })();
        self.record_wal_error(r)
    }

    pub fn get_effect_phase(&self, effect_id: EffectId) -> Result<EffectPhase, KernelError> {
        let phase_s: String = self
            .conn
            .query_row(
                "SELECT phase FROM effect_ledger WHERE effect_id = ?1",
                params![effect_id.0 as i64],
                |r| r.get(0),
            )
            .map_err(|_| KernelError::NotFound(format!("effect {}", effect_id.0)))?;
        Ok(serde_json::from_str(&phase_s)?)
    }

    pub fn load_effects(&self) -> Result<Vec<EffectRecord>, KernelError> {
        let mut stmt = self.conn.prepare(
            "SELECT effect_id, attempt_id, action_class, target_resource, operation_id, phase, detail
             FROM effect_ledger ORDER BY effect_id ASC",
        )?;
        let mut out = Vec::new();
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)? as u64,
                r.get::<_, i64>(1)? as u64,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?;
        for row in rows {
            let (eid, aid, cls, tgt, op_id, ph, detail) = row?;
            out.push(EffectRecord {
                effect_id: EffectId(eid),
                attempt_id: AttemptId(aid),
                action_class: serde_json::from_str(&cls)?,
                target_resource: tgt,
                operation_id: op_id,
                phase: serde_json::from_str(&ph)?,
                detail,
            });
        }
        Ok(out)
    }

    pub fn is_token_consumed(&self, token_id: TokenId) -> Result<bool, KernelError> {
        let hit: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM consumed_tokens WHERE token_id = ?1",
                params![token_id.0 as i64],
                |r| r.get(0),
            )
            .optional()?;
        Ok(hit.is_some())
    }

    /// Immutable conditional artifact insert (T3).
    /// Same `(id, version, content_hash)` is idempotent; same `(id, version)` with different hash fails.
    /// Patch artifacts hitting secret indicators are QUARANTINED (never rewritten with `[REDACTED]`).
    #[allow(clippy::too_many_arguments)]
    pub fn publish_artifact(
        &mut self,
        artifact_ref: &ArtifactRef,
        kind: &str,
        producer: &Principal,
        derived_from: &[ArtifactRef],
        content: &str,
        base_trust: TrustLevel,
    ) -> Result<(TrustLevel, bool /* quarantined */), KernelError> {
        self.check_not_halted()?;
        let actual_hash: [u8; 32] = Sha256::digest(content.as_bytes()).into();
        if actual_hash != artifact_ref.content_hash {
            return Err(KernelError::ArtifactConflict(format!(
                "content_hash mismatch for {}@{}",
                artifact_ref.id.0, artifact_ref.version
            )));
        }
        let hash_hex = hex::encode(artifact_ref.content_hash);
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT content_hash FROM artifacts WHERE artifact_id = ?1 AND version = ?2",
                params![artifact_ref.id.0, artifact_ref.version as i64],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(prev_hash) = existing {
            if prev_hash == hash_hex {
                let trust = self.compute_derived_trust(base_trust, derived_from)?;
                return Ok((trust, kind == "patch" && patch_contains_secret_indicator(content)));
            }
            return Err(KernelError::ArtifactConflict(format!(
                "{}@{}",
                artifact_ref.id.0, artifact_ref.version
            )));
        }

        let trust = self.compute_derived_trust(base_trust, derived_from)?;
        let quarantined = kind == "patch" && patch_contains_secret_indicator(content);
        let r = self.conn.execute(
            "INSERT INTO artifacts (artifact_id, version, content_hash, kind, trust, producer_json, derived_from_json, content, quarantined, tombstoned)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0)",
            params![
                artifact_ref.id.0,
                artifact_ref.version as i64,
                hash_hex,
                kind,
                serde_json::to_string(&trust)?,
                serde_json::to_string(producer)?,
                serde_json::to_string(derived_from)?,
                content,
                if quarantined { 1i64 } else { 0i64 },
            ],
        );
        self.record_wal_error(r)?;
        Ok((trust, quarantined))
    }

    fn compute_derived_trust(
        &self,
        base_trust: TrustLevel,
        derived_from: &[ArtifactRef],
    ) -> Result<TrustLevel, KernelError> {
        let mut t = base_trust;
        for dep in derived_from {
            let dep_trust_s: Option<String> = self
                .conn
                .query_row(
                    "SELECT trust FROM artifacts WHERE artifact_id = ?1 AND version = ?2",
                    params![dep.id.0, dep.version as i64],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(s) = dep_trust_s {
                let dt: TrustLevel = serde_json::from_str(&s)?;
                t = TrustLevel::min_trust(t, dt);
            } else {
                t = TrustLevel::min_trust(t, TrustLevel::UntrustedExternal);
            }
        }
        Ok(t)
    }

    pub fn tombstone_artifact(
        &mut self,
        artifact_ref: &ArtifactRef,
        reason: &str,
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let r = self.conn.execute(
            "UPDATE artifacts SET tombstoned = 1, tombstone_reason = ?1 WHERE artifact_id = ?2 AND version = ?3",
            params![reason, artifact_ref.id.0, artifact_ref.version as i64],
        );
        self.record_wal_error(r)?;
        Ok(())
    }

    pub fn upsert_heavy_reservation(&mut self, rec: &HeavyReservationRecord) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let r = self.conn.execute(
            "INSERT INTO heavy_reservations (permit_id, attempt_id, phase, os_identity_json)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(permit_id) DO UPDATE SET phase = excluded.phase, os_identity_json = excluded.os_identity_json",
            params![
                rec.permit_id as i64,
                rec.attempt_id.0 as i64,
                serde_json::to_string(&rec.phase)?,
                rec.os_identity_json,
            ],
        );
        self.record_wal_error(r)?;
        Ok(())
    }

    pub fn load_heavy_reservations(&self) -> Result<Vec<HeavyReservationRecord>, KernelError> {
        let mut stmt = self.conn.prepare(
            "SELECT permit_id, attempt_id, phase, os_identity_json FROM heavy_reservations ORDER BY permit_id ASC",
        )?;
        let mut out = Vec::new();
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)? as u64,
                r.get::<_, i64>(1)? as u64,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        for row in rows {
            let (pid, aid, ph, idj) = row?;
            out.push(HeavyReservationRecord {
                permit_id: pid,
                attempt_id: AttemptId(aid),
                phase: serde_json::from_str(&ph)?,
                os_identity_json: idj,
            });
        }
        Ok(out)
    }

    pub fn load_artifact_content(&self, artifact_ref: &ArtifactRef) -> Result<Option<(String, bool, bool)>, KernelError> {
        let row: Option<(String, i64, i64)> = self
            .conn
            .query_row(
                "SELECT content, quarantined, tombstoned FROM artifacts WHERE artifact_id = ?1 AND version = ?2",
                params![artifact_ref.id.0, artifact_ref.version as i64],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row.map(|(c, q, t)| (c, q != 0, t != 0)))
    }

    // ==================== v2.1 (Wave E) Durable WAL Primitives ====================

    /// Unified multi-event atomic commit (one SQLite IMMEDIATE transaction = one TxPlan).
    pub fn append_events_atomic(&mut self, envs: &[EventEnvelope]) -> Result<(), KernelError> {
        self.check_not_halted()?;
        if envs.is_empty() {
            return Ok(());
        }
        let encoded: Vec<(i64, i64, i64, String)> = envs
            .iter()
            .map(|e| {
                Ok((
                    e.seq_id as i64,
                    e.schema_version as i64,
                    e.event_id as i64,
                    serde_json::to_string(e)?,
                ))
            })
            .collect::<Result<_, KernelError>>()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let r = (|| -> rusqlite::Result<()> {
            for (seq, ver, eid, json) in encoded {
                tx.execute(
                    "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
                    params![seq, ver, eid, json],
                )?;
            }
            tx.commit()
        })();
        self.record_wal_error(r)
    }

    /// Loads full authoritative artifact metadata (hash, producer, trust, quarantine, tombstone).
    pub fn load_artifact_meta(
        &self,
        artifact_ref: &ArtifactRef,
    ) -> Result<Option<StoredArtifactMeta>, KernelError> {
        let row: Option<(String, String, String, i64, i64)> = self
            .conn
            .query_row(
                "SELECT content_hash, producer_json, trust, quarantined, tombstoned
                 FROM artifacts WHERE artifact_id = ?1 AND version = ?2",
                params![artifact_ref.id.0, artifact_ref.version as i64],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        match row {
            Some((content_hash, producer_json, trust_s, q, t)) => {
                let trust: TrustLevel = serde_json::from_str(&trust_s)?;
                Ok(Some(StoredArtifactMeta {
                    content_hash,
                    producer_json,
                    trust,
                    quarantined: q != 0,
                    tombstoned: t != 0,
                }))
            }
            None => Ok(None),
        }
    }

    /// Unified multi-event atomic commit clearing `open_attentions` rows in the SAME SQLite tx (F12).
    pub fn append_events_and_clear_attentions_atomic(
        &mut self,
        envs: &[EventEnvelope],
        clear_attempts: &[u64],
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        if envs.is_empty() && clear_attempts.is_empty() {
            return Ok(());
        }
        let encoded: Vec<(i64, i64, i64, String)> = envs
            .iter()
            .map(|e| {
                Ok((
                    e.seq_id as i64,
                    e.schema_version as i64,
                    e.event_id as i64,
                    serde_json::to_string(e)?,
                ))
            })
            .collect::<Result<_, KernelError>>()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let r = (|| -> rusqlite::Result<()> {
            for (seq, ver, eid, json) in encoded {
                tx.execute(
                    "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
                    params![seq, ver, eid, json],
                )?;
            }
            for &aid in clear_attempts {
                tx.execute(
                    "DELETE FROM open_attentions WHERE attempt_id = ?1",
                    params![aid as i64],
                )?;
            }
            tx.commit()
        })();
        self.record_wal_error(r)
    }

    /// Non-destructive peek of open attention keys for an attempt (deleted atomically with commit).
    pub fn peek_open_attentions(&self, attempt_id: u64) -> Result<Vec<String>, KernelError> {
        let mut stmt = self.conn.prepare(
            "SELECT dedupe_key FROM open_attentions WHERE attempt_id = ?1 ORDER BY dedupe_key ASC",
        )?;
        let keys: Vec<String> = stmt
            .query_map(params![attempt_id as i64], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(keys)
    }

    /// Loads or creates persistent `repo_instance_id`, verifies `physical_repo_hash` (rejecting
    /// copied WAL from another repository per F14/#9), and atomically increments `mount_generation`.
    pub fn get_or_init_repo_instance(
        &mut self,
        physical_repo_hash: &str,
        initial_random_hex: &str,
    ) -> Result<(RepoInstanceId, u64), KernelError> {
        self.check_not_halted()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let existing_phys: Option<String> = tx
            .query_row(
                "SELECT value FROM kernel_meta WHERE key = 'physical_repo_hash'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(KernelError::Wal)?;
        if let Some(saved) = existing_phys.as_deref() {
            if !saved.is_empty() && saved != physical_repo_hash {
                return Err(KernelError::RecoveryBlocked(format!(
                    "copied WAL detected: WAL belongs to repo hash {saved}, mounted repo hash is {physical_repo_hash}"
                )));
            }
        }
        let r = (|| -> rusqlite::Result<(String, u64)> {
            if existing_phys.is_none() {
                tx.execute(
                    "INSERT OR REPLACE INTO kernel_meta (key, value) VALUES ('physical_repo_hash', ?1)",
                    params![physical_repo_hash],
                )?;
            }
            let existing: Option<String> = tx
                .query_row(
                    "SELECT value FROM kernel_meta WHERE key = 'repo_instance_id'",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            let instance = match existing {
                Some(id) if !id.is_empty() => id,
                _ => {
                    tx.execute(
                        "INSERT OR REPLACE INTO kernel_meta (key, value) VALUES ('repo_instance_id', ?1)",
                        params![initial_random_hex],
                    )?;
                    initial_random_hex.to_string()
                }
            };
            let prev_gen: u64 = tx
                .query_row(
                    "SELECT value FROM kernel_meta WHERE key = 'mount_generation'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let next_gen = prev_gen.saturating_add(1);
            tx.execute(
                "INSERT OR REPLACE INTO kernel_meta (key, value) VALUES ('mount_generation', ?1)",
                params![next_gen.to_string()],
            )?;
            tx.commit()?;
            Ok((instance, next_gen))
        })();
        let (id, gen) = self.record_wal_error(r)?;
        Ok((RepoInstanceId(id), gen))
    }

    /// Reads current `(repo_instance_id, mount_generation)` without bumping generation.
    pub fn read_repo_binding(&self) -> Result<Option<(RepoInstanceId, u64)>, KernelError> {
        let id: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM kernel_meta WHERE key = 'repo_instance_id'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let gen: Option<u64> = self
            .conn
            .query_row(
                "SELECT value FROM kernel_meta WHERE key = 'mount_generation'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .and_then(|s| s.parse::<u64>().ok());
        match (id, gen) {
            (Some(i), Some(g)) if !i.is_empty() => Ok(Some((RepoInstanceId(i), g))),
            _ => Ok(None),
        }
    }

    /// Atomically persists a `Pending` deferred DAG launch intent + spawn budget + ALL events (E1/F02).
    pub fn record_deferred_work_item_atomic(
        &mut self,
        work_item_id: u64,
        candidate_count: u32,
        spawn_budget: u32,
        verify_recipe_digest: [u8; 32],
        envs: &[EventEnvelope],
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        if candidate_count == 0 {
            return Err(KernelError::InvalidState(
                "deferred launch candidate_count must be >= 1".to_string(),
            ));
        }
        let phase_json = serde_json::to_string(&DeferredLaunchPhase::Pending)?;
        let digest_hex: String = verify_recipe_digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let encoded: Vec<(i64, i64, i64, String)> = envs
            .iter()
            .map(|e| {
                Ok((
                    e.seq_id as i64,
                    e.schema_version as i64,
                    e.event_id as i64,
                    serde_json::to_string(e)?,
                ))
            })
            .collect::<Result<_, KernelError>>()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let r = (|| -> rusqlite::Result<()> {
            tx.execute(
                "INSERT INTO deferred_launches (work_item_id, phase, candidate_count, spawn_budget, verify_recipe_digest, claimed_attempts_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, '[]')",
                params![
                    work_item_id as i64,
                    phase_json,
                    candidate_count as i64,
                    spawn_budget as i64,
                    digest_hex
                ],
            )?;
            for (seq, ver, eid, json) in encoded {
                tx.execute(
                    "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
                    params![seq, ver, eid, json],
                )?;
            }
            tx.commit()
        })();
        self.record_wal_error(r)
    }

    /// Atomically claims a `Pending` deferred launch matching recorded `candidate_count`
    /// and commits AttemptCreated + DeferredLaunchClaimed events together (E1/F01/F02).
    pub fn claim_deferred_launch_atomic(
        &mut self,
        work_item_id: u64,
        candidate_count: u32,
        attempt_ids: &[u64],
        envs: &[EventEnvelope],
    ) -> Result<bool, KernelError> {
        self.check_not_halted()?;
        let pending_json = serde_json::to_string(&DeferredLaunchPhase::Pending)?;
        let launched_json = serde_json::to_string(&DeferredLaunchPhase::Launched)?;
        let attempts_json = serde_json::to_string(attempt_ids)?;
        let encoded: Vec<(i64, i64, i64, String)> = envs
            .iter()
            .map(|e| {
                Ok((
                    e.seq_id as i64,
                    e.schema_version as i64,
                    e.event_id as i64,
                    serde_json::to_string(e)?,
                ))
            })
            .collect::<Result<_, KernelError>>()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let r = (|| -> rusqlite::Result<bool> {
            let changed = tx.execute(
                "UPDATE deferred_launches SET phase = ?1, claimed_attempts_json = ?2
                 WHERE work_item_id = ?3 AND phase = ?4 AND candidate_count = ?5",
                params![
                    launched_json,
                    attempts_json,
                    work_item_id as i64,
                    pending_json,
                    candidate_count as i64
                ],
            )?;
            if changed != 1 {
                return Ok(false);
            }
            for (seq, ver, eid, json) in encoded {
                tx.execute(
                    "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
                    params![seq, ver, eid, json],
                )?;
            }
            tx.commit()?;
            Ok(true)
        })();
        self.record_wal_error(r)
    }

    pub fn cancel_deferred_launch(&mut self, work_item_id: u64) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let pending_json = serde_json::to_string(&DeferredLaunchPhase::Pending)?;
        let cancelled_json = serde_json::to_string(&DeferredLaunchPhase::Cancelled)?;
        let r = self.conn.execute(
            "UPDATE deferred_launches SET phase = ?1 WHERE work_item_id = ?2 AND phase = ?3",
            params![cancelled_json, work_item_id as i64, pending_json],
        );
        self.record_wal_error(r)?;
        Ok(())
    }

    pub fn list_deferred_launches(&self) -> Result<Vec<DeferredLaunchRecord>, KernelError> {
        let mut stmt = self.conn.prepare(
            "SELECT work_item_id, phase, candidate_count, spawn_budget, claimed_attempts_json FROM deferred_launches ORDER BY work_item_id ASC",
        )?;
        let mut out = Vec::new();
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)? as u64,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)? as u32,
                r.get::<_, i64>(3)? as u32,
                r.get::<_, String>(4)?,
            ))
        })?;
        for row in rows {
            let (wid, phase_s, count, budget, attempts_s) = row?;
            let phase: DeferredLaunchPhase = serde_json::from_str(&phase_s)?;
            let attempts: Vec<u64> = serde_json::from_str(&attempts_s).unwrap_or_default();
            out.push((wid, phase, count, budget, attempts));
        }
        Ok(out)
    }

    pub fn record_open_attention(
        &mut self,
        attempt_id: u64,
        dedupe_key: &str,
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let r = self.conn.execute(
            "INSERT OR IGNORE INTO open_attentions (attempt_id, dedupe_key) VALUES (?1, ?2)",
            params![attempt_id as i64, dedupe_key],
        );
        self.record_wal_error(r)?;
        Ok(())
    }

    pub fn resolve_open_attentions_for_attempt(
        &mut self,
        attempt_id: u64,
    ) -> Result<Vec<String>, KernelError> {
        self.check_not_halted()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let r = (|| -> rusqlite::Result<Vec<String>> {
            let mut stmt = tx.prepare(
                "SELECT dedupe_key FROM open_attentions WHERE attempt_id = ?1 ORDER BY dedupe_key ASC",
            )?;
            let keys: Vec<String> = stmt
                .query_map(params![attempt_id as i64], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            drop(stmt);
            tx.execute(
                "DELETE FROM open_attentions WHERE attempt_id = ?1",
                params![attempt_id as i64],
            )?;
            tx.commit()?;
            Ok(keys)
        })();
        self.record_wal_error(r)
    }

    pub fn delete_open_attention(
        &mut self,
        attempt_id: u64,
        dedupe_key: &str,
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let r = self.conn.execute(
            "DELETE FROM open_attentions WHERE attempt_id = ?1 AND dedupe_key = ?2",
            params![attempt_id as i64, dedupe_key],
        );
        self.record_wal_error(r)?;
        Ok(())
    }
}
