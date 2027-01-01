//! TON destination actions of `iroha sccp` (`specs/sccp.md` §5.3, §7.1, §7.4).
//!
//! ADNL get methods guide preparation, while native masterchain, shard and account proofs
//! authenticate journal completion and retirement of the original wallet sequence. Verified
//! bundles become internal messages from the user's deployed `v5r1` wallet, signed with an
//! owner-only Ed25519 key file.

use super::{
    BlockingClient, BuildError, LightClientReplayV1, SccpLcConsensusSetV1, SccpLightClientV1,
    SccpNetworkV1, flows, origin, ton_history,
};
use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::data_model::sccp::deployment::{SccpTonCodeRefV1, SccpTonDeploymentV1};
use iroha_sccp::{
    api::{SccpControlProofBundleV1, SccpMessageProofBundleV1, SccpRotationV1},
    ton_watch::{self, Cursor, TerminalEvent, TerminalObservation},
    v1::{
        committee::{CommitteeStateV1, committee_root, is_valid_committee_size},
        destination::DestinationFlavor,
        proof::DestinationV1,
        ton_cell::{Cell, bucket_account_id},
    },
};
use iroha_sccp_rpc::{
    FailoverPolicy,
    ton::{AccountId, BlockIdExt, LiteClient, LiteClientConfig, LiteServerSet},
};
use iroha_sccp_wallet::pure::{
    bundle::{BundlePurposeV1, CertificateUseV1, DestinationContextV1, verify_message_bundle},
    control::{DestinationControlStateV1, verify_control_bundle},
    rotation::verify_rotation_steps,
    ton::{
        SEND_MODE_PAY_FEES_SEPARATELY_IGNORE_ERRORS, TonAccountV1, TonWalletKeyV1, TvmIntV1,
        TvmStackValueV1, checkpoint_body, finalize_body, get_method_id, internal_message,
        message_value, parse_stack, quote_with_margin, stack_of_uints, wallet_v5_transfer,
        wallet_v5r1_id,
    },
};
use std::collections::BTreeMap;

/// Lifetime of a wallet external message (seconds).
const EXTERNAL_LIFETIME_S: u32 = 120;
/// Time after which the messages that an accepted envelope caused have been delivered, unless
/// the network is severely congested (seconds). TON guarantees no bound.
const DELIVERY_S: u32 = 600;
/// How long a refusal may look for the transaction that it names.
const LOOKUP: std::time::Duration = std::time::Duration::from_mins(1);
/// What the wallet keeps for its own execution when it signs (nanotons).
const WALLET_GAS_RESERVE: u128 = 10_000_000;
/// Forwarding price of one message byte (nanotons), rounded up: the basechain takes 400 per
/// bit and 40,000 per cell of up to 127 bytes (configuration parameter 25).
const FORWARD_PRICE_PER_BYTE: u128 = 4_000;
/// One consumption bucket holds the flags of `2^9` outbound nonces (§5.3.3).
const BUCKET_SHIFT: u32 = 9;

/// Configured liteservers and deadlines, with an optional explicit list override.
pub(super) fn connect_config(
    network: SccpNetworkV1,
    config: &iroha_sccp_wallet::config::SccpClientConfig,
    liteservers: &str,
) -> Result<LiteClient> {
    let servers = if liteservers.trim().is_empty() {
        let entries = match network.source_chain() {
            SccpNetworkV1::TonMainnet => &config.endpoints.ton_liteservers,
            SccpNetworkV1::TonTestnet => &config.endpoints.ton_testnet_liteservers,
            _ => return Err(eyre!("expected a TON profile")),
        };
        LiteServerSet::from_config(network, entries)?
    } else {
        LiteServerSet::parse(
            network,
            &liteservers.split(',').map(str::trim).collect::<Vec<_>>(),
        )?
    };
    Ok(LiteClient::new(
        servers,
        LiteClientConfig {
            connect_timeout: config.request_timeout,
            request_timeout: config.request_timeout,
            ..LiteClientConfig::default()
        },
        FailoverPolicy::default(),
    ))
}

/// Parse a raw workchain-0 address `0:<64 hex>`.
pub(super) fn parse_account(text: &str) -> Result<TonAccountV1> {
    let hex_part = text
        .strip_prefix("0:")
        .ok_or_else(|| eyre!("a TON account is a raw `0:<64 hex>` address"))?;
    let bytes = hex::decode(hex_part).map_err(|_| eyre!("TON account id is not hex"))?;
    <[u8; 32]>::try_from(bytes).map_err(|_| eyre!("TON account id must be 32 bytes"))
}

pub(super) fn last_block(lite: &LiteClient) -> Result<BlockIdExt> {
    Ok(lite
        .get_masterchain_info()
        .map_err(|error| eyre!("getMasterchainInfo: {error}"))?
        .last)
}

/// Time from a hash-bound opened header at the exact block selected for all state queries.
/// The independently selected liteserver remains the external-chain observation boundary;
/// this helper does not claim to verify a TON finality chain.
pub(super) fn block_time_ms(lite: &LiteClient, block: BlockIdExt) -> Result<u64> {
    let proof = lite
        .get_block_header(block, 0)
        .map_err(|error| eyre!("getBlockHeader: {error}"))?;
    let seconds = header_time_seconds(lite.network(), block, &proof.header_proof)?;
    Ok(u64::from(seconds) * 1000)
}

/// Generation time in a header proof as a liteserver serializes it. Liteservers order the cells
/// differently from the one form the opener admits, so the proof is re-encoded first. The opener
/// still binds every cell to the block's root hash.
fn header_time_seconds(
    network: SccpNetworkV1,
    block: BlockIdExt,
    header_proof: &[u8],
) -> Result<u32> {
    let proof = iroha_sccp::ton_canonical_boc_v1(header_proof)
        .ok_or_else(|| eyre!("the requested masterchain header is not a bag of cells"))?;
    iroha_sccp::ton_masterchain_generation_time_seconds(
        network,
        iroha_sccp_rpc::builders::ton::block_id(&block),
        &proof,
    )
    .map_err(|error| eyre!("opened requested masterchain header: {error}"))
}

/// The `ConfigParam 18` storage prices in force at masterchain block `block` (`specs/sccp.md`
/// §5.3.5), opened against the block's own header and state. As for [`block_time_ms`], the
/// independently selected liteserver remains the external-chain observation boundary.
pub(super) fn storage_prices(
    lite: &LiteClient,
    block: BlockIdExt,
) -> Result<iroha_sccp::TonStoragePricesV1> {
    let header = lite
        .get_block_header(block, iroha_sccp_rpc::builders::ton::HEADER_MODE)
        .map_err(|error| eyre!("getBlockHeader: {error}"))?;
    let config = lite
        .get_config_params(0, block, vec![18])
        .map_err(|error| eyre!("getConfigParams 18: {error}"))?;
    iroha_sccp::ton_open_storage_prices(
        lite.network(),
        iroha_sccp_rpc::builders::ton::block_id(&block),
        &header.header_proof,
        &config.config_proof,
    )
    .map_err(|error| {
        eyre!(
            "ConfigParam 18 storage prices at block {}: {error}",
            block.seqno
        )
    })
}

/// Nanotons as a decimal TON amount.
pub(super) fn ton_text(nanotons: u128) -> String {
    format!(
        "{}.{:09}",
        nanotons / 1_000_000_000,
        nanotons % 1_000_000_000
    )
}

/// Run a current result stack at one explicitly selected masterchain block.
pub(super) fn run_stack_at(
    lite: &LiteClient,
    at: BlockIdExt,
    account: &TonAccountV1,
    method: &str,
    args: &[u64],
) -> Result<Vec<TvmStackValueV1>> {
    let result = lite
        .run_smc_method(
            4,
            at,
            AccountId {
                workchain: 0,
                address: *account,
            },
            get_method_id(method),
            stack_of_uints(args).map_err(|e| eyre!("{method} arguments: {e}"))?,
        )
        .map_err(|e| eyre!("runSmcMethod {method}: {e}"))?;
    ensure!(result.id == at, "get-method returned another block");
    ensure!(
        result.exit_code == 0 || result.exit_code == 1,
        "{method} exited with code {}",
        result.exit_code
    );
    parse_stack(
        &result
            .result
            .ok_or_else(|| eyre!("{method} returned no stack"))?,
    )
    .map_err(|e| eyre!("{method} result: {e}"))
}
fn integer_stack(values: Vec<TvmStackValueV1>) -> Result<Vec<Option<TvmIntV1>>> {
    values
        .into_iter()
        .map(|value| match value {
            TvmStackValueV1::Null => Ok(None),
            TvmStackValueV1::Integer(value) => Ok(Some(value)),
            TvmStackValueV1::Cell(_) => Err(eyre!("expected an integer result, received a cell")),
        })
        .collect()
}
/// Run an existing integer-only wallet/quote get method at the latest block.
fn run_method(
    lite: &LiteClient,
    account: &TonAccountV1,
    method: &str,
    args: &[u64],
) -> Result<Vec<Option<TvmIntV1>>> {
    integer_stack(run_stack_at(
        lite,
        last_block(lite)?,
        account,
        method,
        args,
    )?)
}

fn int_at(values: &[Option<TvmIntV1>], index: usize, what: &str) -> Result<TvmIntV1> {
    values
        .get(index)
        .copied()
        .flatten()
        .ok_or_else(|| eyre!("the minter state has no integer `{what}`"))
}

/// The user's deployed `v5r1` wallet and its key.
pub(super) struct TonWallet {
    address: TonAccountV1,
    key: TonWalletKeyV1,
}

impl TonWallet {
    /// Load `key_file` for the wallet at `address` and check the wallet's public key.
    pub(super) fn load(
        lite: &LiteClient,
        address: &str,
        key_file: &std::path::Path,
    ) -> Result<Self> {
        let address = parse_account(address)?;
        let key = TonWalletKeyV1::load(key_file).map_err(|error| eyre!("TON key file: {error}"))?;
        let public = run_method(lite, &address, "get_public_key", &[])?;
        ensure!(
            public.len() == 1,
            "wallet public-key reply has extra fields"
        );
        let public = int_at(&public, 0, "public key")?
            .to_u256()
            .ok_or_else(|| eyre!("the wallet public key is not a 256-bit value"))?;
        if public != key.public_key() {
            return Err(eyre!(
                "the key file does not control wallet 0:{}",
                hex::encode(address)
            ));
        }
        Ok(Self { address, key })
    }

    /// The wallet account.
    pub(super) const fn address(&self) -> &TonAccountV1 {
        &self.address
    }

