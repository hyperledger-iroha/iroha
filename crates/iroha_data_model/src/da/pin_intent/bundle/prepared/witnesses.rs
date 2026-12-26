//! Both authorization witness lists use the same charged key and signature destinations.
use super::*;
use crate::da::ingest::{DaIngestSignatureV1, DaPinScopeSignatureV1};
use iroha_crypto::{
    ChargedPublicKey, ChargedSignature, PreparedPublicKeyDecode, PublicKey, Signature,
};

pub(in super::super) struct WitnessCustody {
    entries: AllocationCharge,
    leaves: ChargedBuffer<(AllocationCharge, AllocationCharge)>,
}
impl WitnessCustody {
    pub(super) fn belongs_to(&self, pool: &AllocationBudget) -> bool {
        self.entries.belongs_to(pool)
            && self.leaves.belongs_to(pool)
            && self
                .leaves
                .as_slice()
                .iter()
                .all(|(k, s)| k.belongs_to(pool) && s.belongs_to(pool))
    }
}
pub(super) trait Witness:
    Sized
    + for<'de> norito::DeserializePayload<'de>
    + norito::SerializePayload
    + for<'a> DecodeRecordFields<WitnessFields<'a>, Values = ((), ())>
{
    fn from_leaves(signer: PublicKey, signature: Signature) -> Self;
    fn leaves(&self) -> (&PublicKey, &Signature);
}
impl Witness for DaIngestSignatureV1 {
    fn leaves(&self) -> (&PublicKey, &Signature) {
        (&self.signer, &self.signature)
    }
    fn from_leaves(signer: PublicKey, signature: Signature) -> Self {
        Self { signer, signature }
    }
}
impl Witness for DaPinScopeSignatureV1 {
    fn leaves(&self) -> (&PublicKey, &Signature) {
        (&self.signer, &self.signature)
    }
    fn from_leaves(signer: PublicKey, signature: Signature) -> Self {
        Self { signer, signature }
    }
}
#[derive(Default)]
struct WitnessRow {
    key: Option<ChargedPublicKey>,
    key_charge: iroha_allocation::PendingBufferCharge,
    pending: Slot<u8>,
    signature: Option<ChargedSignature>,
}
pub(super) struct WitnessFields<'a> {
    row: &'a mut WitnessRow,
    cached: Option<(&'a PublicKey, &'a Signature)>,
    pool: &'a AllocationBudget,
}
impl FieldDestination for WitnessFields<'_> {
    type Error = Error;
}
impl DecodeField<0, PublicKey> for WitnessFields<'_> {
    type Value = ();
    fn decode_field(
        &mut self,
        f: CanonicalField<'_, PublicKey>,
    ) -> Result<(), DecodeIntoError<Error>> {
        f.with_payload(|b| {
            if let Some(original) = self
                .cached
                .map(|(k, _)| k)
                .or_else(|| self.row.key.as_ref().map(ChargedPublicKey::get))
            {
                PreparedPublicKeyDecode::recheck_payload(b, original)?;
            } else {
                self.row.key = Some(
                    PreparedPublicKeyDecode::try_decode_payload_retained(
                        b,
                        self.pool,
                        &mut self.row.key_charge,
                    )
                    .map_err(|e| {
                        destination(match e {
                            iroha_crypto::RetainedPublicKeyDecodeError::Decode(cause) => {
                                cause.into()
                            }
                            iroha_crypto::RetainedPublicKeyDecodeError::Destination => {
                                Error::Invariant("original witness key destination changed")
                            }
                        })
                    })?,
                );
            }
            Ok(())
        })
    }
}
impl DecodeField<1, Signature> for WitnessFields<'_> {
    type Value = ();
    fn decode_field(
        &mut self,
        f: CanonicalField<'_, Signature>,
    ) -> Result<(), DecodeIntoError<Error>> {
        f.with_payload(|b| {
            let source =
                Signature::borrow_canonical_payload(b).map_err(|e| destination(e.into()))?;
            if let Some(s) = self
                .cached
                .map(|(_, s)| s)
                .or_else(|| self.row.signature.as_ref().map(ChargedSignature::get))
            {
                if !source
                    .matches_payload(s.payload())
                    .map_err(|e| destination(e.into()))?
                {
                    return Err(destination(Error::SourceChanged));
                }
            } else {
                let buffer = self
                    .row
                    .pending
                    .ensure(source.len(), self.pool)
                    .map_err(destination)?;
                while buffer.as_slice().len() < source.len() {
                    buffer.push_reserved(0);
                }
                source
                    .fill_into(buffer.as_mut_slice())
                    .map_err(|e| destination(e.into()))?;
                let bytes = self.row.pending.take();
                self.row.signature = Some(
                    ChargedSignature::try_from_preallocated(self.pool, bytes).unwrap_or_else(
                        |_| unreachable!("same original pool, initialized to exact capacity"),
                    ),
                );
            }
            Ok(())
        })
    }
}
pub(super) struct Witnesses<W> {
    spans: RetainedElementSequence,
    plans: Slot<WitnessRow>,
    values: Slot<W>,
    charges: Slot<(AllocationCharge, AllocationCharge)>,
}
impl<W: Witness> Witnesses<W> {
    pub(super) fn new(pool: &AllocationBudget) -> Self {
        Self {
            spans: RetainedElementSequence::new(pool),
            plans: Slot::default(),
            values: Slot::default(),
            charges: Slot::default(),
        }
    }
    pub(super) fn belongs_to(&self, pool: &AllocationBudget) -> bool {
        self.spans.belongs_to(pool)
            && self.plans.belongs_to(pool)
            && self.values.belongs_to(pool)
            && self.charges.belongs_to(pool)
            && self.plans.initialized().iter().all(|row| {
                row.pending.belongs_to(pool)
                    && row.key_charge.belongs_to(pool)
                    && row.key.as_ref().is_none_or(|key| key.belongs_to(pool))
                    && row
                        .signature
                        .as_ref()
                        .is_none_or(|sig| sig.belongs_to(pool))
            })
    }
    pub(super) fn decode(
        &mut self,
        bytes: &[u8],
        pool: &AllocationBudget,
        cached: Option<&[W]>,
    ) -> Result<(), Error> {
        self.spans.prepare(bytes)?;
        let sequence = self.spans.as_prepared(bytes)?;
        if sequence.used() != bytes.len() {
            return Err(norito::Error::LengthMismatch.into());
        }
        let n = sequence.len();
        if cached.is_none() {
            self.values.ensure(n, pool)?;
            self.charges.ensure(n, pool)?;
        }
        let plans = self.plans.ensure(n, pool)?;
        while plans.as_slice().len() < n {
            plans.push_reserved(WitnessRow::default());
        }
        sequence.decode_elements::<W, Error>(|i, f| {
            f.with_payload(|b| {
                let (_, used) = W::decode_fields(
                    b,
                    &mut WitnessFields {
                        row: &mut plans.as_mut_slice()[i],
                        cached: cached.map(|values| values[i].leaves()),
                        pool,
                    },
                )?;
                complete(b, used)?;
                Ok(())
            })
        })?;
        Ok(())
    }
    #[allow(unsafe_code)]
    pub(super) fn finish(&mut self) -> (Vec<W>, WitnessCustody) {
        let mut values = self.values.take();
        let mut leaves = self.charges.take();
        for row in self
            .plans
            .value
            .as_mut()
            .expect("prepared witnesses")
            .as_mut_slice()
        {
            let key = row.key.take().expect("fully decoded witness key");
            let signature = row
                .signature
                .take()
                .expect("fully decoded witness signature");
            // SAFETY: slots for both outputs were allocated before entering this transfer.
            // The enclosing immutable owner destroys all values before its nested ledgers.
            let (key, k) = unsafe { key.into_allocation_parts() };
            let (signature, s) = unsafe { signature.into_allocation_parts() };
            values.push_reserved(W::from_leaves(key, signature));
            leaves.push_reserved((k, s));
        }
        // SAFETY: same private value-before-ledger aggregate as its two leaves.
        let (values, entries) = unsafe { values.into_allocation_parts() };
        (values, WitnessCustody { entries, leaves })
    }
}
