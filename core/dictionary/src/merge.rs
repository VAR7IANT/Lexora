use crate::DictError;

/// 状态型 CRDT 合并：求两个状态的上确界。
///
/// 实现必须满足交换律、结合律与幂等性：任意顺序、任意次数地合并同一组状态，结果相同。
pub trait Merge {
    fn merge(&mut self, other: &Self) -> Result<(), DictError>;
}
