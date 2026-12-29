use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use ade_policy::{ApprovalToken, PolicyError, ScopedGrant};
use ade_proto::{
    ActionClass, ActionManifest, ArtifactRef, AttemptId, AttentionKey, AttentionKind,
    AttentionScope, AuthorizationSource, DeferredLaunchPhase, EffectId, EffectPhase, EventEnvelope,
    GrantId, GrantScope, HeavyPhase, KernelDomainEvent, PolicyDeps, Principal, RepoInstanceId,
    TokenId, TrustLevel, WorkItemId,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::KernelError;
use crate::history::{validate_v4_envelope, RawWalRow};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectRecord {
    pub effect_id: EffectId,
    pub attempt_id: AttemptId,
    pub action_class: ActionClass,
    pub target_resource: String,
    pub operation_id: String,
    pub phase: EffectPhase,
    pub detail: String,
    /// The one authority behind this effect (B42). `None` only on rows written before v2.2
    /// stage 3; those are never dispatched.
    pub authorization: Option<AuthorizationSource>,
    /// Policy sections of the manifest, checked again before dispatch.
    pub policy_deps: Option<PolicyDeps>,
    /// Executable the decision was made about (B17).
    pub exe_digest: Option<[u8; 32]>,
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

/// Serializes an envelope for append. A v4 event that breaks its invariants (for example a `Human`
/// event without command evidence) never reaches the log.
fn encode_envelope(env: &EventEnvelope) -> Result<String, KernelError> {
    if env.schema_version == EventEnvelope::CURRENT_SCHEMA_VERSION {
        validate_v4_envelope(env).map_err(|e| KernelError::InvalidState(e.to_string()))?;
    }
    Ok(serde_json::to_string(env)?)
}

fn encode_envelopes(envs: &[EventEnvelope]) -> Result<Vec<String>, KernelError> {
    envs.iter().map(encode_envelope).collect()
}

/// Side-table text of an attention key. v3 rows hold the bare string, which is exactly the
/// `local_id` of a `Legacy` key, so old rows stay readable and deletable without a migration.
fn attention_row_text(key: &AttentionKey) -> rusqlite::Result<String> {
    if key.kind == AttentionKind::Legacy {
        return Ok(key.local_id.clone());
    }
    serde_json::to_string(key).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}

fn attention_row_key(attempt_id: AttemptId, text: &str) -> AttentionKey {
    serde_json::from_str::<AttentionKey>(text)
        .ok()
        .filter(|k| k.scope == AttentionScope::Attempt(attempt_id))
        .unwrap_or_else(|| AttentionKey::from_legacy(Some(attempt_id), text))
}

/// Inserts one event and maintains `open_attentions` in the caller's transaction.
fn insert_event(
    conn: &Connection,
    env: &EventEnvelope,
    json: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO wal_events (seq_id, schema_version, event_id, envelope_json) VALUES (?1, ?2, ?3, ?4)",
        params![env.seq_id as i64, env.schema_version as i64, env.event_id as i64, json],
    )?;
    let (key, sql) = match &env.payload {
        KernelDomainEvent::AttentionRaised { attention } => (
            &attention.key,
            "INSERT OR IGNORE INTO open_attentions (attempt_id, dedupe_key) VALUES (?1, ?2)",
        ),
        KernelDomainEvent::AttentionResolved { key, .. } => (
            key,
            "DELETE FROM open_attentions WHERE attempt_id = ?1 AND dedupe_key = ?2",
        ),
        _ => return Ok(()),
    };
    if let Some(aid) = key.attempt_id() {
        conn.execute(sql, params![aid.0 as i64, attention_row_text(key)?])?;
    }
    Ok(())
}

fn insert_effect(conn: &Connection, effect: &EffectRecord) -> rusqlite::Result<()> {
    let json = |r: serde_json::Result<String>| {
        r.map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
    };
    conn.execute(
        "INSERT INTO effect_ledger (effect_id, attempt_id, action_class, target_resource, operation_id, phase, detail,
                                    authorization_json, policy_deps_json, exe_digest)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            effect.effect_id.0 as i64,
            effect.attempt_id.0 as i64,
            json(serde_json::to_string(&effect.action_class))?,
            effect.target_resource,
            effect.operation_id,
            json(serde_json::to_string(&EffectPhase::Intent))?,
            effect.detail,
            json(serde_json::to_string(&effect.authorization))?,
            json(serde_json::to_string(&effect.policy_deps))?,
            effect.exe_digest.map(hex::encode),
        ],
    )?;
    Ok(())
}

