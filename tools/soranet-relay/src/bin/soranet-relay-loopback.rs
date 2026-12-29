//! Isolated Kaigi qualification worker. The shipping daemon never uses this entry point.
use clap::Parser;
use soranet_relay::{config::RelayConfig, error::RelayError, runtime::RelayRuntime};
use std::{io, path::PathBuf};

#[derive(Parser)]
struct Args {
    /// Private configuration for an isolated loopback relay and its local hubs.
    #[arg(long)]
    config: PathBuf,
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<(), RelayError> {
    tracing_subscriber::fmt().with_writer(io::stderr).init();
    let config = RelayConfig::load(Args::parse().config)?;
    RelayRuntime::run_kaigi_loopback(config, |address| {
        use io::Write as _;
        writeln!(io::stdout().lock(), "listen={address}")
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kaigi_worker_has_no_address_or_policy_overrides() {
        let args = ["worker", "--config", "relay.json"];
        assert_eq!(
            Args::try_parse_from(args).unwrap().config,
            PathBuf::from("relay.json")
        );
        for option in ["--listen", "--admin-listen", "--hub"] {
            assert!(Args::try_parse_from(args.into_iter().chain([option, "0.0.0.0:80"])).is_err());
        }
    }
}
