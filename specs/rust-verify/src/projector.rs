use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeltaBatch<D> {
    pub projector_version: u32,
    pub from_cursor_exclusive: u64,
    pub to_cursor_inclusive: u64,
    pub delta: Option<D>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SumSnapshot {
    pub cursor: u64,
    pub sum: u64,
}

/// 纯函数确定性投影器：绑定 projector_version + (from_exclusive, to_inclusive] 游标区间
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SumProjector {
    cursor: u64,
    sum: u64,
}

impl SumProjector {
    pub const PROJECTOR_VERSION: u32 = 1;

    pub fn new() -> Self {
        Self { cursor: 0, sum: 0 }
    }

    pub fn fold_prefix(events: &[(u64, Option<u64>)]) -> Self {
        let mut p = Self::new();
        for (seq, val) in events {
            let batch = DeltaBatch {
                projector_version: Self::PROJECTOR_VERSION,
                from_cursor_exclusive: seq - 1,
                to_cursor_inclusive: *seq,
                delta: *val,
            };
            p.apply_batch(&batch, &[]);
        }
        p
    }

    /// 返回 true 表示成功前进/幂等跳过；false 表示检测到缺口已通过 snapshot_fn 概念回补
    pub fn apply_batch(
        &mut self,
        batch: &DeltaBatch<u64>,
        authoritative_log: &[(u64, Option<u64>)],
    ) -> bool {
        if batch.projector_version != Self::PROJECTOR_VERSION {
            return false;
        }
        if batch.to_cursor_inclusive <= self.cursor {
            // 重复区间，幂等忽略
            return true;
        }
        if batch.from_cursor_exclusive == self.cursor
            && batch.to_cursor_inclusive == self.cursor + 1
        {
            self.cursor = batch.to_cursor_inclusive;
            if let Some(v) = batch.delta {
                self.sum += v;
            }
            return true;
        }
        // 检测到缺口：按权威前缀快照回补
        let mut rebuilt = Self::new();
        for (seq, val) in authoritative_log {
            if *seq <= batch.to_cursor_inclusive {
                rebuilt.cursor = *seq;
                if let Some(v) = val {
                    rebuilt.sum += v;
                }
            }
        }
        *self = rebuilt;
        false
    }

    pub fn snapshot(&self) -> SumSnapshot {
        SumSnapshot {
            cursor: self.cursor,
            sum: self.sum,
        }
    }
}

impl Default for SumProjector {
    fn default() -> Self {
        Self::new()
    }
}
