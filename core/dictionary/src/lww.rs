use serde::{Deserialize, Serialize};

use crate::{DictError, Hlc, Merge};

/// 最后写入者胜（LWW）寄存器。
///
/// 时间戳较大者胜；时间戳相同（理论上只会是同一次写入）时取较大的值，保证合并可交换。
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Lww<T> {
    pub value: T,
    pub ts: Hlc,
}

impl<T: Ord + Clone> Lww<T> {
    pub fn new(value: T, ts: Hlc) -> Self {
        Self { value, ts }
    }

    /// 本地写入。只有时间戳更新时才生效，返回是否生效。
    pub fn set(&mut self, value: T, ts: Hlc) -> bool {
        let other = Lww { value, ts };
        let wins = other.beats(self);
        if wins {
            *self = other;
        }
        wins
    }

    pub fn get(&self) -> &T {
        &self.value
    }

    fn beats(&self, other: &Self) -> bool {
        (self.ts, &self.value) > (other.ts, &other.value)
    }
}

impl<T: Ord + Clone> Merge for Lww<T> {
    fn merge(&mut self, other: &Self) -> Result<(), DictError> {
        if other.beats(self) {
            *self = other.clone();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeviceId;

    fn ts(w: u64, d: u8) -> Hlc {
        Hlc::new(w, 0, DeviceId::from_bytes([d; 16]))
    }

    #[test]
    fn later_write_wins_regardless_of_order() {
        let a = Lww::new(1, ts(10, 1));
        let b = Lww::new(2, ts(20, 2));
        let mut x = a.clone();
        x.merge(&b).unwrap();
        let mut y = b.clone();
        y.merge(&a).unwrap();
        assert_eq!(x, y);
        assert_eq!(*x.get(), 2);
    }

    #[test]
    fn stale_set_is_ignored() {
        let mut r = Lww::new("新".to_string(), ts(20, 1));
        assert!(!r.set("旧".to_string(), ts(10, 1)));
        assert_eq!(r.get(), "新");
    }

    #[test]
    fn idempotent() {
        let mut a = Lww::new(5, ts(1, 1));
        let snapshot = a.clone();
        a.merge(&snapshot).unwrap();
        a.merge(&snapshot).unwrap();
        assert_eq!(a, snapshot);
    }
}
