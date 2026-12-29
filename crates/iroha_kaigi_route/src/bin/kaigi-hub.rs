//! The Kaigi media hub that `SoraNet` exit relays dial.
//!
//! `kaigi-hub identity` creates the hub's key file and prints the public key for the relays'
//! configuration. `kaigi-hub grant` admits one channel for a call host's issuer key. `kaigi-hub
//! serve` runs the hub until it receives an interrupt or termination signal.
use clap::{Parser, Subcommand};
use iroha_kaigi_route::hub::{GrantTerms, Hub, HubError, HubIdentity, config::HubConfig};
use std::{
    io,
    path::PathBuf,
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Parser)]
#[command(name = "kaigi-hub", version, about = "Kaigi media hub")]
struct Args {
    /// Log level, unless `RUST_LOG` is set.
    #[arg(long, default_value = "info", global = true)]
    log_level: String,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Serve relays.
    Serve {
        /// Hub configuration JSON file.
        #[arg(long)]
        config: PathBuf,
    },
    /// Create a hub identity file that only its owner can read, and print the public key.
    Identity {
        /// File to create.
        #[arg(long)]
        path: PathBuf,
    },
    /// Admit one new channel and print the signed grant as hexadecimal Norito bytes.
    Grant {
        /// Hub identity file.
        #[arg(long)]
        identity: PathBuf,
        /// The call host's Ed25519 route key, as 64 hexadecimal digits.
        #[arg(long, value_parser = parse_key)]
        issuer: [u8; 32],
        /// Sessions at one time.
        #[arg(long)]
        max_sessions: u32,
        /// Largest byte budget of one ticket, both directions together.
        #[arg(long)]
        max_session_bytes: u64,
        /// Lifetime in minutes, from now. At most 1500.
        #[arg(long)]
        minutes: u64,
    },
}

fn parse_key(text: &str) -> Result<[u8; 32], String> {
    let mut key = [0; 32];
    hex::decode_to_slice(text, &mut key)
        .map_err(|_| "expected 64 hexadecimal digits".to_owned())?;
    Ok(key)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Args::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("kaigi-hub: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Args) -> Result<(), HubError> {
    match args.command {
        Command::Serve { config } => {
            init_tracing(&args.log_level)?;
            serve(&HubConfig::load(&config)?).await
        }
        Command::Identity { path } => {
            let identity = HubIdentity::create(&path)?;
            println!("{}", hex::encode(identity.public_key()));
            Ok(())
        }
        Command::Grant {
            identity,
            issuer,
            max_sessions,
            max_session_bytes,
            minutes,
        } => {
            let terms = GrantTerms {
                max_sessions,
                max_session_bytes,
                lifetime: Duration::from_secs(minutes.saturating_mul(60)),
            };
            println!("{}", grant(&HubIdentity::load(&identity)?, &issuer, terms)?);
            Ok(())
        }
    }
}

fn grant(identity: &HubIdentity, issuer: &[u8; 32], terms: GrantTerms) -> Result<String, HubError> {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    let now_ms = u64::try_from(now_ms).map_err(io::Error::other)?;
    let grant = identity.grant(issuer, terms, now_ms)?;
    let bytes = norito::encode_canonical(&grant).map_err(io::Error::other)?;
    Ok(hex::encode(bytes))
}

async fn serve(config: &HubConfig) -> Result<(), HubError> {
    let tls = config.server_tls()?;
    let hub = config.open()?;
    let listener = Hub::listen(config.listen_address()?)?;
    let stop = stop_signal()?;
    // A supervisor may request port zero. Keep this line separate from diagnostics.
    println!("listen={}", listener.local_addr()?);
    tracing::info!(listen = %listener.local_addr()?, ?hub, "Kaigi hub started");
    hub.serve(listener, tls, stop).await;
    tracing::info!("Kaigi hub stopped");
    Ok(())
}

#[cfg(unix)]
fn stop_signal() -> io::Result<impl Future<Output = ()> + Send> {
    use tokio::signal::unix::{SignalKind, signal};
    let (mut interrupt, mut terminate) = (
        signal(SignalKind::interrupt())?,
        signal(SignalKind::terminate())?,
    );
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

#[cfg(not(unix))]
#[allow(
    clippy::unnecessary_wraps,
    reason = "shares the fallible signal registration of Unix"
)]
fn stop_signal() -> io::Result<impl Future<Output = ()> + Send> {
    Ok(async {
        // Without a signal handler the process ends at the first interrupt.
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    })
}

fn init_tracing(level: &str) -> io::Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .or_else(|_| tracing_subscriber::EnvFilter::try_new(level))
        .map_err(io::Error::other)?;
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(filter)
        .with_target(false)
        .init();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory as _;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::soranet::kaigi_route::KaigiRouteGrantV1;

    fn identity() -> HubIdentity {
        let (_, key) = KeyPair::random_with_algorithm(Algorithm::Ed25519).into_parts();
        HubIdentity::new(key).expect("identity")
    }

    #[test]
    fn the_command_line_is_consistent_and_never_takes_a_secret() {
        Args::command().debug_assert();
        let key = hex::encode(identity().public_key());
        let parse = |arguments: &[&str]| Args::try_parse_from(arguments.iter().copied());
        let arguments = [
            "kaigi-hub",
            "grant",
            "--identity",
            "hub.key",
            "--issuer",
            &key,
            "--max-sessions",
            "8",
            "--max-session-bytes",
            "1000",
            "--minutes",
            "90",
        ];
        assert!(matches!(
            parse(&arguments).expect("grant").command,
            Command::Grant {
                max_sessions: 8,
                minutes: 90,
                ..
            }
        ));
        let mut short = arguments;
        short[5] = "abcd";
        assert!(parse(&short).is_err());
        assert!(parse(&["kaigi-hub", "serve"]).is_err());
    }

    #[test]
    fn a_printed_grant_decodes_and_verifies_under_the_hub() {
        let (hub, issuer) = (identity(), identity());
        let terms = GrantTerms {
            max_sessions: 2,
            max_session_bytes: 1_000,
            lifetime: Duration::from_secs(60),
        };
        let line = grant(&hub, issuer.public_key(), terms).expect("grant");
        let grant: KaigiRouteGrantV1 =
            norito::decode_canonical(&hex::decode(line).expect("hexadecimal")).expect("Norito");
        grant
            .verify(hub.public_key(), grant.body.valid_after_ms)
            .expect("signed by the hub");
        assert_eq!(&grant.body.issuer_public_key, issuer.public_key());
    }
}
