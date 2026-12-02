use serde::{Deserialize, Serialize};

use crate::{DeviceId, DictError};

/// 远端时间戳最多允许超前本地时间 24 小时（同步协议 §2.2 / ADR-0004）。
pub const MAX_FUTURE_SKEW_MS: u64 = 24 * 60 * 60 * 1000;

/// 混合逻辑时钟时间戳 `(wall_ms, counter, device)`，按字典序全序比较。
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct Hlc {
    pub wall_ms: u64,
    pub counter: u32,
    pub device: DeviceId,
}

impl Hlc {
    /// 零时间戳：用于字段默认值，任何真实写入都晚于它。
    pub const ZERO: Hlc = Hlc {
        wall_ms: 0,
        counter: 0,
        device: DeviceId::from_bytes([0; 16]),
    };

    pub const fn new(wall_ms: u64, counter: u32, device: DeviceId) -> Self {
        Self {
            wall_ms,
            counter,
            device,
        }
    }
}

/// 单台设备上的 HLC 生成器。
///
/// 墙钟时间由调用方传入（便于测试与平台适配）；`*_now` 便捷方法使用系统时间。
#[derive(Clone, Debug)]
pub struct Clock {
    device: DeviceId,
    last: Hlc,
}

impl Clock {
    pub fn new(device: DeviceId) -> Self {
        Self {
            device,
            last: Hlc::new(0, 0, device),
        }
    }

    /// 从持久化的最后时间戳恢复，保证重启后时间戳仍然单调。
    pub fn resume(device: DeviceId, last: Hlc) -> Self {
        Self {
            device,
            last: Hlc::new(last.wall_ms, last.counter, device),
        }
    }

    pub fn device(&self) -> DeviceId {
        self.device
    }

    pub fn last(&self) -> Hlc {
        self.last
    }

    /// 生成一个严格大于之前所有时间戳的新时间戳。本地时钟回拨时沿用已见最大值并递增计数器。
    pub fn tick(&mut self, wall_ms: u64) -> Hlc {
        if wall_ms > self.last.wall_ms {
            self.last = Hlc::new(wall_ms, 0, self.device);
        } else {
            self.last = self.bump(self.last.wall_ms, self.last.counter);
        }
        self.last
    }

    /// 观察远端时间戳并推进本地时钟。超前本地时间 24 小时以上的时间戳被拒绝，时钟不变。
    pub fn observe(&mut self, remote: Hlc, wall_ms: u64) -> Result<(), DictError> {
        if remote.wall_ms > wall_ms.saturating_add(MAX_FUTURE_SKEW_MS) {
            return Err(DictError::FutureTimestamp);
        }
        let max_wall = wall_ms.max(self.last.wall_ms).max(remote.wall_ms);
        let counter = match (max_wall == self.last.wall_ms, max_wall == remote.wall_ms) {
            (true, true) => self.last.counter.max(remote.counter),
            (true, false) => self.last.counter,
            (false, true) => remote.counter,
            (false, false) => {
                self.last = Hlc::new(max_wall, 0, self.device);
                return Ok(());
            }
        };
        self.last = Hlc::new(max_wall, counter, self.device);
        Ok(())
    }

    pub fn tick_now(&mut self) -> Hlc {
        self.tick(now_ms())
    }

    fn bump(&self, wall_ms: u64, counter: u32) -> Hlc {
        match counter.checked_add(1) {
            Some(c) => Hlc::new(wall_ms, c, self.device),
            // 计数器耗尽（极端情况）：把墙钟推进 1 毫秒。
            None => Hlc::new(wall_ms + 1, 0, self.device),
        }
    }
}

/// 当前 Unix 毫秒时间；系统时间早于 1970 年时返回 0。
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(b: u8) -> DeviceId {
        DeviceId::from_bytes([b; 16])
    }

    #[test]
    fn monotonic_even_when_wall_clock_goes_back() {
        let mut c = Clock::new(dev(1));
        let a = c.tick(1_000);
        let b = c.tick(500);
        let d = c.tick(1_000);
        assert!(a < b && b < d);
        assert_eq!(b.wall_ms, 1_000);
    }

    #[test]
    fn observe_advances_past_remote() {
        let mut c = Clock::new(dev(1));
        c.tick(1_000);
        c.observe(Hlc::new(5_000, 7, dev(2)), 1_100).unwrap();
        let t = c.tick(1_200);
        assert!(t > Hlc::new(5_000, 7, dev(2)));
    }

    #[test]
    fn rejects_far_future() {
        let mut c = Clock::new(dev(1));
        let before = c.tick(1_000);
        let far = Hlc::new(1_000 + MAX_FUTURE_SKEW_MS + 1, 0, dev(2));
        assert_eq!(c.observe(far, 1_000), Err(DictError::FutureTimestamp));
        assert_eq!(c.last(), before);
    }

    #[test]
    fn device_breaks_ties() {
        assert!(Hlc::new(1, 0, dev(1)) < Hlc::new(1, 0, dev(2)));
    }

    #[test]
    fn resume_stays_monotonic() {
        let mut c = Clock::new(dev(1));
        let t = c.tick(9_000);
        let mut r = Clock::resume(dev(1), t);
        assert!(r.tick(1) > t);
    }
}