/// Moves an effect out of `from`. `false` means it was not in that phase and nothing changed.
fn move_effect(
    conn: &Connection,
    effect_id: EffectId,
    from: EffectPhase,
    to: EffectPhase,
    detail: Option<&str>,
) -> rusqlite::Result<bool> {
    let phase = |p: EffectPhase| {
        serde_json::to_string(&p).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
    };
    let changed = conn.execute(
        "UPDATE effect_ledger SET phase = ?1, detail = COALESCE(?2, detail)
         WHERE effect_id = ?3 AND phase = ?4",
        params![phase(to)?, detail, effect_id.0 as i64, phase(from)?],
    )?;
    Ok(changed == 1)
}

/// An `Intent` whose authority ended, with the event that records its cancellation.
pub struct CancelledIntent {
    pub effect_id: EffectId,
    pub event: EventEnvelope,
}

/// Everything one transaction writes. Fields left empty write nothing.
#[derive(Default)]
pub struct TxPlan<'a> {
    pub events: &'a [EventEnvelope],
    pub issued_grant: Option<&'a ScopedGrant>,
    pub revoked_grant: Option<(GrantId, u64)>,
    /// Effect to record as `Intent`, and the current time. A grant behind it loses one use.
    pub effect: Option<(&'a EffectRecord, u64)>,
    pub cancelled: &'a [CancelledIntent],
}

/// A `scoped_grants` row, encoded before the transaction starts.
struct GrantRow<'a> {
    grant: &'a ScopedGrant,
    expires: i64,
    mount: i64,
    issued_by: String,
    action_class: String,
    policy_deps: String,
}

impl<'a> GrantRow<'a> {
    fn encode(grant: &'a ScopedGrant) -> Result<Self, KernelError> {
        let to_db = |ms: u64| {
            i64::try_from(ms)
                .map_err(|_| KernelError::Policy(PolicyError::GrantLimit("expiry is out of range")))
        };
        Ok(Self {
            grant,
            expires: to_db(grant.expires_at_ms)?,
            mount: to_db(grant.mount_generation)?,
            issued_by: serde_json::to_string(&grant.issued_by)?,
            action_class: serde_json::to_string(&grant.action_class)?,
            policy_deps: serde_json::to_string(&grant.policy_deps)?,
        })
    }

    fn insert(&self, conn: &Connection) -> rusqlite::Result<()> {
        let grant = self.grant;
        conn.execute(
            "INSERT INTO scoped_grants (grant_id, action_class, target_pattern, remaining_uses, expires_at_ms, policy_revision,
                                        issued_by_json, work_item_id, root_attempt_id, mount_generation, taint_ack, policy_deps_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                grant.grant_id.0 as i64,
                self.action_class,
                grant.target_pattern,
                grant.remaining_uses as i64,
                self.expires,
                grant.policy_deps.issued_at_rev as i64,
                self.issued_by,
                grant.scope.work_item_id.0 as i64,
                grant.scope.root_attempt_id.0 as i64,
                self.mount,
                grant.taint_ack,
                self.policy_deps,
            ],
        )?;
        Ok(())
    }
}

