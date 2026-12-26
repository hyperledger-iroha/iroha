//! Standalone, loopback-only Torii Connect transport for the original Taira chain.
use std::io;

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let port = args.next().and_then(|s| s.parse::<u16>().ok());
    let Some(port) = port.filter(|_| args.next().is_none()) else {
        return Err(io::Error::other(
            "usage: iroha-taira-connect <loopback-port>",
        ));
    };
    // The native Connect bus parses and round-trips wallet account IDs.
    // Bind only this dedicated process to the Taira I105 sentinel.
    iroha_data_model::account::address::set_chain_discriminant(369);
    iroha_torii::taira_connect_relay::serve(port).await
}
