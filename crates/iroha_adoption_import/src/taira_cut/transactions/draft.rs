//! The two transactions of the cut before the owner signs them.
//!
//! The program `taira-cut-transactions` uses these functions. Nothing here reads a file or a
//! private key. The owner signs the 32 bytes of [`Draft::messages`] with a tool of his own, and
//! [`Draft::join`] puts the pair and the two signatures together.
//!
//! Both transactions say the same, except for the block in the text of their log entry. So
//! [`Draft::read`] makes the pair again from the first payload and compares every byte. A pair
//! that says anything else, however small, is refused.
//!
//! The network is a constant. A pair for another network cannot be made here.
//!
//! [`Draft::messages`]: crate::taira_cut::transactions::draft::Draft::messages
//! [`Draft::join`]: crate::taira_cut::transactions::draft::Draft::join
//! [`Draft::read`]: crate::taira_cut::transactions::draft::Draft::read

use std::time::Duration;

use iroha_crypto::{Algorithm, Hash, HashOf, PublicKey, Signature};
use iroha_data_model::{
    Level, NetworkId,
    account::AccountId,
    asset::AssetDefinitionId,
    isi::Log,
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
    transaction::{
        FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder, TransactionDomain,
        TransactionPayload,
    },
};
use iroha_primitives::numeric::Quantity;

use super::{
    super::{ADDRESS_PREFIX, CutError, refuse, release::object_id, text::field},
    Checked, Position, WIRE_LIMIT, address, check, entry, terms, text,
};
use crate::{predecessor::predecessor_i105, retired_ed25519_id};

/// The State of the original network allows 86,400,000 milliseconds.
const LONGEST_HOURS: u64 = 24;
const HOUR_MS: u64 = 3_600_000;
const ED25519_SIGNATURE: usize = 64;
const OTHER_KEY: &str = "the public key does not belong to the account of the pair";

/// What the owner chooses. It is the same for both transactions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    /// Release commit, 40 lowercase hexadecimal digits.
    pub commit: String,
    /// Public key of the account that signs and pays.
    pub key: PublicKey,
    /// Asset of the fee.
    pub asset: AssetDefinitionId,
    /// Most that each transaction may cost.
    pub most: Quantity,
    /// Lifetime from the creation, 1 to 24 hours.
    pub hours: u64,
}

/// Both transactions for one order, without signatures.
#[derive(Clone, Debug)]
pub struct Draft {
    order: Order,
    /// The 32 bytes of an Ed25519 public key.
    raw_key: [u8; 32],
    pair: [TransactionBuilder; 2],
}