    /// Prepare exact signed bytes without sending; the caller retains them before dispatch.
    pub(super) fn prepare(
        &self,
        lite: &LiteClient,
        messages: &[(iroha_sccp::v1::ton_cell::Cell, u8)],
    ) -> Result<Vec<u8>> {
        let (seqno, valid_until) = wallet_coordinates(lite, &self.address, messages)?;
        let boc = wallet_v5_transfer(
            &self.address,
            wallet_v5r1_id(lite.network()).ok_or_else(|| eyre!("expected a TON profile"))?,
            seqno,
            valid_until,
            messages,
            &self.key,
        )
        .map_err(|error| eyre!("wallet message: {error}"))?;
        Ok(boc)
    }
}

/// The sequence and deadline of the next wallet message, once the wallet can pay for `messages`.
fn wallet_coordinates(
    lite: &LiteClient,
    address: &TonAccountV1,
    messages: &[(Cell, u8)],
) -> Result<(u32, u32)> {
    let block = last_block(lite)?;
    let now = u32::try_from(block_time_ms(lite, block)? / 1000)?;
    require_current(now, super::wall_clock_ms() / 1000)?;
    let account = AccountId {
        workchain: 0,
        address: *address,
    };
    let state = lite
        .get_account_state(block, account)
        .wrap_err("wallet account")?;
    let balance = ton_watch::account_balance(lite.network(), &state.proof, address)
        .ok_or_else(|| eyre!("the wallet balance is unavailable"))?;
    require_funds(balance, messages)?;
    let seqno = wallet_seqno_at(lite, block, address)?;
    Ok((
        seqno,
        now.checked_add(EXTERNAL_LIFETIME_S)
            .ok_or_else(|| eyre!("wallet message deadline overflows"))?,
    ))
}

/// Refuse a newest block whose time (seconds) is half a message lifetime from this computer's
/// clock. The deadline comes from the block: one from the past leaves the message little or no
/// time, and one from the future would keep it valid, and its step open, for longer.
fn require_current(block_s: u32, clock_s: u64) -> Result<()> {
    ensure!(
        u64::from(block_s).abs_diff(clock_s) < u64::from(EXTERNAL_LIFETIME_S / 2),
        "the newest TON block has time {block_s}, but this computer's clock says {clock_s}; \
         check the clock, or use another liteserver"
    );
    Ok(())
}

/// Refuse messages that the wallet cannot pay for. It would accept the envelope and use its
/// sequence, but skip each transfer beyond its balance, and an unsent burn has no proof.
fn require_funds(balance: u128, messages: &[(Cell, u8)]) -> Result<()> {
    let mut value = 0_u128;
    let mut bytes = 0_u128;
    for (message, _) in messages {
        value = value.saturating_add(message_value(message)?);
        bytes = bytes.saturating_add(message.to_boc()?.len() as u128);
    }
    // The wallet pays to import its own envelope, which contains the messages, and to send them.
    let fees = WALLET_GAS_RESERVE.saturating_add(2 * bytes * FORWARD_PRICE_PER_BYTE);
    let required = value.saturating_add(fees);
    ensure!(
        balance >= required,
        "the TON wallet holds {} TON and needs {}: {} to attach, of which the unused part \
         returns, and {} for its fees",
        ton_text(balance),
        ton_text(required),
        ton_text(value),
        ton_text(fees)
    );
    Ok(())
}

fn wallet_seqno_at(lite: &LiteClient, block: BlockIdExt, address: &TonAccountV1) -> Result<u32> {
    let seqno = integer_stack(run_stack_at(lite, block, address, "seqno", &[])?)?;
    ensure!(seqno.len() == 1, "wallet seqno reply has extra fields");
    int_at(&seqno, 0, "seqno")?
        .to_u64()
        .and_then(|seqno| u32::try_from(seqno).ok())
        .ok_or_else(|| eyre!("the wallet seqno is not a u32"))
}

/// Authenticated retirement and the complete evidence needed to independently replay it.
#[derive(norito::derive::JsonSerialize)]
pub(super) struct WalletRetirement {
    wallet: String,
    original_seqno: u32,
    original_valid_until: u32,
    verified: iroha_sccp::light_client::ton::wallet_state::VerifiedTonWalletStateV1,
    proof: iroha_sccp::light_client::ton::wallet_state::TonAccountStateProofV1,
    light_client: SccpLightClientV1,
    signing_set: SccpLcConsensusSetV1,
    verification_time_ms: u64,
}

impl WalletRetirement {
    /// The wallet has accepted a message with the original's sequence.
    pub(super) const fn retired(&self) -> bool {
        self.verified.seqno() > self.original_seqno
    }

    /// The wallet has not accepted the original and never will: every later block is past its
    /// deadline.
    pub(super) const fn lapsed(&self) -> bool {
        !self.retired() && self.verified.as_of_s() >= self.original_valid_until
    }

    /// The wallet used the original's sequence long enough ago for the effects to be visible.
    pub(super) const fn delivered(&self) -> bool {
        self.retired()
            && self.verified.as_of_s() >= self.original_valid_until.saturating_add(DELIVERY_S)
    }
}

pub(super) struct AuthenticatedAccountEvidence {
    pub(super) profiles: iroha_sccp::light_client::profile::SccpChainProfilesV1,
    pub(super) replay: LightClientReplayV1,
    pub(super) proof: iroha_sccp::light_client::ton::wallet_state::TonAccountStateProofV1,
    pub(super) now: u64,
    pub(super) light_client: SccpLightClientV1,
    pub(super) signing_set: SccpLcConsensusSetV1,
}

