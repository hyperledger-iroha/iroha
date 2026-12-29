//! Offline review of the public Taira account-controller transition.
//! Only an unsigned draft may leave this program. It does not load an operator key.
//!
//! It reads the runtime from the State at A itself. No prepared copy of the two runtime tables
//! and no prepared inventory takes part.
#[cfg(feature = "native-successor")]
#[path = "taira-review-runtime/files.rs"]
mod files;
#[cfg(feature = "native-successor")]
#[path = "taira-review-runtime/plan.rs"]
mod plan;
#[cfg(feature = "native-successor")]
#[path = "taira-review-runtime/review.rs"]
mod review;

#[cfg(not(feature = "native-successor"))]
fn main() -> std::process::ExitCode {
    eprintln!("taira-review-runtime requires the native-successor feature");
    std::process::ExitCode::FAILURE
}

#[cfg(feature = "native-successor")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    for line in review::run(&args)? {
        println!("{line}");
    }
    Ok(())
}
