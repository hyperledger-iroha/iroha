//! Canonical runtime limits and gas schedule exposure for hosts and relation owners.
use crate::gas;
use iroha_crypto::Hash;

/// Maximum nested protected return PCs in one ABI V1 contract invocation.
///
/// The root invocation uses its separate outer return sentinel and consumes no
/// slot. The interpreter, funded stack owner and execution relation share this
/// bound; callers cannot select a larger depth.
pub const MAX_CONTRACT_CALL_DEPTH: usize = 1024;

/// Maximum simultaneous child VMs installed through `CALL_CONTRACT`.
/// Distinct from the protected return-PC limit inside each guest.
pub const MAX_NESTED_CONTRACT_CALL_DEPTH: usize = 32;

/// Single opcode entry in the canonical gas schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GasScheduleEntry {
    /// Primary opcode byte.
    pub opcode: u8,
    /// Gas cost charged for the opcode in its canonical form.
    pub cost: u64,
}
/// Return the canonical gas schedule entries in opcode order.
#[must_use]
pub fn gas_schedule_entries() -> Vec<GasScheduleEntry> {
    gas::SCHEDULE_OPCODES
        .iter()
        .map(|&opcode| GasScheduleEntry {
            opcode,
            cost: gas::cost_of((opcode as u32) << 24).expect("scheduled opcode must have gas cost"),
        })
        .collect()
}
/// Deterministic digest of the canonical gas schedule.
#[must_use]
pub fn schedule_hash() -> Hash {
    gas::schedule_hash()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gas_schedule_entries_match_opcodes() {
        let entries = gas_schedule_entries();
        assert_eq!(entries.len(), gas::SCHEDULE_OPCODES.len());
        for (entry, &opcode) in entries.iter().zip(gas::SCHEDULE_OPCODES) {
            assert_eq!(entry.opcode, opcode);
            let expected =
                gas::cost_of((opcode as u32) << 24).expect("scheduled opcode must have gas cost");
            assert_eq!(entry.cost, expected);
        }
    }
    #[test]
    fn schedule_hash_matches_gas_hash() {
        assert_eq!(schedule_hash(), gas::schedule_hash());
    }
}
