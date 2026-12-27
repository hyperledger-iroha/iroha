//! Disclosed monetary histories with the original approval for each transfer and exit.
//! This is a separate executable. It cannot read private wallet proofs.
#![forbid(unsafe_code)]

const EVENT_APPROVALS: bool = true;

#[path = "../src/auth.rs"]
mod auth;
#[path = "../src/disclosed/mod.rs"]
mod disclosed;

fn main() -> anyhow::Result<()> {
    // Fixed-size Norito grants and temporary ML-DSA values need enough stack
    // even on Android. This thread is included in all process memory readings.
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(|| disclosed::execute(&std::env::args().skip(1).collect::<Vec<_>>()))?
        .join()
        .map_err(|_| anyhow::anyhow!("wallet worker failed"))?
}
