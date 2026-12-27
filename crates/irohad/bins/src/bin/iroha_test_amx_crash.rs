//! Disposable AMX validator that exits at one journal publication in its own process.

fn main() {
    use std::env;

    // The stock launcher never reads these variables or installs this observer.
    let cut = env::var("IROHA_TEST_AMX_CRASH_CUT")
        .ok()
        .and_then(|value| value.parse::<usize>().ok());
    let journal = env::var_os("IROHA_TEST_AMX_CRASH_JOURNAL");
    let network = env::var("IROHA_TEST_AMX_CRASH_NETWORK").ok();
    let (Some(cut), Some(journal), Some(network)) = (cut, journal, network) else {
        eprintln!("the disposable AMX launcher needs a cut, journal and destination");
        std::process::exit(2);
    };
    if irohad::install_test_amx_crash(cut, journal.into(), network).is_err() {
        eprintln!("invalid disposable AMX crash target");
        std::process::exit(2);
    }
    irohad::main_entry(iroha_core::compiled_build_metadata!());
}