impl Draft {
    /// Make the pair. `created_ms` is the creation time of both in Unix milliseconds.
    ///
    /// # Errors
    /// Refuses a commit of another form, a key of another algorithm, a fee limit of zero and a
    /// lifetime that the network does not accept.
    pub fn new(order: Order, created_ms: u64) -> Result<Self, CutError> {
        if !object_id(&order.commit) {
            return refuse("the release commit is not 40 lowercase hexadecimal digits");
        }
        let (algorithm, key) = order.key.to_bytes();
        let raw_key: Result<[u8; 32], _> = key.try_into();
        let (Algorithm::Ed25519, Ok(raw_key)) = (algorithm, raw_key) else {
            return refuse("the public key is not an Ed25519 key");
        };
        if order.most.is_zero() {
            return refuse("the fee limit is zero");
        }
        if !(1..=LONGEST_HOURS).contains(&order.hours) {
            return refuse("the lifetime is not 1 to 24 hours");
        }
        let life_ms = order.hours * HOUR_MS;
        if created_ms.checked_add(life_ms).is_none() {
            return refuse("the creation time cannot be used");
        }
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::prehashed(TAIRA_NETWORK_ID_V1),
        ));
        let pair = [Position::First, Position::Second].map(|position| {
            let limit = FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                order.asset.clone(),
                order.most.clone(),
            );
            let mut builder = TransactionBuilder::new(
                network,
                AccountId::new(order.key.clone()),
                FeePaymentIntent::authority(vec![limit], None),
            );
            builder.set_creation_time(Duration::from_millis(created_ms));
            builder.set_ttl(Duration::from_millis(life_ms));
            builder.with_instructions([Log::new(Level::INFO, text(position, &order.commit))])
        });
        Ok(Self {
            order,
            raw_key,
            pair,
        })
    }

    /// Read the pair back from the exact payloads and messages, for the account of `key`.
    ///
    /// # Errors
    /// Refuses the key of another account, and every payload or message that [`Self::new`]
    /// would not make.
    pub fn read(
        payloads: [&[u8]; 2],
        messages: [&[u8]; 2],
        key: PublicKey,
    ) -> Result<Self, CutError> {
        if payloads.iter().any(|payload| payload.len() > WIRE_LIMIT) {
            return refuse("a payload is too long");
        }
        let first = TransactionBuilder::decode_payload(payloads[0])
            .map_err(|_| CutError::Refused("the first payload is not one canonical payload"))?;
        let first = first.payload();
        if first.authority != AccountId::new(key.clone()) {
            return refuse(OTHER_KEY);
        }
        let [limit] = first.fee_payment.charge_limits() else {
            return refuse("the first payload has no single fee limit");
        };
        let said = &entry(&first.instructions)?.msg;
        let order = Order {
            commit: said.rsplit(' ').next().unwrap_or_default().to_owned(),
            key,
            asset: limit.asset_definition_id().clone(),
            most: limit.max_amount().clone(),
            hours: first.time_to_live_ms.map_or(0, |life| life.get() / HOUR_MS),
        };
        let draft = Self::new(order, first.creation_time_ms)?;
        if draft.payloads() != payloads {
            return refuse("the payloads are not a pair that this program makes");
        }
        if draft.messages() != messages {
            return refuse("a message does not belong to its payload");
        }
        Ok(draft)
    }

    /// The exact canonical payloads, for A+1 and A+2.
    #[must_use]
    pub fn payloads(&self) -> [Vec<u8>; 2] {
        self.pair.each_ref().map(TransactionBuilder::encode_payload)
    }

    /// The bytes that the key signs, for A+1 and A+2.
    #[must_use]
    pub fn messages(&self) -> [[u8; 32]; 2] {
        self.pair
            .each_ref()
            .map(TransactionBuilder::payload_hash_bytes)
    }

    /// Everything that the owner signs with the two messages.
    ///
    /// # Errors
    /// Refuses a pair with another content than one log entry each.
    pub fn lines(&self) -> Result<Vec<String>, CutError> {
        let old = predecessor_i105(&retired_ed25519_id(&self.raw_key), ADDRESS_PREFIX);
        let mut lines = vec![
            "Two unsigned transactions, for the first two new blocks".to_owned(),
            field("public key", &self.order.key),
            field("old address", old),
            field("release commit", &self.order.commit),
        ];
        for (position, builder) in [Position::First, Position::Second].iter().zip(&self.pair) {
            lines.push(String::new());
            lines.extend(shown(*position, builder)?);
        }
        Ok(lines)
    }

    /// Join the pair with its two signatures, in their order. Returns the exact wires and what
    /// the validators will read about them.
    ///
    /// # Errors
    /// Refuses a signature of another length, and everything that [`check`] refuses, for
    /// example a signature of another key or over the other message.
    pub fn join(self, signatures: [&[u8]; 2]) -> Result<([Vec<u8>; 2], [Checked; 2]), CutError> {
        let [first, second] = self.pair;
        let wires = [
            signed(first, signatures[0], &self.order.key)?,
            signed(second, signatures[1], &self.order.key)?,
        ];
        let checked = check([&wires[0], &wires[1]], &self.order.commit)?;
        Ok((wires, checked))
    }
}

/// Every field of one payload, and the message that stands for it.
fn shown(position: Position, builder: &TransactionBuilder) -> Result<Vec<String>, CutError> {
    // A new field of the payload does not compile until somebody shows it here.
    let TransactionPayload {
        domain,
        authority,
        creation_time_ms,
        instructions,
        time_to_live_ms,
        nonce,
        fee_payment,
        metadata,
        attachments,
    } = builder.payload();
    let TransactionDomain::Network(network) = domain else {
        return refuse("a transaction of the cut names no network");
    };
    let log = entry(instructions)?;
    let life_ms: u64 = time_to_live_ms.map_or(0, Into::into);
    let mut lines = vec![
        format!("Transaction for {}", position.block()),
        field("  network", network),
        field("  account", address(authority)),
        field(
            "  only instruction",
            format!("log entry, level {}", log.level),
        ),
        field("  text", format!("{:?}", log.msg)),
    ];
    lines.extend(terms(
        fee_payment,
        nonce.map(Into::into),
        *creation_time_ms,
        creation_time_ms.saturating_add(life_ms),
    ));
    lines.extend([
        field("  metadata entries", metadata.iter().len()),
        field(
            "  attachments",
            if attachments.is_some() { "yes" } else { "none" },
        ),
        field(
            "  message to sign",
            hex::encode(builder.payload_hash_bytes()),
        ),
    ]);
    Ok(lines)
}

fn signed(
    builder: TransactionBuilder,
    signature: &[u8],
    key: &PublicKey,
) -> Result<Vec<u8>, CutError> {
    if signature.len() != ED25519_SIGNATURE {
        return refuse("a signature has not exactly 64 bytes");
    }
    let signature = Signature::try_from_bytes(signature)
        .map_err(|_| CutError::Refused("a signature holds only zeros"))?;
    builder
        .try_build_with_signature(signature, key)
        .map_err(|_| CutError::Refused(OTHER_KEY))?
        .encode_wire_v1()
        .map_err(|_| CutError::Refused("a transaction of the cut cannot be written"))
}

#[cfg(test)]
mod tests;
