//! Verify the additional NPoS edges without changing the original replay boundary.
#[allow(dead_code)]
mod evidence;
mod finality;

use std::path::PathBuf;

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    assert!((3..=7).contains(&args.len()));
    let tail: Vec<_> = args[2..].iter().map(PathBuf::as_path).collect();
    let cuts = finality::verify_chain(&args[0], &args[1], &tail);
    let height = 22412 + tail.len() as u64;
    let published = if height >= 22414 {
        cuts.published_22413()
    } else {
        "unverified"
    };
    println!(
        "height={height} mode=Npos edges={} executed_22413={} published_22413={published} executed_tip={}",
        args.len(),
        hex::encode(cuts.root(22413)),
        hex::encode(cuts.root(height))
    );
    if height == 22417 {
        println!(
            "executed_22416={} published_22416={}",
            hex::encode(cuts.root(22416)),
            cuts.published_22416()
        );
    }
}