/// Takes one use. Repeats every condition the row itself can answer; `false` means that it does
/// not hold and nothing changed.
fn deduct_grant(conn: &Connection, grant_id: GrantId, now_ms: u64) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE scoped_grants SET remaining_uses = remaining_uses - 1
         WHERE grant_id = ?1 AND remaining_uses > 0 AND revoked_at_ms IS NULL AND expires_at_ms > ?2",
        params![grant_id.0 as i64, i64::try_from(now_ms).unwrap_or(i64::MAX)],
    )?;
    Ok(changed == 1)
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
        // Additive column migration for existing WAL files; fails harmlessly if already applied.
        // Defaults make old rows unusable: no mount generation and no work item is ever 0, and an
        // effect without authorization is not dispatched.
        for column in [
            "deferred_launches ADD COLUMN spawn_budget INTEGER NOT NULL DEFAULT 0",
            "scoped_grants ADD COLUMN work_item_id INTEGER NOT NULL DEFAULT 0",
            "scoped_grants ADD COLUMN root_attempt_id INTEGER NOT NULL DEFAULT 0",
            "scoped_grants ADD COLUMN mount_generation INTEGER NOT NULL DEFAULT 0",
            "scoped_grants ADD COLUMN taint_ack INTEGER NOT NULL DEFAULT 0",
            "scoped_grants ADD COLUMN policy_deps_json TEXT",
            "scoped_grants ADD COLUMN revoked_at_ms INTEGER",
            "effect_ledger ADD COLUMN authorization_json TEXT",
            "effect_ledger ADD COLUMN policy_deps_json TEXT",
            "effect_ledger ADD COLUMN exe_digest TEXT",
        ] {
            let _ = conn.execute(&format!("ALTER TABLE {column}"), []);
        }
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

    /// Runs `body` in one IMMEDIATE transaction. `Ok(false)` rolls back without halting the WAL:
    /// a conditional update found another state than expected, which is not a storage failure.
    fn in_tx(
        &mut self,
        body: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<bool>,
    ) -> Result<bool, KernelError> {
        self.check_not_halted()?;
        let res = (|| {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let applied = body(&tx)?;
            if applied {
                tx.commit()?;
            }
            Ok(applied)
        })();
        self.record_wal_error(res)
    }

    pub fn append_event(&mut self, env: &EventEnvelope) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let json = encode_envelope(env)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let res = (|| -> rusqlite::Result<()> {
            insert_event(&tx, env, &json)?;
            tx.commit()
        })();
        self.record_wal_error(res)?;
        Ok(())
    }

    pub fn load_raw_events(&self) -> Result<Vec<RawWalRow>, KernelError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq_id, schema_version, envelope_json FROM wal_events ORDER BY seq_id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    // A version that does not fit must not wrap around to a readable one.
                    u16::try_from(r.get::<_, i64>(1)?).unwrap_or(u16::MAX),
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
        self.commit(TxPlan {
            events: std::slice::from_ref(env),
            issued_grant: Some(grant),
            ..Default::default()
        })
    }

    pub fn load_scoped_grants(&self) -> Result<Vec<ScopedGrant>, KernelError> {
        let mut stmt = self.conn.prepare(
            "SELECT grant_id, action_class, target_pattern, remaining_uses, expires_at_ms, issued_by_json,
                    work_item_id, root_attempt_id, mount_generation, taint_ack, policy_deps_json, revoked_at_ms
             FROM scoped_grants ORDER BY grant_id ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            out.push(ScopedGrant {
                grant_id: GrantId(r.get::<_, i64>(0)? as u64),
                action_class: serde_json::from_str(&r.get::<_, String>(1)?)?,
                target_pattern: r.get(2)?,
                remaining_uses: r.get::<_, i64>(3)? as u32,
                expires_at_ms: r.get::<_, i64>(4)? as u64,
                issued_by: serde_json::from_str(&r.get::<_, String>(5)?)?,
                scope: GrantScope {
                    work_item_id: WorkItemId(r.get::<_, i64>(6)? as u64),
                    root_attempt_id: AttemptId(r.get::<_, i64>(7)? as u64),
                },
                mount_generation: r.get::<_, i64>(8)? as u64,
                taint_ack: r.get(9)?,
                policy_deps: match r.get::<_, Option<String>>(10)? {
                    Some(json) => serde_json::from_str(&json)?,
                    None => PolicyDeps::unknown(),
                },
                revoked_at_ms: r.get::<_, Option<i64>>(11)?.map(|ms| ms as u64),
            });
        }
        Ok(out)
    }

    /// Commits a whole plan or nothing. No reader ever sees a change of authority without its
    /// consequences.
    pub fn commit(&mut self, plan: TxPlan<'_>) -> Result<(), KernelError> {
        let events = encode_envelopes(plan.events)?;
        let cancellations = plan
            .cancelled
            .iter()
            .map(|c| encode_envelope(&c.event))
            .collect::<Result<Vec<_>, _>>()?;
        let grant = plan.issued_grant.map(GrantRow::encode).transpose()?;
        if let Some((effect, _)) = &plan.effect {
            if effect.authorization.is_none() {
                return Err(KernelError::InvalidState("effect has no authority".to_string()));
            }
        }
        let applied = self.in_tx(|tx| {
            for (env, json) in plan.events.iter().zip(&events) {
                insert_event(tx, env, json)?;
            }
            if let Some(row) = &grant {
                row.insert(tx)?;
            }
            if let Some((grant_id, now_ms)) = plan.revoked_grant {
                let changed = tx.execute(
                    "UPDATE scoped_grants SET revoked_at_ms = ?1 WHERE grant_id = ?2 AND revoked_at_ms IS NULL",
                    params![now_ms as i64, grant_id.0 as i64],
                )?;
                if changed != 1 {
                    return Ok(false);
                }
            }
            if let Some((effect, now_ms)) = &plan.effect {
                if let Some(AuthorizationSource::Grant(grant_id)) = effect.authorization {
                    if !deduct_grant(tx, grant_id, *now_ms)? {
                        return Ok(false);
                    }
                }
                insert_effect(tx, effect)?;
            }
            for (c, json) in plan.cancelled.iter().zip(&cancellations) {
                let to = EffectPhase::CancelledBeforeDispatch;
                if !move_effect(tx, c.effect_id, EffectPhase::Intent, to, None)? {
                    return Ok(false);
                }
                insert_event(tx, &c.event, json)?;
            }
            Ok(true)
        })?;
        if applied {
            Ok(())
        } else {
            Err(KernelError::InvalidState(
                "authority change conflicts with the stored state".to_string(),
            ))
        }
    }

    /// Tx1 (OneShotApproval): atomically consume `ApprovalToken` by value + insert
    /// `EffectRecord(Intent)` + append `envs`.
    pub fn tx1_consume_token_and_record_intent(
        &mut self,
        token: ApprovalToken,
        manifest: &ActionManifest,
        effect: &EffectRecord,
        envs: &[EventEnvelope],
        now_ms: u64,
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let receipt = token.consume(manifest, now_ms)?;
        if effect.authorization != Some(AuthorizationSource::Token(receipt.token_id)) {
            return Err(PolicyError::TokenBindingMismatch.into());
        }
        let encoded = encode_envelopes(envs)?;
        self.in_tx(|tx| {
            tx.execute(
                "INSERT INTO consumed_tokens (token_id, attempt_id, attempt_epoch, request_id, manifest_digest, policy_revision, effect_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    receipt.token_id.0 as i64,
                    receipt.attempt_id.0 as i64,
                    receipt.attempt_epoch.0 as i64,
                    receipt.request_id.0 as i64,
                    hex::encode(receipt.manifest_digest),
                    receipt.policy_deps.issued_at_rev as i64,
                    effect.effect_id.0 as i64,
                ],
            )?;
            insert_effect(tx, effect)?;
            for (env, json) in envs.iter().zip(&encoded) {
                insert_event(tx, env, json)?;
            }
            Ok(true)
        })?;
        Ok(())
    }

    /// Tx1 for sources that own no consumable row (standing rules, auto-merge proofs).
    pub fn tx1_record_policy_intent(
        &mut self,
        effect: &EffectRecord,
        env: &EventEnvelope,
    ) -> Result<(), KernelError> {
        if !matches!(
            effect.authorization,
            Some(AuthorizationSource::Rule(..) | AuthorizationSource::AutoMerge(_))
        ) {
            return Err(KernelError::InvalidState(
                "effect has no policy decision behind it".to_string(),
            ));
        }
        let env_json = encode_envelope(env)?;
        self.in_tx(|tx| {
            insert_effect(tx, effect)?;
            insert_event(tx, env, &env_json)?;
            Ok(true)
        })?;
        Ok(())
    }

    /// Tx1 (ScopedGrant): deduct one use + insert `EffectRecord(Intent)` + append event.
    ///
    /// The caller has checked T4.8 (e) against kernel state. The conditional update repeats every
    /// condition the row itself can answer, and its row count decides.
    pub fn tx1_deduct_scoped_grant_and_record_intent(
        &mut self,
        grant: &mut ScopedGrant,
        now_ms: u64,
        effect: &EffectRecord,
        env: &EventEnvelope,
    ) -> Result<(), KernelError> {
        if effect.authorization != Some(AuthorizationSource::Grant(grant.grant_id)) {
            return Err(PolicyError::GrantOutOfScope.into());
        }
        let env_json = encode_envelope(env)?;
        let applied = self.in_tx(|tx| {
            let changed = tx.execute(
                "UPDATE scoped_grants SET remaining_uses = remaining_uses - 1
                 WHERE grant_id = ?1 AND remaining_uses > 0 AND revoked_at_ms IS NULL
                   AND expires_at_ms > ?2 AND mount_generation = ?3",
                params![
                    grant.grant_id.0 as i64,
                    i64::try_from(now_ms).unwrap_or(i64::MAX),
                    grant.mount_generation as i64,
                ],
            )?;
            if changed != 1 {
                return Ok(false);
            }
            insert_effect(tx, effect)?;
            insert_event(tx, env, &env_json)?;
            Ok(true)
        })?;
        if !applied {
            return Err(PolicyError::GrantExhaustedOrExpired.into());
        }
        grant.remaining_uses = grant.remaining_uses.saturating_sub(1);
        Ok(())
    }

    /// Moves an effect from `from` to `to` and appends `env`, or changes nothing at all.
    fn transition_effect(
        &mut self,
        effect_id: EffectId,
        from: EffectPhase,
        to: EffectPhase,
        detail: Option<&str>,
        env: &EventEnvelope,
    ) -> Result<(), KernelError> {
        let env_json = encode_envelope(env)?;
        let applied = self.in_tx(|tx| {
            if !move_effect(tx, effect_id, from, to, detail)? {
                return Ok(false);
            }
            insert_event(tx, env, &env_json)?;
            Ok(true)
        })?;
        if applied {
            return Ok(());
        }
        let actual = self.get_effect_phase(effect_id)?;
        Err(KernelError::EffectNotDispatchable(effect_id.0, actual))
    }

    /// Tx2: `Intent -> Dispatching`. Blocks blind retry of `Unknown` and `Dispatching`.
    pub fn tx2_mark_dispatching(
        &mut self,
        effect_id: EffectId,
        env: &EventEnvelope,
    ) -> Result<(), KernelError> {
        let (from, to) = (EffectPhase::Intent, EffectPhase::Dispatching);
        self.transition_effect(effect_id, from, to, None, env)
    }

    /// Tx2 when the authority behind the effect has ended: `Intent -> CancelledBeforeDispatch`.
    pub fn tx2_cancel_before_dispatch(
        &mut self,
        effect_id: EffectId,
        env: &EventEnvelope,
    ) -> Result<(), KernelError> {
        let (from, to) = (EffectPhase::Intent, EffectPhase::CancelledBeforeDispatch);
        self.transition_effect(effect_id, from, to, None, env)
    }

    /// Tx3: records the result of an effect that was dispatched. `from` is `Dispatching`, or
    /// `Unknown` when a probe or a human reconciles it. A result for an effect in any other phase
    /// is refused and not written.
    pub fn tx3_finalize_effect(
        &mut self,
        effect_id: EffectId,
        from: EffectPhase,
        to: EffectPhase,
        detail: &str,
        env: &EventEnvelope,
    ) -> Result<(), KernelError> {
        if !matches!(from, EffectPhase::Dispatching | EffectPhase::Unknown)
            || !matches!(
                to,
                EffectPhase::Committed | EffectPhase::FailedProven | EffectPhase::Unknown
            )
        {
            return Err(KernelError::InvalidState(format!(
                "effect {} cannot be finalized from {from:?} to {to:?}",
                effect_id.0
            )));
        }
        self.transition_effect(effect_id, from, to, Some(detail), env)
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

    /// Attempt that originally requested the effect.
    pub fn get_effect_attempt(&self, effect_id: EffectId) -> Result<AttemptId, KernelError> {
        self.conn
            .query_row(
                "SELECT attempt_id FROM effect_ledger WHERE effect_id = ?1",
                params![effect_id.0 as i64],
                |r| r.get::<_, i64>(0),
            )
            .map(|id| AttemptId(id as u64))
            .map_err(|_| KernelError::NotFound(format!("effect {}", effect_id.0)))
    }

    pub fn load_effects(&self) -> Result<Vec<EffectRecord>, KernelError> {
        self.query_effects("1", 1)
    }

    pub fn load_attempt_effects(
        &self,
        attempt_id: AttemptId,
    ) -> Result<Vec<EffectRecord>, KernelError> {
        self.query_effects("attempt_id", attempt_id.0 as i64)
    }

    pub fn load_effect(&self, effect_id: EffectId) -> Result<EffectRecord, KernelError> {
        self.query_effects("effect_id", effect_id.0 as i64)?
            .pop()
            .ok_or_else(|| KernelError::NotFound(format!("effect {}", effect_id.0)))
    }

    /// Rows where the fixed expression `column` equals `value`.
    fn query_effects(
        &self,
        column: &'static str,
        value: i64,
    ) -> Result<Vec<EffectRecord>, KernelError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT effect_id, attempt_id, action_class, target_resource, operation_id, phase, detail,
                    authorization_json, policy_deps_json, exe_digest
             FROM effect_ledger WHERE {column} = ?1 ORDER BY effect_id ASC"
        ))?;
        let mut rows = stmt.query(params![value])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let optional = |i: usize| -> Result<String, rusqlite::Error> {
                Ok(r.get::<_, Option<String>>(i)?.unwrap_or_else(|| "null".into()))
            };
            out.push(EffectRecord {
                effect_id: EffectId(r.get::<_, i64>(0)? as u64),
                attempt_id: AttemptId(r.get::<_, i64>(1)? as u64),
                action_class: serde_json::from_str(&r.get::<_, String>(2)?)?,
                target_resource: r.get(3)?,
                operation_id: r.get(4)?,
                phase: serde_json::from_str(&r.get::<_, String>(5)?)?,
                detail: r.get(6)?,
                authorization: serde_json::from_str(&optional(7)?)?,
                policy_deps: serde_json::from_str(&optional(8)?)?,
                exe_digest: r
                    .get::<_, Option<String>>(9)?
                    .and_then(|h| hex::decode(h).ok())
                    .and_then(|b| b.try_into().ok()),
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

    /// Host-side facts about an attempt that are not part of kernel state, such as the identity of
    /// its driver process.
    pub fn put_attempt_note(
        &mut self,
        attempt_id: AttemptId,
        kind: &str,
        json: &str,
    ) -> Result<(), KernelError> {
        self.check_not_halted()?;
        let r = self.conn.execute(
            "INSERT INTO kernel_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![format!("attempt:{}:{kind}", attempt_id.0), json],
        );
        self.record_wal_error(r)?;
        Ok(())
    }

    pub fn attempt_note(
        &self,
        attempt_id: AttemptId,
        kind: &str,
    ) -> Result<Option<String>, KernelError> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM kernel_meta WHERE key = ?1",
                params![format!("attempt:{}:{kind}", attempt_id.0)],
                |r| r.get(0),
            )
            .optional()?)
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
        let encoded = encode_envelopes(envs)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let r = (|| -> rusqlite::Result<()> {
            for (env, json) in envs.iter().zip(&encoded) {
                insert_event(&tx, env, json)?;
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
        let encoded = encode_envelopes(envs)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .inspect_err(|_| {
                self.halted.store(true, Ordering::SeqCst);
            })?;
        let r = (|| -> rusqlite::Result<()> {
            for (env, json) in envs.iter().zip(&encoded) {
                insert_event(&tx, env, json)?;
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
    pub fn peek_open_attentions(
        &self,
        attempt_id: AttemptId,
    ) -> Result<Vec<AttentionKey>, KernelError> {
        let mut stmt = self.conn.prepare(
            "SELECT dedupe_key FROM open_attentions WHERE attempt_id = ?1 ORDER BY dedupe_key ASC",
        )?;
        let keys = stmt
            .query_map(params![attempt_id.0 as i64], |r| r.get::<_, String>(0))?
            .map(|text| Ok(attention_row_key(attempt_id, &text?)))
            .collect::<Result<_, rusqlite::Error>>()?;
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
        let encoded = encode_envelopes(envs)?;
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
            for (env, json) in envs.iter().zip(&encoded) {
                insert_event(&tx, env, json)?;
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
        let encoded = encode_envelopes(envs)?;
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
            for (env, json) in envs.iter().zip(&encoded) {
                insert_event(&tx, env, json)?;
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
}
