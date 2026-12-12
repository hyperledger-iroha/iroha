//! Private Kaigi media membership from certified, exact Global State rows.
//!
//! The application supplies the latest independently verified block and a trusted
//! selected schema. Each read authenticates that cut only. Track current finality
//! externally and revoke all sessions on loss of fresh evidence, including any
//! failed or cancelled refresh. A signed request alone does not authenticate State.
//!
//! The reader needs existing State read grants for the entire domain and every
//! live owner's account. It accepts only registered original single-key owners.
//! The reverse rekey index is derived, so point proofs cannot establish full
//! successor lineage. Transparent rooms lack a retained participation counter.

use std::sync::Arc;

use super::{KaigiMediaError, KaigiMediaRoster, KaigiMediaView};
use crate::client::AccountClient;
use iroha_crypto::Hash;
use iroha_data_model::{
    HasMetadata, Identifiable,
    account::{AccountId, AccountValue},
    domain::Domain,
    kaigi::{
        KAIGI_MAX_NULLIFIER_LOG_ENTRIES_V1, KAIGI_MAX_USAGE_COMMITMENTS_V1,
        KAIGI_RECORD_MAX_JSON_BYTES_V1, KaigiId, KaigiPrivacyMode, KaigiRecord, KaigiStatus,
        kaigi_metadata_key,
    },
    sumeragi_finality::{
        MAX_STATE_PROOF_KEY_BYTES_V1, MAX_STATE_PROOF_ROWS_V1, SelectedStateSchemaV1,
        VerifiedSumeragiBlock, keyed_schema::TableDescriptor, keyed_state::StateKeyV1,
    },
};
use iroha_model_base::domain::DomainId;
use norito::{NoritoSchema, codec::Encode};

const DOMAINS: &str = "world.domains";
const ACCOUNTS: &str = "world.accounts";