pub(super) fn account_state_evidence(
    client: &BlockingClient,
    origin: &origin::AuthenticatedOrigin,
    lite: &LiteClient,
    account: [u8; 32],
) -> Result<Option<AuthenticatedAccountEvidence>> {
    let bounded_client = lite
        .budget()
        .deadline()
        .map(|deadline| client.with_request_deadline(deadline))
        .transpose()?;
    let client = bounded_client.as_ref().unwrap_or(client);
    let profiles = origin.light_client_profiles(client)?;
    let network = lite.network();
    let light_client = client
        .sccp()
        .light_client(network.source_chain())?
        .light_client;
    let newest = client
        .sccp()
        .light_client_sets(network.source_chain())?
        .into_iter()
        .find(|set| set.set_id == light_client.head.latest_set_id)
        .ok_or_else(|| eyre!("the original TON signing set is unavailable"))?;
    origin.verify_burn_light_client(network, &light_client, &newest)?;
    let now = origin.source_verification_time_ms(super::wall_clock_ms());
    let replay = LightClientReplayV1::new(
        &profiles,
        network,
        light_client,
        vec![newest.clone()],
        vec![],
    );
    let proof_lite = LiteClient::new(
        lite.servers().clone(),
        *lite.config(),
        FailoverPolicy::default(),
    )
    .with_budget(lite.budget().clone());
    let builder = iroha_sccp_rpc::builders::ton::TonBuilder::new(
        *profiles
            .ton_for(network.source_chain())
            .ok_or_else(|| eyre!("missing TON profile"))?,
        proof_lite,
    );
    let proof = match builder.account_state_proof(account, &replay, now) {
        Ok(proof) => proof,
        // The liteservers have no proof under the stored epoch yet; the caller asks again.
        Err(BuildError::Unavailable(_) | BuildError::NotServed(_) | BuildError::Lite(_)) => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    Ok(Some(AuthenticatedAccountEvidence {
        profiles,
        replay,
        proof,
        now,
        light_client,
        signing_set: newest,
    }))
}

pub(super) fn wallet_retirement(
    client: &BlockingClient,
    origin: &origin::AuthenticatedOrigin,
    lite: &LiteClient,
    original: &[u8],
) -> Result<Option<WalletRetirement>> {
    use iroha_sccp::light_client::ton::wallet_state::verify_wallet_state;
    let envelope = iroha_sccp_wallet::pure::ton::wallet_v5_envelope(original)?;
    // The canonical envelope parser admits only addr_std workchain zero.
    let account = envelope.wallet;
    let Some(evidence) = account_state_evidence(client, origin, lite, account)? else {
        return Ok(None);
    };
    let verified = verify_wallet_state(
        evidence
            .profiles
            .ton_for(lite.network().source_chain())
            .ok_or_else(|| eyre!("missing TON profile"))?,
        evidence.replay.state(),
        &evidence.proof,
        account,
        envelope.wallet_id,
        evidence.now,
    )?;
    Ok(Some(WalletRetirement {
        wallet: hex::encode(envelope.wallet),
        original_seqno: envelope.seqno,
        original_valid_until: envelope.valid_until,
        verified,
        proof: evidence.proof,
        light_client: evidence.light_client,
        signing_set: evidence.signing_set,
        verification_time_ms: evidence.now,
    }))
}

/// Build the exact unsigned v5r1 request without loading or invoking a private key.
pub(super) fn unsigned_wallet_request(
    lite: &LiteClient,
    wallet: &TonAccountV1,
    messages: &[(Cell, u8)],
) -> Result<Cell> {
    let (seqno, valid_until) = wallet_coordinates(lite, wallet, messages)?;
    Ok(iroha_sccp_wallet::pure::ton::wallet_v5_unsigned_request(
        wallet_v5r1_id(lite.network()).ok_or_else(|| eyre!("expected a TON profile"))?,
        seqno,
        valid_until,
        messages,
    )?)
}

/// Submit only an already retained external message; its seqno and deadline remain unchanged.
pub(super) fn broadcast(lite: &LiteClient, boc: &[u8]) -> Result<[u8; 32]> {
    let hash = iroha_sccp::ton_boc_single_root_hash_v1(boc)
        .ok_or_else(|| eyre!("original wallet message is not a canonical single-root BoC"))?;
    let response = lite
        .send_message(boc.to_vec())
        .map_err(|error| eyre!("sendMessage: {error}"))?;
    ensure!(
        response.status == 1,
        "liteserver refused original message ({})",
        response.status
    );
    Ok(hash)
}

/// One TON deployment (the minter) reached through liteservers.
pub(super) struct TonDestination {
    lite: LiteClient,
    config: iroha_sccp_wallet::config::SccpClientConfig,
    liteservers: String,
    minter: TonAccountV1,
    bucket_code: SccpTonCodeRefV1,
    destination: DestinationV1,
}

/// The settlement that a finalize or a void of one outbound message aims at.
#[derive(Clone, Copy)]
pub(super) struct SettlementIntent {
    /// The Taira message.
    pub(super) message_id: [u8; 32],
    /// Its outbound nonce.
    pub(super) nonce: u64,
    /// Aim at a void, of any kind and by any sender, instead of the mint.
    pub(super) void: bool,
}

impl SettlementIntent {
    /// Whether `event` settled the nonce, and then whether it settled it as intended. A settled
    /// nonce never settles again.
    fn settled_by(&self, event: &TerminalEvent) -> Option<bool> {
        settles(event, self.nonce).then(|| match *event {
            TerminalEvent::Finalized { message_id, .. } => {
                !self.void && message_id == self.message_id
            }
            TerminalEvent::Voided { message_id, .. } => {
                self.void && [self.message_id, [0; 32]].contains(&message_id)
            }
        })
    }
}

/// Whether `event` settled the outbound `nonce`, by a mint or a void.
fn settles(event: &TerminalEvent, nonce: u64) -> bool {
    match *event {
        TerminalEvent::Finalized { nonce: minted, .. } => minted == nonce,
        TerminalEvent::Voided {
            first_nonce, count, ..
        } => nonce
            .checked_sub(first_nonce)
            .is_some_and(|offset| offset < u64::from(count)),
    }
}

/// An event of the minter, in the form that the other commands take.
#[derive(norito::derive::JsonSerialize)]
struct EventLocator {
    message_id: String,
    /// Transaction as `LT:HASH`.
    transaction: String,
    /// Index of the event among the transaction's external messages.
    message_index: u16,
}

impl EventLocator {
    fn new(message_id: [u8; 32], transaction: Cursor, message_index: u16) -> Self {
        Self {
            message_id: hex::encode(message_id),
            transaction: format!("{}:{}", transaction.lt, hex::encode(transaction.hash)),
            message_index,
        }
    }
}

/// Why nothing is left to send for a settled `nonce`, and what follows from its settlement.
fn settled_refusal(nonce: u64, settlement: Option<&TerminalObservation>) -> eyre::Report {
    let at = |event: &TerminalObservation| {
        let hash = hex::encode(event.transaction.hash);
        (
            format!("{}:{hash}", event.transaction.lt),
            event.message_index,
        )
    };
    match settlement {
        Some(found) if matches!(found.event, TerminalEvent::Voided { .. }) => {
            let (transaction, index) = at(found);
            eyre!(
                "nonce {nonce} is already voided on the destination. Refund the message with \
                 `iroha sccp refund --tx-hash {transaction} --event-index {index}`"
            )
        }
        Some(found) => eyre!(
            "nonce {nonce} is already finalized on the destination, in transaction {}; nothing \
             is left to do",
            at(found).0
        ),
        None => eyre!(
            "nonce {nonce} is already settled on the destination, but no liteserver showed its \
             transaction in time. Look for it among the transactions of the minter. If it is a \
             void, refund the message with `iroha sccp refund --tx-hash LT:HASH`"
        ),
    }
}

/// A stale liteserver may have answered the checks before an envelope was signed (seconds).
const HISTORY_SLACK_S: u32 = 600;

/// Earliest block time (seconds) at which the retained envelope can have had an effect.
fn effect_start_s(step: &iroha_sccp_wallet::journal::SccpJournalStep) -> Result<u32> {
    let envelope = iroha_sccp_wallet::pure::ton::wallet_v5_envelope(&step.record().submission)?;
    Ok(envelope
        .valid_until
        .saturating_sub(EXTERNAL_LIFETIME_S + HISTORY_SLACK_S))
}

impl TonDestination {
    /// Fund only the original retained operation id, never a new finalize or burn.
    pub(super) fn prepare_retry(&self, wallet: &TonWallet, operation_id: u64) -> Result<Vec<u8>> {
        let body =
            iroha_sccp_wallet::pure::ton::retry_body(operation_id, operation_id, wallet.address())?;
        // The minter prices what this operation has left and refuses an id it does not retain.
        let value = self.quoted_value("retry_required_value", &[operation_id])?;
        let message =
            iroha_sccp_wallet::pure::ton::internal_message(&self.minter, value, true, body, None)?;
        wallet.prepare(
            &self.lite,
            &[(message, SEND_MODE_PAY_FEES_SEPARATELY_IGNORE_ERRORS)],
        )
    }

    /// Connect to configured liteservers, optionally overriding their public list.
    pub(super) fn connect(
        config: &iroha_sccp_wallet::config::SccpClientConfig,
        liteservers: &str,
        deployment: &SccpTonDeploymentV1,
        destination: DestinationV1,
    ) -> Result<Self> {
        Ok(Self {
            lite: connect_config(destination.network, config, liteservers)?,
            config: config.clone(),
            liteservers: liteservers.to_owned(),
            minter: deployment.master_account,
            bucket_code: deployment.bucket_code,
            destination,
        })
    }

    /// Whether the minter has consumed `nonce`: its message was finalized or voided, or its mint
    /// waits in the minter's recovery book.
    fn is_consumed(&self, nonce: u64) -> Result<bool> {
        let at = last_block(&self.lite)?;
        let index = nonce >> BUCKET_SHIFT;
        let read = |account: &TonAccountV1, method: &str, args: &[u64]| {
            integer_stack(run_stack_at(&self.lite, at, account, method, args)?)
        };
        // A bucket accepts nothing before the minter activated it, and may not exist yet.
        if index >= activated_buckets(&read(&self.minter, "get_sccp_recovery_state", &[])?)? {
            return Ok(false);
        }
        let bucket = bucket_account_id(&self.minter, index, self.bucket_code)?;
        let flag = read(&bucket, "is_consumed", &[nonce])?;
        ensure!(flag.len() == 1, "bucket reply has extra fields");
        bool_at(&flag, 0)
    }

    /// The minter as liteservers address it.
    const fn account(&self) -> AccountId {
        AccountId {
            workchain: 0,
            address: self.minter,
        }
    }

    /// The newest transaction of the minter that the preferred liteserver has.
    fn newest_transaction(&self) -> Result<Cursor> {
        let state = self
            .lite
            .get_account_state(last_block(&self.lite)?, self.account())
            .wrap_err("minter account")?;
        ton_watch::account_cursor(self.lite.network(), &state.proof, &self.minter)
            .ok_or_else(|| eyre!("the minter's newest transaction is unavailable"))
    }

    /// Find the settlement of the consumed `nonce`, newest transactions first, for at most
    /// [`LOOKUP`]. It only guides the operator: Taira verifies a proof of it.
    fn find_settlement(&self, nonce: u64) -> Result<Option<TerminalObservation>> {
        let _time = self.lite.budget().start(LOOKUP);
        let mut next = Some(self.newest_transaction()?);
        while let Some(cursor) = next {
            let page = self
                .lite
                .get_transactions(16, self.account(), cursor.lt, cursor.hash)?;
            let mut found = None;
            let read = ton_watch::terminal_events(
                &page.transactions,
                &self.minter,
                cursor,
                None,
                |event| {
                    if settles(&event.event, nonce) {
                        found = Some(event);
                    }
                    true
                },
            )?;
            if found.is_some() {
                return Ok(found);
            }
            next = read.next;
        }
        Ok(None)
    }

    /// Refuse to work on a nonce that is consumed already. Its bucket would reject the message
    /// without an event, so the attempt could only cost fees.
    pub(super) fn require_open(
        &self,
        client: &iroha::blocking::Client,
        original: &origin::AuthenticatedOrigin,
        nonce: u64,
    ) -> Result<()> {
        if !self.is_consumed(nonce)? {
            return Ok(());
        }
        let book = self.unsettled(client, original, (nonce, 0));
        if let flows::TonEffect::Open(reason) = book.effect {
            return Err(eyre!(
                "nonce {nonce} is consumed on the destination, but not settled as far as known: \
                 {reason}"
            ));
        }
        let settlement = self.find_settlement(nonce).unwrap_or_default();
        Err(settled_refusal(nonce, settlement.as_ref()))
    }

    fn unsettled(
        &self,
        client: &iroha::blocking::Client,
        original: &origin::AuthenticatedOrigin,
        (nonce, since_s): (u64, u32),
    ) -> super::ton_state::BookEntry {
        super::ton_state::unsettled(
            client,
            original,
            &self.lite,
            self.minter,
            self.destination.route_revision,
            (nonce, since_s),
        )
    }

    /// The liteserver client.
    pub(super) const fn lite(&self) -> &LiteClient {
        &self.lite
    }

    fn observe(&self) -> Result<Observation> {
        let at = last_block(&self.lite)?;
        let state = integer_stack(run_stack_at(
            &self.lite,
            at,
            &self.minter,
            "get_sccp_state",
            &[],
        )?)?;
        let committee = run_stack_at(&self.lite, at, &self.minter, "get_sccp_committee", &[])?;
        let checkpoints = integer_stack(run_stack_at(
            &self.lite,
            at,
            &self.minter,
            "get_sccp_checkpoints",
            &[],
        )?)?;
        parse_observation(
            self.destination.route_revision,
            &state,
            committee,
            &checkpoints,
            block_time_ms(&self.lite, at)?,
        )
    }
    /// Get method `method` of the minter returning one value in nanotons (a required-value
    /// quote, §5.3.5), plus the [`quote_with_margin`] margin: the minter returns what its step
    /// does not use.
    fn quoted_value(&self, method: &str, args: &[u64]) -> Result<u128> {
        let values = run_method(&self.lite, &self.minter, method, args)?;
        ensure!(values.len() == 1, "quote reply has extra fields");
        Ok(quote_with_margin(ton_coins(int_at(&values, 0, method)?)?))
    }

    /// Verify the actual current source and send a finalization from the selected wallet.
    pub(super) fn prepare_finalize(
        &self,
        bundle: &SccpMessageProofBundleV1,
        network: [u8; 32],
        instance: [u8; 32],
        required_control: u64,
        wallet: &TonWallet,
    ) -> Result<Vec<u8>> {
        let message = self.finalize_message(
            bundle,
            network,
            instance,
            required_control,
            wallet.address(),
        )?;
        wallet.prepare(
            &self.lite,
            &[(message, SEND_MODE_PAY_FEES_SEPARATELY_IGNORE_ERRORS)],
        )
    }

    /// Verify the same original bundle for signed submission and unsigned export.
    pub(super) fn finalize_message(
        &self,
        bundle: &SccpMessageProofBundleV1,
        network: [u8; 32],
        instance: [u8; 32],
        required_control: u64,
        response_wallet: &TonAccountV1,
    ) -> Result<Cell> {
        let observed = self.observe()?;
        ensure!(
            observed.network == network && observed.instance == instance,
            "Taira and minter identities differ"
        );
        super::administration::require_latest_control(
            observed.control.control_nonce,
            required_control,
        )?;
        ensure!(!observed.paused, "the destination is paused");
        let source = if observed
            .checkpoints
            .contains_key(&bundle.certificate.height)
        {
            CertificateUseV1::Checkpoint
        } else {
            CertificateUseV1::Inline
        };
        let verified = verify_message_bundle(
            bundle,
            &observed.context(self.destination),
            BundlePurposeV1::Finalize,
            source,
        )
        .map_err(|e| eyre!("proof bundle: {e}"))?;
        let nonce = verified.nonce();
        let value = self.quoted_value("finalize_required_value", &[nonce])?;
        let body = finalize_body(&verified, verified.nonce(), response_wallet)
            .map_err(|e| eyre!("finalize: {e}"))?;
        let message = internal_message(&self.minter, value, true, body, None)
            .map_err(|e| eyre!("internal message: {e}"))?;
        Ok(message)
    }
    /// Authenticate and send one complete destination control.
    pub(super) fn prepare_control(
        &self,
        bundle: &SccpControlProofBundleV1,
        network: [u8; 32],
        instance: [u8; 32],
        wallet: &TonWallet,
    ) -> Result<Vec<u8>> {
        let message = self.control_message(bundle, network, instance, wallet.address())?;
        wallet.prepare(
            &self.lite,
            &[(message, SEND_MODE_PAY_FEES_SEPARATELY_IGNORE_ERRORS)],
        )
    }

    /// Verified control internal message shared by signed and external-signer paths.
    pub(super) fn control_message(
        &self,
        bundle: &SccpControlProofBundleV1,
        network: [u8; 32],
        instance: [u8; 32],
        response_wallet: &TonAccountV1,
    ) -> Result<Cell> {
        let observed = self.observe()?;
        ensure!(
            observed.network == network && observed.instance == instance,
            "Taira and minter identities differ"
        );
        let source = if observed
            .checkpoints
            .contains_key(&bundle.certificate.height)
        {
            CertificateUseV1::Checkpoint
        } else {
            CertificateUseV1::Inline
        };
        let verified = verify_control_bundle(
            bundle,
            &observed.context(self.destination),
            &observed.control,
            source,
        )
        .map_err(|e| eyre!("control proof: {e}"))?;
        let value = self.quoted_value("apply_control_required_value", &[])?;
        let body = iroha_sccp_wallet::pure::ton::apply_control_body(
            &verified,
            verified.control_nonce(),
            response_wallet,
        )
        .map_err(|e| eyre!("control body: {e}"))?;
        let message = internal_message(&self.minter, value, true, body, None)
            .map_err(|e| eyre!("control message: {e}"))?;
        Ok(message)
    }

    /// Check the selected minter's original identity through its current strict getters.
    pub(super) fn verify_identity(&self, network: [u8; 32], instance: [u8; 32]) -> Result<()> {
        let observed = self.observe()?;
        ensure!(
            observed.network == network && observed.instance == instance,
            "Taira and minter identities differ"
        );
        Ok(())
    }

    /// Read complete applied control fields at one selected masterchain block.
    pub(super) fn control_observation(
        &self,
        network: [u8; 32],
        instance: [u8; 32],
    ) -> Result<(
        iroha_sccp_wallet::pure::control::DestinationControlStateV1,
        u64,
    )> {
        let observed = self.observe()?;
        ensure!(
            observed.network == network && observed.instance == instance,
            "Taira and the selected minter have different identities"
        );
        Ok((observed.control, observed.now_ms))
    }

    /// Verify a genuine checkpoint chain and send its current TON checkpoint messages in order.
    pub(super) fn prepare_rotation(
        &self,
        steps: &[SccpRotationV1],
        target: u64,
        network: [u8; 32],
        instance: [u8; 32],
        wallet: &TonWallet,
    ) -> Result<Vec<u8>> {
        let messages =
            self.rotation_messages(steps, target, network, instance, wallet.address())?;
        wallet.prepare(&self.lite, &messages)
    }

    /// Verified bounded checkpoint actions shared by signed and external-signer paths.
    pub(super) fn rotation_messages(
        &self,
        steps: &[SccpRotationV1],
        target: u64,
        network: [u8; 32],
        instance: [u8; 32],
        response_wallet: &TonAccountV1,
    ) -> Result<Vec<(Cell, u8)>> {
        let observed = self.observe()?;
        ensure!(
            observed.network == network && observed.instance == instance,
            "Taira and minter identities differ"
        );
        let plan = verify_rotation_steps(steps, &observed.context(self.destination), target)
            .map_err(|e| eyre!("committee checkpoint chain: {e}"))?;
        ensure!(!plan.is_empty(), "committee is already current");
        let value = self.quoted_value("checkpoint_required_value", &[])?;
        let messages = plan
            .steps()
            .iter()
            .map(|step| {
                let body = checkpoint_body(
                    step,
                    iroha_sccp::v1::finality::SccpFinalityHeaderV1::parse(
                        &step.certificate().header,
                    )
                    .map_err(|e| eyre!("verified header: {e}"))?
                    .height(),
                    response_wallet,
                )
                .map_err(|e| eyre!("checkpoint message: {e}"))?;
                Ok((
                    internal_message(&self.minter, value, true, body, None)
                        .map_err(|e| eyre!("internal message: {e}"))?,
                    SEND_MODE_PAY_FEES_SEPARATELY_IGNORE_ERRORS,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(messages)
    }
}

struct Observation {
    network: [u8; 32],
    instance: [u8; 32],
    committee: CommitteeStateV1,
    keys: Vec<[u8; 48]>,
    checkpoints: BTreeMap<u64, [u8; 32]>,
    paused: bool,
    control: DestinationControlStateV1,
    now_ms: u64,
}
impl Observation {
    fn context(&self, destination: DestinationV1) -> DestinationContextV1<'_> {
        DestinationContextV1 {
            taira_network_id: self.network,
            consensus_instance: self.instance,
            destination,
            flavor: DestinationFlavor::Ton,
            committee_state: self.committee,
            ton_keys: Some(&self.keys),
            checkpoints: &self.checkpoints,
            now_ms: self.now_ms,
        }
    }
}
fn bool_at(values: &[Option<TvmIntV1>], index: usize) -> Result<bool> {
    let value = int_at(values, index, "bool")?;
    if value.0 == [0; 33] {
        Ok(false)
    } else if value.0 == [0xff; 33] {
        Ok(true)
    } else {
        Err(eyre!("noncanonical TVM boolean"))
    }
}
/// Balance in a TEP-74 `get_wallet_data` reply: balance, owner, minter and wallet code.
fn jetton_balance(stack: &[TvmStackValueV1]) -> Result<u128> {
    match stack {
        [TvmStackValueV1::Integer(balance), _, _, _] => ton_coins(*balance),
        _ => Err(eyre!("get_wallet_data returned another reply")),
    }
}
fn ton_coins(value: TvmIntV1) -> Result<u128> {
    let bytes = value.to_u256().ok_or_else(|| eyre!("negative TON Coins"))?;
    ensure!(bytes[..17] == [0; 17], "value exceeds TON Coins");
    Ok(u128::from_be_bytes(bytes[16..].try_into()?))
}
fn keys_from_chunks(root: &Cell, n: usize) -> Result<Vec<[u8; 48]>> {
    ensure!(is_valid_committee_size(n), "invalid native committee size");
    let mut keys = Vec::with_capacity(n);
    let mut node = root;
    loop {
        let count = (n - keys.len()).min(2);
        let bytes = count * 48;
        let more = keys.len() + count < n;
        ensure!(
            node.bit_len() == bytes * 8 + 1 && node.refs().len() == usize::from(more),
            "noncanonical key chunk shape"
        );
        ensure!(
            (node.data()[bytes] & 0x80 != 0) == more,
            "noncanonical key chunk continuation"
        );
        keys.extend_from_slice(node.data()[..bytes].as_chunks::<48>().0);
        if !more {
            return Ok(keys);
        }
        node = node.refs()[0]
            .cell()
            .ok_or_else(|| eyre!("opaque key chunk"))?;
    }
}
fn parse_observation(
    revision: u32,
    state: &[Option<TvmIntV1>],
    mut committee: Vec<TvmStackValueV1>,
    checkpoints: &[Option<TvmIntV1>],
    now_ms: u64,
) -> Result<Observation> {
    ensure!(
        state.len() == 24 && committee.len() == 7 && checkpoints.len() == 7,
        "current minter result arity differs"
    );
    let u64_at = |values: &[Option<TvmIntV1>], i| {
        int_at(values, i, "uint64")?
            .to_u64()
            .ok_or_else(|| eyre!("invalid uint64 field"))
    };
    let word_at = |values: &[Option<TvmIntV1>], i| {
        int_at(values, i, "uint256")?
            .to_u256()
            .ok_or_else(|| eyre!("invalid uint256 field"))
    };
    ensure!(bool_at(state, 0)?, "minter is uninitialized");
    ensure!(
        u64_at(state, 4)? == u64::from(revision),
        "minter revision differs from selected registry record"
    );
    let current = CommitteeStateV1 {
        root: word_at(state, 9)?,
        until_ms: u64_at(state, 10)?,
        start: u64_at(state, 11)?,
        high: u64_at(state, 12)?,
        generation: u64_at(state, 13)?,
        equivocated: bool_at(state, 1)?,
    };
    let TvmStackValueV1::Cell(keys) = committee.pop().expect("checked arity") else {
        return Err(eyre!("committee key result is not a cell"));
    };
    let fields = integer_stack(committee)?;
    ensure!(
        word_at(&fields, 0)? == current.root
            && u64_at(&fields, 1)? == current.until_ms
            && u64_at(&fields, 2)? == current.start
            && u64_at(&fields, 3)? == current.high
            && u64_at(&fields, 4)? == current.generation,
        "committee and minter observations differ"
    );
    let keys = keys_from_chunks(&keys, usize::try_from(u64_at(&fields, 5)?)?)?;
    ensure!(
        committee_root(&keys) == Some(current.root),
        "stored canonical keys differ from current root"
    );
    let count = usize::try_from(u64_at(checkpoints, 0)?)?;
    ensure!(count <= 3, "too many TON checkpoints");
    let mut stored = BTreeMap::new();
    let mut previous = 0;
    for index in 0..3 {
        let height = u64_at(checkpoints, 1 + 2 * index)?;
        let id = word_at(checkpoints, 2 + 2 * index)?;
        if index < count {
            ensure!(
                height > previous && id != [0; 32],
                "invalid or reordered checkpoint slot"
            );
            stored.insert(height, id);
            previous = height;
        } else {
            ensure!(
                height == 0 && id == [0; 32],
                "unused checkpoint slot is nonzero"
            );
        }
    }
    let network = word_at(state, 2)?;
    let instance = word_at(state, 3)?;
    ensure!(
        network != [0; 32] && instance != [0; 32],
        "zero minter identity"
    );
    let parliament_paused = bool_at(state, 16)?;
    let fast_pause_until_ms = u64_at(state, 17)?;
    let paused = bool_at(state, 18)?;
    ensure!(
        paused == (parliament_paused || now_ms < fast_pause_until_ms),
        "pause observation differs from selected block time"
    );
    Ok(Observation {
        network,
        instance,
        committee: current,
        keys,
        checkpoints: stored,
        paused,
        control: DestinationControlStateV1 {
            control_nonce: u64_at(state, 19)?,
            parliament_paused,
            fast_pause_until_ms,
        },
        now_ms,
    })
}

#[cfg(test)]
pub(super) fn test_wallet_retirement(observed_seqno: u32) -> WalletRetirement {
    tests::retirement(observed_seqno, tests::WALLET_STATE_S + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header proof of TON testnet block 106717594 exactly as a public liteserver sent it.
    #[test]
    fn a_header_in_liteserver_cell_order_gives_its_block_time() {
        let proof = hex::decode(
            "\
            b5ee9c720102070100014700094603df21d66b05412482682801dff5148da9696380901f50b283ac431603b6\
            6edf70001801241011ef55aafffffffd0203040501a09bc7a987000000000401065c619a0000000000ffffff\
            ff00000000000000006b2f299000006bf2a590fc0000006bf2a590fc0494193a3400097ce6065c6197065c59\
            e0c40000001300000000000003ee0628480101d338b12ac294f3e5d09efd07e08fa46bdff1a37dbad504a489\
            dc0cd127c1e562000428480101cbe80a157d9a684e3acaec22011e4e2de89d27046e534d8d4eaa79e1106812\
            9a00172848010162a10505f4370494dfcda5cf13d8caa9e74c1a5d04c75ce30ef20f1a005e50b70007009800\
            006bf2a581b9c4065c61998be6201ef78e6aac39a186fde0ed4036fd30389c3076bb7976c799f56f5183fddb\
            6025f6bc0dae6a471f41228b7717606f2301e1c3fa9dca59539f25828e1b3f",
        )
        .unwrap();
        let hash = |text: &str| <[u8; 32]>::try_from(hex::decode(text).unwrap()).unwrap();
        let block = BlockIdExt {
            workchain: -1,
            shard: 0x8000_0000_0000_0000,
            seqno: 106_717_594,
            root_hash: hash("df21d66b05412482682801dff5148da9696380901f50b283ac431603b66edf70"),
            file_hash: hash("831b94cf177a35326dadd7edc25a6fdf5ee52f8e48ecc5ae23cb99950b492702"),
        };
        let network = SccpNetworkV1::TonTestnet;
        assert_eq!(
            header_time_seconds(network, block, &proof).unwrap(),
            1_798_252_944
        );
        assert!(
            iroha_sccp::ton_masterchain_generation_time_seconds(
                network,
                iroha_sccp_rpc::builders::ton::block_id(&block),
                &proof,
            )
            .is_err(),
            "the opener admits only canonical proofs"
        );
        let mut foreign = block;
        foreign.root_hash[0] ^= 1;
        assert!(header_time_seconds(network, foreign, &proof).is_err());
        assert!(header_time_seconds(SccpNetworkV1::TonMainnet, block, &proof).is_err());
        assert!(header_time_seconds(network, block, &proof[1..]).is_err());
    }

    #[test]
    fn nanotons_print_as_exact_decimal_ton() {
        assert_eq!(ton_text(0), "0.000000000");
        assert_eq!(ton_text(100_000_000), "0.100000000");
        assert_eq!(ton_text(19_426_242_067), "19.426242067");
    }

    #[test]
    fn burn_checks_the_balance_of_an_exact_wallet_reply() {
        let reply = |balance| {
            vec![
                balance,
                TvmStackValueV1::Null,
                TvmStackValueV1::Null,
                TvmStackValueV1::Null,
            ]
        };
        let units = |value| TvmStackValueV1::Integer(uint(value));
        assert_eq!(jetton_balance(&reply(units(15))).unwrap(), 15);
        assert!(jetton_balance(&reply(TvmStackValueV1::Null)).is_err());
        assert!(jetton_balance(&reply(units(15))[..3]).is_err());
        assert!(jetton_balance(&[]).is_err());
    }

    /// Block time of the wallet state that [`retirement`] proves.
    pub(super) const WALLET_STATE_S: u32 = 1_790_000_000;

    pub(super) fn retirement(observed_seqno: u32, valid_until: u32) -> WalletRetirement {
        use iroha_data_model::sccp::light_client::{
            SccpLcInitExpectationV1, SccpLightClientParamsV1,
        };
        use iroha_sccp::{
            light_client::{
                initialize_light_client_with_profiles, profile::SccpChainProfilesV1,
                state::SccpLcMemoryStateV1, ton::wallet_state::verify_wallet_state,
            },
            test_support::ton::SyntheticTonChainV1,
        };
        let chain = SyntheticTonChainV1::new([71; 32]);
        let profiles = SccpChainProfilesV1::genesis();
        let time = WALLET_STATE_S;
        let now = u64::from(time) * 1000 + 60_000;
        let network = SccpNetworkV1::TonMainnet;
        let mut state = SccpLcMemoryStateV1::new();
        let initial = initialize_light_client_with_profiles(
            profiles,
            &state,
            network,
            SccpLcInitExpectationV1::Absent,
            &SccpLightClientParamsV1::defaults_for(network).unwrap(),
            &chain.bootstrap(100, 0, time, time + 65536),
            now,
        )
        .unwrap();
        state.install(network, &initial);
        let code_hash =
            hex::decode("20834b7b72b112147e1b2fb457b84e74d1a30f04f737d4f62a668e9552d2b72f")
                .unwrap()
                .try_into()
                .unwrap();
        let proof = chain.wallet_state_proof(
            [9; 32],
            iroha_sccp_wallet::pure::ton::WALLET_V5R1_MAINNET_ID,
            observed_seqno,
            code_hash,
            time,
        );
        let verified = verify_wallet_state(
            &profiles.ton,
            &state,
            &proof,
            [9; 32],
            iroha_sccp_wallet::pure::ton::WALLET_V5R1_MAINNET_ID,
            now,
        )
        .unwrap();
        WalletRetirement {
            wallet: hex::encode([9; 32]),
            original_seqno: 7,
            original_valid_until: valid_until,
            verified,
            proof,
            light_client: initial.light_client,
            signing_set: initial.sets[0].clone(),
            verification_time_ms: now,
        }
    }

    #[test]
    fn terminal_and_maintenance_evidence_both_require_original_wallet_retirement() {
        use flows::TonEffect::{Absent, Applied, Open};
        use iroha_sccp_wallet::journal::{SccpEvidenceItemV1, SccpStepOutcomeKindV1};
        let effect = || {
            vec![SccpEvidenceItemV1 {
                label: "verified.original_terminal_or_upkeep".to_owned(),
                bytes: vec![1, 2, 3],
            }]
        };
        for kind in [
            SccpStepOutcomeKindV1::Confirmed,
            SccpStepOutcomeKindV1::Superseded,
        ] {
            for seqno in [6, 7] {
                let observe = |valid_until| {
                    flows::ton_outcome(Applied(effect()), kind, [3; 32], true, || {
                        Ok(Some(retirement(seqno, valid_until)))
                    })
                    .unwrap()
                };
                assert!(
                    observe(WALLET_STATE_S + 1).is_none(),
                    "even an exact terminal effect must leave a live wallet envelope pending"
                );
                // Another relayer's effect counts once the wallet can only refuse the original.
                let lapsed = observe(WALLET_STATE_S).expect("the envelope expired unused");
                assert_eq!(lapsed.outcome, kind);
                assert_eq!(lapsed.evidence[0], effect()[0]);
                assert_eq!(lapsed.evidence[1].label, "ton.original_wallet_retirement");
            }
            assert!(
                flows::ton_outcome(Absent, kind, [3; 32], false, || {
                    Ok(Some(retirement(8, WALLET_STATE_S - 10_000)))
                })
                .unwrap()
                .is_none(),
                "a used wallet sequence alone proves neither the effect nor its absence"
            );
            let open = |seqno| {
                flows::ton_outcome(Open("a mint waits".into()), kind, [3; 32], true, || {
                    Ok(Some(retirement(seqno, WALLET_STATE_S - 10_000)))
                })
                .unwrap()
                .map(|outcome| outcome.outcome)
            };
            assert_eq!(open(8), None, "the original may have caused that mint");
            // An envelope that the wallet never used did not, so another relayer's mint must
            // not hold its step.
            assert_eq!(open(7), Some(SccpStepOutcomeKindV1::Failed));
            assert!(
                flows::ton_outcome(Applied(effect()), kind, [3; 32], true, || {
                    Err(eyre!("original wallet observation unavailable"))
                })
                .is_err()
            );
            let outcome = flows::ton_outcome(Applied(effect()), kind, [3; 32], false, || {
                Ok(Some(retirement(8, WALLET_STATE_S + 1)))
            })
            .unwrap()
            .unwrap();
            assert_eq!(outcome.outcome, kind);
            assert_eq!(outcome.transaction, vec![3; 32]);
            assert_eq!(outcome.evidence[0], effect()[0]);
            assert_eq!(outcome.evidence[1].label, "ton.original_wallet_retirement");
            let retained: norito::json::Value =
                norito::json::from_slice(&outcome.evidence[1].bytes).unwrap();
            assert_eq!(retained["original_seqno"].as_u64(), Some(7));
            assert_eq!(retained["verified"]["seqno"].as_u64(), Some(8));
        }
    }

    #[test]
    fn an_envelope_without_effect_fails_only_when_the_wallet_state_excludes_it() {
        use iroha_sccp_wallet::journal::SccpStepOutcomeKindV1;
        let now = WALLET_STATE_S;
        let failed = |seqno, valid_until, closes_when_lapsed| {
            let outcome = flows::ton_outcome(
                flows::TonEffect::Absent,
                SccpStepOutcomeKindV1::Confirmed,
                [3; 32],
                closes_when_lapsed,
                || Ok(Some(retirement(seqno, valid_until))),
            )
            .unwrap();
            if let Some(outcome) = &outcome {
                assert_eq!(outcome.outcome, SccpStepOutcomeKindV1::Failed);
                assert_eq!(outcome.evidence.len(), 1);
                assert_eq!(outcome.evidence[0].label, "ton.original_wallet_retirement");
            }
            outcome.is_some()
        };
        for closes_when_lapsed in [false, true] {
            // The wallet refuses a message in the second of its deadline and later. Its
            // sequence is unused, so this holds for a burn as well.
            assert!(failed(7, now, closes_when_lapsed));
            assert!(!failed(7, now + 1, closes_when_lapsed));
            // The sequence is used, and the caused messages may still be on their way.
            assert!(!failed(8, now - DELIVERY_S + 1, closes_when_lapsed));
        }
        // Only an operation that cannot take effect twice is given up without its effect.
        assert!(failed(8, now - DELIVERY_S, true));
        assert!(!failed(8, now - DELIVERY_S, false));
        assert!(
            flows::ton_outcome(
                flows::TonEffect::Absent,
                SccpStepOutcomeKindV1::Confirmed,
                [3; 32],
                true,
                || Ok(None)
            )
            .unwrap()
            .is_none(),
            "no proof of the wallet state is available yet"
        );
    }

    #[test]
    fn unrelated_upkeep_does_not_release_a_live_original_wallet_seqno() {
        use iroha_data_model::{NetworkId, bridge::SccpNetworkV1};
        use iroha_sccp_wallet::{
            flow::{SccpFlowActionV1 as Action, SccpFlowV1, drive_step},
            journal::{
                SccpEvidenceItemV1, SccpFlowIdV1, SccpFlowKindV1, SccpJournalOutcomeV1,
                SccpJournalRoot, SccpStepOutcomeKindV1,
            },
        };
        let base =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/sccp-continuation");
        std::fs::create_dir_all(&base).unwrap();
        // Private-directory custody admits only normal path components.
        let base = base.canonicalize().unwrap();
        let dir = tempfile::Builder::new()
            .prefix("ton-nonce-retirement-")
            .tempdir_in(base)
            .unwrap();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([7; 32]),
        ));
        let journal = SccpJournalRoot::open(&dir.path().join("journal"))
            .unwrap()
            .network(&network)
            .unwrap()
            .flow(&SccpFlowIdV1 {
                kind: SccpFlowKindV1::CommitteeSync,
                id: [3; 32],
            })
            .unwrap();
        let flow = SccpFlowV1::open(journal, *network.as_bytes()).unwrap();
        let evidence = || {
            vec![SccpEvidenceItemV1 {
                label: "verified.prerequisite".to_owned(),
                bytes: vec![1],
            }]
        };
        let step = flow
            .prepare(
                Action::Checkpoint,
                SccpNetworkV1::TonMainnet,
                vec![7],
                evidence(),
            )
            .unwrap();
        step.begin_submission().unwrap();
        for observed in [6, 7] {
            let outcome = drive_step::<eyre::Report>(
                &step,
                |_| {
                    Ok(retirement(observed, WALLET_STATE_S + 1).retired().then(|| {
                        SccpJournalOutcomeV1 {
                            outcome: SccpStepOutcomeKindV1::Confirmed,
                            transaction: vec![7],
                            evidence: evidence(),
                        }
                    }))
                },
                |_| panic!("observation-only recovery must not dispatch"),
            )
            .unwrap();
            assert!(
                outcome.is_none(),
                "another relayer's upkeep does not retire our wallet nonce"
            );
        }
        drop(step);
        assert!(flow.pending().unwrap().is_some());
        assert!(
            flow.prepare(
                Action::Control,
                SccpNetworkV1::TonMainnet,
                vec![7, 1],
                evidence()
            )
            .is_err(),
            "a second action cannot reuse the live original seqno"
        );
        let step = flow.latest(Action::Checkpoint).unwrap().unwrap();
        assert!(
            drive_step::<eyre::Report>(
                &step,
                |_| Ok(retirement(8, WALLET_STATE_S + 1)
                    .retired()
                    .then(|| SccpJournalOutcomeV1 {
                        outcome: SccpStepOutcomeKindV1::Confirmed,
                        transaction: vec![7],
                        evidence: evidence(),
                    })),
                |_| panic!("retired original must not dispatch")
            )
            .unwrap()
            .is_some()
        );
        drop(step);
        assert!(
            flow.prepare(
                Action::Control,
                SccpNetworkV1::TonMainnet,
                vec![8],
                evidence()
            )
            .is_ok()
        );
    }

    #[test]
    fn a_wallet_message_needs_a_current_block_and_enough_ton() {
        assert!(require_current(1_000, 1_059).is_ok());
        assert!(require_current(1_059, 1_000).is_ok());
        assert!(require_current(1_000, 1_060).is_err());
        assert!(require_current(1_060, 1_000).is_err());

        let body = iroha_sccp_wallet::pure::ton::retry_body(7, 7, &[9; 32]).unwrap();
        let message = |value| {
            (
                internal_message(&[8; 32], value, true, body.clone(), None).unwrap(),
                SEND_MODE_PAY_FEES_SEPARATELY_IGNORE_ERRORS,
            )
        };
        let messages = [message(1_000_000_000), message(250_000_000)];
        let bytes: usize = messages
            .iter()
            .map(|(message, _)| message.to_boc().unwrap().len())
            .sum();
        let required =
            1_250_000_000 + WALLET_GAS_RESERVE + 2 * bytes as u128 * FORWARD_PRICE_PER_BYTE;
        assert!(require_funds(required, &messages).is_ok());
        let refused = require_funds(required - 1, &messages).unwrap_err();
        assert!(
            refused.to_string().contains("1.250000000 to attach"),
            "{refused}"
        );
        // The value alone would let the wallet accept the message and then skip its transfer.
        assert!(require_funds(1_250_000_000, &messages).is_err());
    }

    #[test]
    fn a_settled_nonce_is_refused_with_what_its_settlement_calls_for() {
        let found = |event| TerminalObservation {
            transaction: Cursor {
                lt: 41,
                hash: [0xab; 32],
            },
            message_index: 2,
            event,
        };
        let voided = found(TerminalEvent::Voided {
            message_id: [0; 32],
            first_nonce: 0,
            count: 512,
        });
        let position = format!("41:{}", "ab".repeat(32));
        let refund = settled_refusal(19, Some(&voided)).to_string();
        assert!(
            refund.contains(&format!("refund --tx-hash {position} --event-index 2`")),
            "{refund}"
        );
        let minted = found(TerminalEvent::Finalized {
            message_id: [5; 32],
            nonce: 19,
        });
        let done = settled_refusal(19, Some(&minted)).to_string();
        assert!(
            done.contains(&position) && !done.contains("refund"),
            "{done}"
        );
        // Which of the two it was is unknown, so the refusal claims neither.
        let unknown = settled_refusal(19, None).to_string();
        assert!(unknown.contains("If it is a void, refund"), "{unknown}");
    }

    #[test]
    fn one_settlement_of_the_nonce_decides_a_finalize_and_a_void() {
        let intent = |void| SettlementIntent {
            message_id: [5; 32],
            nonce: 19,
            void,
        };
        let voided = |message_id, first_nonce, count| TerminalEvent::Voided {
            message_id,
            first_nonce,
            count,
        };
        let minted = |message_id, nonce| TerminalEvent::Finalized { message_id, nonce };
        for (event, finalizes, voids) in [
            (minted([5; 32], 19), Some(true), Some(false)),
            (minted([5; 32], 20), None, None),
            (minted([6; 32], 19), Some(false), Some(false)),
            (voided([5; 32], 19, 1), Some(false), Some(true)),
            (voided([6; 32], 19, 1), Some(false), Some(false)),
            // A frozen range of any relayer covers the nonce as well.
            (voided([0; 32], 0, 512), Some(false), Some(true)),
            (voided([0; 32], 10, 9), None, None),
            (voided([0; 32], 20, 5), None, None),
        ] {
            assert_eq!(intent(false).settled_by(&event), finalizes, "{event:?}");
            assert_eq!(intent(true).settled_by(&event), voids, "{event:?}");
        }
    }

    #[test]
    fn the_activated_bucket_prefix_is_the_third_recovery_field() {
        let reply = [Some(uint(2)), Some(uint(9)), Some(uint(3))];
        assert_eq!(activated_buckets(&reply).unwrap(), 3);
        assert!(activated_buckets(&reply[..2]).is_err());
        assert!(activated_buckets(&[reply[0], reply[1], None]).is_err());
        assert_eq!(
            1_u64 << BUCKET_SHIFT,
            iroha_sccp::v1::constants::MAX_VOID_FROZEN_RANGE_TON
        );
    }

    #[test]
    fn coin_quotes_preserve_the_full_ton_width() {
        assert_eq!(ton_coins(uint(u64::MAX)).unwrap(), u128::from(u64::MAX));
        let maximum = (1_u128 << 120) - 1;
        let mut bytes = [0; 33];
        bytes[17..].copy_from_slice(&maximum.to_be_bytes());
        assert_eq!(ton_coins(TvmIntV1(bytes)).unwrap(), maximum);
        bytes[17] = 1;
        assert!(ton_coins(TvmIntV1(bytes)).is_err());
        assert!(ton_coins(TvmIntV1([0xff; 33])).is_err());
    }

    #[test]
    fn raw_accounts_parse() {
        assert_eq!(
            parse_account(&format!("0:{}", "ab".repeat(32))).expect("parses"),
            [0xab; 32]
        );
        assert!(parse_account("-1:00").is_err());
        assert!(parse_account("0:zz").is_err());
        let config = iroha_sccp_wallet::config::SccpClientConfig::from_user(
            iroha::config::sccp::SccpClientConfigUser::default(),
            std::path::Path::new("target/sccp-continuation/ton-config-test"),
        )
        .unwrap();
        assert!(connect_config(SccpNetworkV1::TonTestnet, &config, "not-a-server").is_err());
    }
    fn uint(value: u64) -> TvmIntV1 {
        let mut bytes = [0; 33];
        bytes[25..].copy_from_slice(&value.to_be_bytes());
        TvmIntV1(bytes)
    }
    fn word(value: [u8; 32]) -> TvmIntV1 {
        let mut bytes = [0; 33];
        bytes[1..].copy_from_slice(&value);
        TvmIntV1(bytes)
    }
    type GetterFixture = (
        Vec<Option<TvmIntV1>>,
        Vec<TvmStackValueV1>,
        Vec<Option<TvmIntV1>>,
        Vec<[u8; 48]>,
    );

    fn fixture() -> GetterFixture {
        use iroha_crypto::{Algorithm, KeyPair};
        let mut keys: Vec<[u8; 48]> = (1..=4)
            .map(|seed| {
                KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
                    .unwrap()
                    .public_key()
                    .to_bytes()
                    .1
                    .try_into()
                    .unwrap()
            })
            .collect();
        keys.sort_unstable();
        let root = committee_root(&keys).unwrap();
        let mut state = vec![Some(uint(0)); 24];
        state[0] = Some(TvmIntV1([0xff; 33]));
        state[1] = Some(TvmIntV1([0xff; 33]));
        state[2] = Some(word([1; 32]));
        state[3] = Some(word([2; 32]));
        state[4] = Some(uint(3));
        state[9] = Some(word(root));
        state[10] = Some(uint(1000));
        state[11] = Some(uint(1));
        state[12] = Some(uint(7));
        state[13] = Some(uint(2));
        state[16] = Some(TvmIntV1([0xff; 33]));
        state[18] = Some(TvmIntV1([0xff; 33]));
        state[19] = Some(uint(7));
        let mut committee = [word(root), uint(1000), uint(1), uint(7), uint(2), uint(4)]
            .into_iter()
            .map(TvmStackValueV1::Integer)
            .collect::<Vec<_>>();
        committee.push(TvmStackValueV1::Cell(
            iroha_sccp::v1::ton_cell::key_chunks(&keys).unwrap(),
        ));
        let checkpoints = vec![
            Some(uint(2)),
            Some(uint(3)),
            Some(word([3; 32])),
            Some(uint(7)),
            Some(word([7; 32])),
            Some(uint(0)),
            Some(word([0; 32])),
        ];
        (state, committee, checkpoints, keys)
    }
    #[test]
    fn native_minter_observation_retains_current_keys_latch_and_checkpoint_slots() {
        let (state, committee, checkpoints, keys) = fixture();
        let observed = parse_observation(3, &state, committee, &checkpoints, 100).unwrap();
        assert_eq!(observed.network, [1; 32]);
        assert_eq!(observed.instance, [2; 32]);
        assert_eq!(observed.keys, keys);
        assert_eq!(observed.committee.root, committee_root(&keys).unwrap());
        assert!(observed.committee.equivocated);
        assert!(observed.paused);
        assert_eq!(observed.control.control_nonce, 7);
        assert!(observed.control.parliament_paused);
        assert_eq!(observed.control.fast_pause_until_ms, 0);
        assert_eq!(
            observed.checkpoints,
            BTreeMap::from([(3, [3; 32]), (7, [7; 32])])
        );
        assert_eq!(observed.now_ms, 100);
    }
    #[test]
    fn native_minter_observation_rejects_mixed_schema_keys_and_checkpoint_slots() {
        let (state, committee, checkpoints, _) = fixture();
        for case in 0..10 {
            let mut state = state.clone();
            let mut committee = committee.clone();
            let mut checkpoints = checkpoints.clone();
            match case {
                0 => {
                    state.pop();
                }
                1 => state[0] = Some(uint(1)),
                2 => state[4] = Some(uint(4)),
                3 => committee[4] = TvmStackValueV1::Integer(uint(3)),
                4 => committee[5] = TvmStackValueV1::Integer(uint(5)),
                5 => committee[6] = TvmStackValueV1::Null,
                6 => checkpoints[3] = Some(uint(3)),
                7 => checkpoints[6] = Some(word([8; 32])),
                8 => state[2] = Some(word([0; 32])),
                _ => state[16] = Some(uint(0)),
            }
            assert!(
                parse_observation(3, &state, committee, &checkpoints, 100).is_err(),
                "case {case}"
            );
        }
    }
    #[test]
    fn key_chunks_and_integer_projection_reject_wrong_physical_shapes() {
        use iroha_sccp::v1::ton_cell::{CellBuilder, CellRef, key_chunks};
        let (_, _, _, keys) = fixture();
        let root = key_chunks(&keys).unwrap();
        assert_eq!(keys_from_chunks(&root, 4).unwrap(), keys);
        assert!(keys_from_chunks(&root, 31).is_err());
        assert!(keys_from_chunks(&root, 0).is_err());
        let mut opaque = CellBuilder::new();
        opaque
            .store_bytes(&keys[..2].concat())
            .unwrap()
            .store_bit(true)
            .unwrap()
            .store_ref(CellRef::opaque(
                *root.refs()[0].hash(),
                root.refs()[0].depth(),
            ))
            .unwrap();
        assert!(keys_from_chunks(&opaque.build(), 4).is_err());
        let mut trailing = CellBuilder::new();
        trailing.store_bytes(root.data()).unwrap();
        assert!(keys_from_chunks(&trailing.build(), 4).is_err());
        assert!(integer_stack(vec![TvmStackValueV1::Cell(root)]).is_err());
        assert_eq!(
            integer_stack(vec![
                TvmStackValueV1::Null,
                TvmStackValueV1::Integer(uint(7))
            ])
            .unwrap(),
            vec![None, Some(uint(7))]
        );
    }
}

impl TonDestination {
    /// Search the minter's history for the effect of the original retained by `step`. The history
    /// has to reach the logical time `proven_lt`. `read` inspects one page from a cursor down to
    /// an optional known one and sets the effect.
    fn search_history<E>(
        &self,
        step: &iroha_sccp_wallet::journal::SccpJournalStep,
        proven_lt: u64,
        mut read: impl FnMut(
            &[u8],
            Cursor,
            Option<Cursor>,
            &mut Option<E>,
        ) -> Result<ton_watch::HistoryPage, ton_watch::CertificatePageError>,
    ) -> Result<Option<E>> {
        let mut found = None;
        let range = ton_history::Range {
            account: self.minter,
            head: self.newest_transaction()?,
            proven_lt,
            start_s: effect_start_s(step)?,
        };
        ton_history::search(step, &range, |cursor, known| {
            let page = self
                .lite
                .get_transactions(16, self.account(), cursor.lt, cursor.hash)
                .wrap_err("minter history")?;
            let read = read(&page.transactions, cursor, known, &mut found)
                .wrap_err("linked minter history")?;
            Ok(found.is_none().then_some(read))
        })
        .inspect_err(|error| {
            // The transport itself moves on after an error answer.
            if ton_history::is_contradiction(error) {
                self.lite.rotate_preferred();
            }
        })?;
        Ok(found)
    }

    /// Find the settlement of the message's nonce in the linked history, then verify its TON
    /// finality. Whoever caused it, only one settlement of a nonce exists.
    ///
    /// The effect is absent if the nonce settled the other way, or if neither the history since
    /// the original was signed nor the minter's recovery book has the nonce.
    pub(super) fn terminal_evidence(
        &self,
        client: &iroha::blocking::Client,
        original: &origin::AuthenticatedOrigin,
        profiles: &iroha_sccp::light_client::profile::SccpChainProfilesV1,
        step: &iroha_sccp_wallet::journal::SccpJournalStep,
        intent: SettlementIntent,
    ) -> Result<flows::TonEffect> {
        let envelope = iroha_sccp_wallet::pure::ton::wallet_v5_envelope(&step.record().submission)?;
        // Until then the wallet may still accept the original, so an absence decides nothing.
        // The history has to reach the state of the book, so that it has the event of every
        // operation that already left the book. Another liteserver may serve it.
        let expired = super::wall_clock_ms() / 1000 >= u64::from(envelope.valid_until);
        let delivered_s = envelope.valid_until.saturating_add(DELIVERY_S);
        let book = expired.then(|| self.unsettled(client, original, (intent.nonce, delivered_s)));
        let proven_lt = book.as_ref().map_or(0, |book| book.last_lt);
        let settlement = self.search_history(step, proven_lt, |page, cursor, known, found| {
            ton_watch::terminal_events(page, &self.minter, cursor, known, |event| {
                if intent.settled_by(&event.event).is_some() {
                    *found = Some(event);
                }
                true
            })
        })?;
        let event = match settlement {
            Some(event) if intent.settled_by(&event.event) == Some(true) => event,
            Some(_) => return Ok(flows::TonEffect::Absent),
            None => return Ok(book.map_or(flows::TonEffect::Absent, |book| book.effect)),
        };
        let reference = iroha_sccp_rpc::builders::SourceEventRefV1::Ton {
            minter: self.minter,
            lt: event.transaction.lt,
            hash: event.transaction.hash,
            message_index: event.message_index,
        };
        let builder = iroha_sccp_rpc::builders::ton::TonBuilder::new(
            *profiles
                .ton_for(self.lite.network().source_chain())
                .ok_or_else(|| eyre!("missing TON profile"))?,
            connect_config(self.lite.network(), &self.config, &self.liteservers)?
                .with_budget(self.lite.budget().clone()),
        );
        let bounded_client = self
            .lite
            .budget()
            .deadline()
            .map(|deadline| client.with_request_deadline(deadline))
            .transpose()?;
        let client = bounded_client.as_ref().unwrap_or(client);
        let (evidence, verified, trust) = super::prove(
            profiles,
            client,
            original,
            self.lite.network(),
            &builder,
            &reference,
        )?;
        require_ton_terminal(&verified.event, self.minter, event.event)?;
        let locator = EventLocator::new(intent.message_id, event.transaction, event.message_index);
        let mut retained = vec![
            trust,
            flows::evidence(flows::TON_EVENT, &locator)?,
            iroha_sccp_wallet::journal::SccpEvidenceItemV1 {
                label: "ton.finalized_effect.proof".to_owned(),
                bytes: evidence.proof.as_bytes().to_vec(),
            },
        ];
        for advance in evidence.backfills {
            retained.push(iroha_sccp_wallet::journal::SccpEvidenceItemV1 {
                label: "ton.finalized_effect.backfill".to_owned(),
                bytes: advance.as_bytes().to_vec(),
            });
        }
        Ok(flows::TonEffect::Applied(retained))
    }
}

impl TonDestination {
    /// Prepare a complete expired/frozen void message without transmitting it.
    pub(super) fn prepare_void(
        &self,
        bundle: Option<&SccpMessageProofBundleV1>,
        nonce: u64,
        frozen: bool,
        network: [u8; 32],
        instance: [u8; 32],
        wallet: &TonWallet,
    ) -> Result<Vec<u8>> {
        let observed = self.observe()?;
        ensure!(
            observed.network == network && observed.instance == instance,
            "void minter identity differs"
        );
        let body = if frozen {
            ensure!(
                !observed.committee.is_live(observed.now_ms),
                "destination is not frozen"
            );
            iroha_sccp_wallet::pure::ton::void_frozen_body(nonce, 1, nonce, wallet.address())?
        } else {
            let bundle = bundle.ok_or_else(|| eyre!("expired void requires the original proof"))?;
            let source = if observed
                .checkpoints
                .contains_key(&bundle.certificate.height)
            {
                CertificateUseV1::Checkpoint
            } else {
                CertificateUseV1::Inline
            };
            let verified = verify_message_bundle(
                bundle,
                &observed.context(self.destination),
                BundlePurposeV1::VoidExpired,
                source,
            )?;
            ensure!(verified.nonce() == nonce, "void proof names another nonce");
            iroha_sccp_wallet::pure::ton::void_expired_body(&verified, nonce, wallet.address())?
        };
        let value = self.quoted_value(
            if frozen {
                "void_frozen_required_value"
            } else {
                "void_required_value"
            },
            &[nonce],
        )?;
        let message = internal_message(&self.minter, value, true, body, None)?;
        wallet.prepare(
            &self.lite,
            &[(message, SEND_MODE_PAY_FEES_SEPARATELY_IGNORE_ERRORS)],
        )
    }
}

impl TonDestination {
    /// Refuse a new source transfer unless the current destination and full handoff horizon verify.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_preflight(
        &self,
        client: &iroha::blocking::Client,
        original: &super::origin::AuthenticatedOrigin,
        revision: &iroha::data_model::sccp::registry::SccpRouteRevisionV1,
        parameters: &iroha::data_model::sccp::params::SccpParametersV1,
        current: u64,
        margin_ms: u64,
    ) -> Result<Vec<iroha_sccp_wallet::journal::SccpEvidenceItemV1>> {
        let observed = self.observe()?;
        let applied = observed.control;
        super::record::preflight(
            client,
            original,
            revision,
            &observed.context(self.destination),
            &applied,
            parameters,
            current,
            margin_ms,
        )
    }
}

/// Borrowed coordinates of the original burn that linked-history evidence must match.
#[derive(Clone, Copy)]
pub struct BurnObservation<'a> {
    pub(super) wallet_code: iroha::data_model::sccp::deployment::SccpTonCodeRefV1,
    pub(super) owner: &'a [u8; 32],
    pub(super) query_id: u64,
    pub(super) recipient: &'a [u8],
    pub(super) amount: u128,
}

impl TonDestination {
    /// Prepare the standard Jetton burn with the mandatory SCCP recipient and unique flow query.
    pub(super) fn prepare_burn(
        &self,
        wallet: &TonWallet,
        wallet_code: iroha::data_model::sccp::deployment::SccpTonCodeRefV1,
        query_id: u64,
        recipient: &[u8],
        amount: u128,
        (network, instance): ([u8; 32], [u8; 32]),
    ) -> Result<Vec<u8>> {
        self.verify_identity(network, instance)?;
        ensure!(
            amount > 0 && amount < (1u128 << 96),
            "TON burn amount is outside the contract bound"
        );
        let jetton = iroha_sccp::v1::ton_cell::wallet_account_id(
            0,
            wallet.address(),
            &self.minter,
            wallet_code,
        )?;
        // The Jetton wallet refuses a larger burn, but only after this wallet has paid for it.
        let holding = run_stack_at(
            &self.lite,
            last_block(&self.lite)?,
            &jetton,
            "get_wallet_data",
            &[],
        )?;
        let balance = jetton_balance(&holding)?;
        ensure!(
            balance >= amount,
            "the TON wallet holds {balance} base units, less than the {amount} to burn"
        );
        let quote = run_method(&self.lite, &jetton, "burn_required_value", &[])?;
        ensure!(quote.len() == 1, "burn quote has extra fields");
        let value = quote_with_margin(ton_coins(int_at(&quote, 0, "burn_required_value")?)?);
        let body =
            iroha_sccp_wallet::pure::ton::burn_body(query_id, amount, wallet.address(), recipient)?;
        let message = internal_message(&jetton, value, true, body, None)?;
        wallet.prepare(
            &self.lite,
            &[(message, SEND_MODE_PAY_FEES_SEPARATELY_IGNORE_ERRORS)],
        )
    }

    /// Reconcile the original burn notification, including its unique flow query and wallet.
    pub(super) fn burn_evidence(
        &self,
        client: &iroha::blocking::Client,
        original: &origin::AuthenticatedOrigin,
        profiles: &iroha_sccp::light_client::profile::SccpChainProfilesV1,
        step: &iroha_sccp_wallet::journal::SccpJournalStep,
        expected: &BurnObservation<'_>,
    ) -> Result<Option<Vec<iroha_sccp_wallet::journal::SccpEvidenceItemV1>>> {
        let BurnObservation {
            wallet_code,
            owner,
            query_id,
            recipient,
            amount,
        } = *expected;
        let jetton =
            iroha_sccp::v1::ton_cell::wallet_account_id(0, owner, &self.minter, wallet_code)?;
        let Some(burn) = self.search_history(step, 0, |page, cursor, known, found| {
            ton_watch::burns(page, &self.minter, cursor, known, |burn| {
                if burn.query_id == query_id
                    && burn.notification_sender == jetton
                    && burn.owner == *owner
                    && burn.amount == amount
                {
                    let mut sender = vec![0; 4];
                    sender.extend_from_slice(owner);
                    if let Ok(payload) = iroha_sccp::v1::payload::SccpTransferPayloadV1::inbound(
                        self.lite.network(),
                        burn.nonce,
                        self.destination.route_revision,
                        amount,
                        sender,
                        recipient.to_vec(),
                    )
                    .and_then(|payload| payload.encode())
                        && iroha_sccp::v1::hashes::payload_hash(&payload) == burn.payload_hash
                    {
                        *found = Some(burn);
                    }
                }
                true
            })
        })?
        else {
            return Ok(None);
        };
        let reference = iroha_sccp_rpc::builders::SourceEventRefV1::Ton {
            minter: self.minter,
            lt: burn.transaction.lt,
            hash: burn.transaction.hash,
            message_index: burn.message_index,
        };
        let builder = iroha_sccp_rpc::builders::ton::TonBuilder::new(
            *profiles
                .ton_for(self.lite.network().source_chain())
                .ok_or_else(|| eyre!("missing TON profile"))?,
            connect_config(self.lite.network(), &self.config, &self.liteservers)?
                .with_budget(self.lite.budget().clone()),
        );
        let bounded_client = self
            .lite
            .budget()
            .deadline()
            .map(|deadline| client.with_request_deadline(deadline))
            .transpose()?;
        let client = bounded_client.as_ref().unwrap_or(client);
        let (evidence, verified, trust) = super::prove(
            profiles,
            client,
            original,
            self.lite.network(),
            &builder,
            &reference,
        )?;
        require_ton_burn(&verified.event, self.minter, &burn)?;
        let locator = EventLocator::new(burn.message_id, burn.transaction, burn.message_index);
        let mut items = vec![
            trust,
            flows::evidence(flows::TON_EVENT, &locator)?,
            iroha_sccp_wallet::journal::SccpEvidenceItemV1 {
                label: "ton.original_burn.proof".to_owned(),
                bytes: evidence.proof.as_bytes().to_vec(),
            },
        ];
        for advance in evidence.backfills {
            items.push(iroha_sccp_wallet::journal::SccpEvidenceItemV1 {
                label: "ton.original_burn.backfill".to_owned(),
                bytes: advance.as_bytes().to_vec(),
            });
        }
        Ok(Some(items))
    }
}

impl TonDestination {
    /// Authenticate destination progress from the exact registered minter's native account.
    pub(super) fn progress_evidence(
        &self,
        client: &BlockingClient,
        original: &origin::AuthenticatedOrigin,
        control: Option<u64>,
        generation: Option<u64>,
    ) -> Result<Option<Vec<iroha_sccp_wallet::journal::SccpEvidenceItemV1>>> {
        super::ton_state::progress(
            client,
            original,
            &self.lite,
            self.minter,
            self.destination.route_revision,
            control,
            generation,
        )
    }

    /// Exact registered basechain minter account selected for this destination.
    pub(super) const fn minter(&self) -> [u8; 32] {
        self.minter
    }
}

#[path = "ton_monitor.rs"]
mod monitor;

/// The contiguous prefix of activated buckets in a `get_sccp_recovery_state` reply.
fn activated_buckets(reply: &[Option<TvmIntV1>]) -> Result<u64> {
    ensure!(reply.len() == 3, "recovery state reply has extra fields");
    int_at(reply, 2, "activated buckets")?
        .to_u64()
        .ok_or_else(|| eyre!("the activated bucket count is not a u64"))
}

fn require_ton_terminal(
    verified: &iroha_sccp::light_client::proof::SccpNormalizedEventV1,
    minter: [u8; 32],
    expected: TerminalEvent,
) -> Result<()> {
    use iroha_sccp::light_client::proof::{SccpNormalizedEventV1 as Event, SccpSourceEmitterV1};
    ensure!(
        *verified.emitter() == SccpSourceEmitterV1::Ton(minter),
        "authenticated TON event names another minter"
    );
    let matches = match (verified, expected) {
        (
            Event::Finalized {
                message_id, nonce, ..
            },
            TerminalEvent::Finalized {
                message_id: expected_id,
                nonce: expected_nonce,
            },
        ) => *message_id == expected_id && *nonce == expected_nonce,
        (
            Event::Void {
                first_nonce,
                count,
                message_id_or_zero,
                ..
            },
            TerminalEvent::Voided {
                message_id,
                first_nonce: expected_nonce,
                count: expected_count,
            },
        ) => {
            *first_nonce == expected_nonce
                && *count == u64::from(expected_count)
                && *message_id_or_zero == message_id
        }
        _ => false,
    };
    ensure!(
        matches,
        "authenticated TON effect differs from original terminal intent"
    );
    Ok(())
}

fn require_ton_burn(
    verified: &iroha_sccp::light_client::proof::SccpNormalizedEventV1,
    minter: [u8; 32],
    expected: &ton_watch::BurnObservation,
) -> Result<()> {
    use iroha_sccp::light_client::proof::{SccpNormalizedEventV1 as Event, SccpSourceEmitterV1};
    let Event::TransferToTaira {
        emitter,
        message_id,
        sender,
        nonce,
        payload_hash,
        ..
    } = verified
    else {
        return Err(eyre!("authenticated TON event is not the original burn"));
    };
    let mut owner = vec![0; 4];
    owner.extend_from_slice(&expected.owner);
    ensure!(
        *emitter == SccpSourceEmitterV1::Ton(minter)
            && *message_id == expected.message_id
            && *nonce == expected.nonce
            && sender.codec == iroha_sccp::v1::constants::CODEC_TON_ACCOUNT36
            && sender.bytes == owner
            && *payload_hash == expected.payload_hash,
        "authenticated TON burn differs from the original query-bound discovery"
    );
    Ok(())
}

#[cfg(test)]
#[path = "ton_binding_tests.rs"]
mod binding_tests;
