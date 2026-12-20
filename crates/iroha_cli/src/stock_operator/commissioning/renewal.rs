//! Compare the immutable trust anchors of two independently supplied policies.
//! History and the witness assignment still require replay by the wallet.
use super::*;

#[derive(Args)]
pub(in super::super) struct Renewal {
    /// Previously installed policy, from the wallet's local trust store.
    #[arg(long)]
    previous: PathBuf,
    /// Independently authenticated policy for the adjacent witness interval.
    #[arg(long)]
    policy: PathBuf,
    /// The wallet's expected genesis-derived network.
    #[arg(long)]
    network_id: NetworkId,
}

impl Renewal {
    pub(in super::super) fn verify(self) -> Result<()> {
        let old = iroha_fs::read_regular(&self.previous, POLICY_LIMIT)?;
        let new = iroha_fs::read_regular(&self.policy, POLICY_LIMIT)?;
        check(&old, &new, self.network_id)?;
        println!(
            "verified {} {}",
            hex::encode(Sha256::digest(old.as_slice())),
            hex::encode(Sha256::digest(new.as_slice()))
        );
        Ok(())
    }
}

pub(super) fn check(previous: &[u8], successor: &[u8], network: NetworkId) -> Result<()> {
    let old = decode_policy(previous)?;
    let new = decode_policy(successor)?;
    ensure!(
        matches!(
            (&old, &new),
            (
                StockDeploymentPolicyV1::Strict(_),
                StockDeploymentPolicyV1::Strict(_)
            )
        ),
        "renewal requires strict PQ policies"
    );
    ensure!(
        old.network == network
            && new.network == network
            && old.chain == new.chain
            && old.genesis == new.genesis
            && old.initial == new.initial
            && old.initial_keys == new.initial_keys
            && matches!((old.schema, new.schema), (StockStatePolicyV1::Keyed(a), StockStatePolicyV1::Keyed(b)) if a == b),
        "changed Stock trust anchors or schema"
    );
    ensure!(
        old.last.checked_add(1) == Some(new.first),
        "nonadjacent Stock witness intervals"
    );
    old.checked_parts()?;
    new.checked_parts()?;
    let genesis = decode_framed_signed_block(&old.genesis)?;
    let (epoch, _) = authenticated_genesis(&genesis)?.into_parts();
    ensure!(
        epoch.mode == ConsensusMode::Npos
            && epoch.authorization.beacon == BeaconEpochBindingV1::PqV1
            && old.last >= epoch.authorization.last_height,
        "renewal requires signed PQ NPoS genesis and a completed epoch"
    );
    Ok(())
}