/// Why a certified membership snapshot is unavailable.
#[derive(Debug, thiserror::Error)]
pub enum CertifiedRosterError {
    /// The exact signed row request failed, including a permission or current-tip refusal.
    #[error("Kaigi State read failed")]
    Read(#[source] Box<crate::Error>),
    /// The certified block belongs to another scope, network or chain.
    #[error("Kaigi finality scope mismatch")]
    Scope,
    /// The block regressed in time or height, or conflicted at the same height.
    #[error("stale or conflicting Kaigi finality")]
    Stale,
    /// The selected tables do not have the required canonical storage layouts.
    #[error("unsupported Kaigi State schema")]
    Schema,
    /// A row did not verify against the exact requested position and certified root.
    #[error("invalid Kaigi State proof")]
    Proof(#[from] iroha_data_model::sumeragi_finality::FinalityError),
    /// The domain or call was missing, malformed, or bound to a different identifier.
    #[error("invalid Kaigi call record")]
    Record,
    /// There is no complete current proof for an original media signer.
    #[error("Kaigi requires a registered original signer for every live seat")]
    Signer,
    /// No successful refresh is available.
    #[error("Kaigi membership requires a fresh certified read")]
    Unavailable,
    /// The authenticated record is inactive or unsuitable for this media session.
    #[error(transparent)]
    Media(#[from] KaigiMediaError),
}

type Result<T> = std::result::Result<T, CertifiedRosterError>;

struct Cut {
    height: u64,
    context: Hash,
    ledger_ms: u64,
}

/// A private-room reader bound to one account client, network and call.
///
/// Use a single reader per local endpoint and call. Offers and sessions are
/// bound to that reader. A failed or cancelled read, a different reader or a
/// change of membership requires new handshakes even if the signers later match.
/// Restore the trusted finality checkpoint independently after process restart.
pub struct CertifiedKaigiMediaRoster {
    client: AccountClient,
    call: KaigiId,
    latest: Option<Cut>,
    roster: Option<KaigiMediaRoster>,
}

impl CertifiedKaigiMediaRoster {
    /// Bind the reader to the client's network and chain without performing I/O.
    #[must_use]
    pub fn new(client: &AccountClient, call: KaigiId) -> Self {
        Self {
            client: client.clone(),
            call,
            latest: None,
            roster: None,
        }
    }

    /// Authenticate the call and all live signing accounts at one certified cut.
    ///
    /// Supply an independently authenticated current Global block and the pinned
    /// keyed State schema for that block. Torii must serve every batch at this
    /// height. On a tip change, refresh against the new verified block.
    ///
    /// # Errors
    /// Invalidates the previous view before reading. Fails on rollback, scope,
    /// schema or proof mismatch, unavailable rows, unresolved signers, transparent
    /// calls, invalid membership, or a call outside its active interval.
    pub async fn refresh(
        &mut self,
        block: &VerifiedSumeragiBlock,
        schema: &SelectedStateSchemaV1,
    ) -> Result<KaigiMediaView<'_>> {
        // Take the previous binding before the first await. Only a completely
        // verified, unchanged roster can carry it forward. Dropping the future
        // mid-read leaves no view or binding in the reader.
        let previous = self.roster.take().map(|r| (r.digest, r.continuity));
        let network = *self.client.network_id();
        block
            .verify_global_scope(network, self.client.chain_id().as_str())
            .map_err(|_| CertifiedRosterError::Scope)?;
        let cut = Cut {
            height: block.height(),
            context: block.context_id(),
            ledger_ms: block.header().creation_time_ms,
        };
        if self.latest.as_ref().is_some_and(|prior| {
            cut.height < prior.height
                || cut.ledger_ms < prior.ledger_ms
                || (cut.height == prior.height && cut.context != prior.context)
        }) {
            return Err(CertifiedRosterError::Stale);
        }
        // Finality advances even if a later row read fails or gets cancelled.
        let ledger_ms = cut.ledger_ms;
        self.latest = Some(cut);
        check_table::<DomainId, Domain>(schema, DOMAINS)?;
        check_table::<AccountId, AccountValue>(schema, ACCOUNTS)?;

        let domain_key = StateKeyV1 {
            table: DOMAINS.into(),
            key: self.call.domain_id.encode(),
        };
        let keys = [domain_key];
        let domain = self
            .client
            .state_rows(block.height(), &keys)
            .await
            .map_err(|error| CertifiedRosterError::Read(Box::new(error)))?;
        domain.verify(block, schema, &keys)?;
        let record = decode_call(
            &self.call,
            domain.rows[0]
                .value
                .as_deref()
                .ok_or(CertifiedRosterError::Record)?,
            ledger_ms,
        )?;
        drop(domain);

        // Build the exact selection in the same traversal that validates the
        // roster. Keep the candidate private until every signer is proven live.
        let mut accounts = Vec::new();
        let mut candidate = KaigiMediaRoster::from_private_record(network, &record, |owner| {
            accounts.push(StateKeyV1 {
                table: ACCOUNTS.into(),
                key: owner.encode(),
            });
            Some(owner.clone())
        })?;
        accounts.sort_unstable();
        let mut remaining = accounts.as_slice();
        while !remaining.is_empty() {
            let (keys, rest) = remaining.split_at(batch_len(remaining)?);
            let rows = self
                .client
                .state_rows(block.height(), keys)
                .await
                .map_err(|error| CertifiedRosterError::Read(Box::new(error)))?;
            rows.verify(block, schema, keys)?;
            for row in rows.rows {
                let bytes = row.value.as_deref().ok_or(CertifiedRosterError::Signer)?;
                // AccountValue omits the controller. Its exact table key above
                // is the canonical account identity, including the public key.
                norito::codec::decode_adaptive::<AccountValue>(bytes)
                    .map_err(|_| CertifiedRosterError::Signer)?;
            }
            remaining = rest;
        }
        candidate.continuity = match previous {
            Some((digest, token)) if digest == candidate.digest => token,
            _ => Some(Arc::new(())),
        };
        self.roster = Some(candidate);
        self.view()
    }

    /// Borrow a view at the authenticated block time, without overriding the clock.
    ///
    /// # Errors
    /// Fails before the first successful refresh or after a failed refresh.
    pub fn view(&self) -> Result<KaigiMediaView<'_>> {
        match (&self.roster, &self.latest) {
            (Some(roster), Some(cut)) => Ok(roster.at(cut.ledger_ms)),
            _ => Err(CertifiedRosterError::Unavailable),
        }
    }
}

fn codec<T: NoritoSchema>() -> String {
    format!(
        "norito:{}@{}.{}.{}",
        norito::schema::identity::nominal_name::<T>(),
        norito::core::VERSION_MAJOR,
        norito::core::VERSION_MINOR,
        norito::core::default_encode_flags(),
    )
}

fn check_table<K: NoritoSchema, V: NoritoSchema>(
    schema: &SelectedStateSchemaV1,
    table: &'static str,
) -> Result<()> {
    let expected = TableDescriptor::table(table, codec::<K>(), codec::<V>());
    if schema
        .table(table)
        .is_none_or(|(_, actual)| actual != &expected)
    {
        return Err(CertifiedRosterError::Schema);
    }
    Ok(())
}

fn decode_call(id: &KaigiId, bytes: &[u8], ledger_ms: u64) -> Result<KaigiRecord> {
    let domain: Domain =
        norito::codec::decode_adaptive(bytes).map_err(|_| CertifiedRosterError::Record)?;
    if domain.id() != &id.domain_id {
        return Err(CertifiedRosterError::Record);
    }
    let key = kaigi_metadata_key(&id.call_name).map_err(|_| CertifiedRosterError::Record)?;
    let raw = domain
        .metadata()
        .get(&key)
        .ok_or(CertifiedRosterError::Record)?;
    if raw.as_ref().len() > KAIGI_RECORD_MAX_JSON_BYTES_V1 {
        return Err(CertifiedRosterError::Record);
    }
    let call: KaigiRecord = raw
        .try_into_any_norito()
        .map_err(|_| CertifiedRosterError::Record)?;
    if &call.id != id || call.privacy_mode != KaigiPrivacyMode::ZkRosterV1 {
        return Err(CertifiedRosterError::Record);
    }
    if call.status != KaigiStatus::Active
        || call.ended_at_ms.is_some()
        || !(call.created_at_ms..call.expires_at_ms()).contains(&ledger_ms)
    {
        return Err(KaigiMediaError::Inactive.into());
    }
    // A live private call must retain the host-create nullifier and reserve
    // room for every outstanding leave and the host end. The same snapshot
    // supplies the starting meter for peer usage acknowledgements.
    if call.nullifier_log.is_empty()
        || call
            .nullifier_log
            .len()
            .saturating_add(call.roster_commitments.len())
            >= KAIGI_MAX_NULLIFIER_LOG_ENTRIES_V1
        || call.usage_commitments.len() > KAIGI_MAX_USAGE_COMMITMENTS_V1
        || usize::try_from(call.segments_recorded).ok() != Some(call.usage_commitments.len())
        || call.total_duration_ms > ledger_ms - call.created_at_ms
        || call.cumulative_usage_gas(call.total_duration_ms) != Some(call.total_billed_gas)
    {
        return Err(CertifiedRosterError::Record);
    }
    Ok(call)
}

// The signed POST has a 64 KiB body bound in addition to its row count.
// Allow 64 bytes per fixed world.accounts selector plus the hex-encoded key.
fn batch_len(remaining: &[StateKeyV1]) -> Result<usize> {
    let mut size = 16;
    let mut count = 0;
    for row in remaining.iter().take(MAX_STATE_PROOF_ROWS_V1) {
        if row.key.len() > MAX_STATE_PROOF_KEY_BYTES_V1 {
            return Err(CertifiedRosterError::Signer);
        }
        size += 64 + 2 * row.key.len();
        if size > 64 * 1024 {
            break;
        }
        count += 1;
    }
    if count == 0 {
        return Err(CertifiedRosterError::Signer);
    }
    Ok(count)
}

#[cfg(test)]
mod tests;
