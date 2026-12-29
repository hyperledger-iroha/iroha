//! Shared Poseidon compression fixture for circuit integration tests.

use ivm::poseidon6;

/// Hash a variable-length fixture with the six-word Poseidon compressor.
pub fn poseidon_hash6(inputs: &[u64]) -> u64 {
    if inputs.is_empty() {
        return 0;
    }

    let mut idx = 0usize;
    let mut acc = 0u64;
    let mut first = true;
    while idx < inputs.len() {
        if first {
            let take = (inputs.len() - idx).min(6);
            let mut state = [0u64; 6];
            state[..take].copy_from_slice(&inputs[idx..idx + take]);
            if take < 6 {
                state[take] = inputs.len() as u64;
            }
            acc = poseidon6(state);
            idx += take;
            first = false;
        } else {
            let take = (inputs.len() - idx).min(5);
            let mut state = [0u64; 6];
            state[0] = acc;
            if take > 0 {
                state[1..1 + take].copy_from_slice(&inputs[idx..idx + take]);
            }
            if take < 5 {
                state[take + 1] = (inputs.len() - idx) as u64;
            }
            acc = poseidon6(state);
            idx += take;
        }
    }
    acc
}
