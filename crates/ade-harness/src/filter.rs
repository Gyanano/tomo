use ade_proto::{ActorEventEnvelope, AttemptEpoch, AttemptId, TurnId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvelopeRejectReason {
    AttemptMismatch { expected: AttemptId, got: AttemptId },
    EpochMismatch { expected: AttemptEpoch, got: AttemptEpoch },
    TurnMismatch { expected: TurnId, got: TurnId },
    DriverInstanceMismatch { expected: u64, got: u64 },
    NonMonotonicSeq { last: u64, got: u64 },
}

/// Filters `ActorEventEnvelope` to strictly block stale frames from previous turns/epochs (F33).
#[derive(Clone, Debug)]
pub struct EnvelopeFilter {
    attempt_id: AttemptId,
    attempt_epoch: AttemptEpoch,
    turn_id: TurnId,
    driver_instance_id: u64,
    last_source_seq: Option<u64>,
}

impl EnvelopeFilter {
    pub fn new(
        attempt_id: AttemptId,
        attempt_epoch: AttemptEpoch,
        turn_id: TurnId,
        driver_instance_id: u64,
    ) -> Self {
        Self {
            attempt_id,
            attempt_epoch,
            turn_id,
            driver_instance_id,
            last_source_seq: None,
        }
    }

    pub fn advance_turn(&mut self, new_turn_id: TurnId, new_driver_instance_id: u64) {
        self.turn_id = new_turn_id;
        self.driver_instance_id = new_driver_instance_id;
        self.last_source_seq = None;
    }

    pub fn accept(&mut self, env: &ActorEventEnvelope) -> Result<(), EnvelopeRejectReason> {
        if env.attempt_id != self.attempt_id {
            return Err(EnvelopeRejectReason::AttemptMismatch {
                expected: self.attempt_id,
                got: env.attempt_id,
            });
        }
        if env.attempt_epoch != self.attempt_epoch {
            return Err(EnvelopeRejectReason::EpochMismatch {
                expected: self.attempt_epoch,
                got: env.attempt_epoch,
            });
        }
        if env.turn_id != self.turn_id {
            return Err(EnvelopeRejectReason::TurnMismatch {
                expected: self.turn_id,
                got: env.turn_id,
            });
        }
        if env.driver_instance_id != self.driver_instance_id {
            return Err(EnvelopeRejectReason::DriverInstanceMismatch {
                expected: self.driver_instance_id,
                got: env.driver_instance_id,
            });
        }
        if let Some(last) = self.last_source_seq {
            if env.source_seq <= last {
                return Err(EnvelopeRejectReason::NonMonotonicSeq {
                    last,
                    got: env.source_seq,
                });
            }
        }
        self.last_source_seq = Some(env.source_seq);
        Ok(())
    }
}
