//! Source-bound destinations for the actual pin records and their nested allocations.

use super::{CanonicalParts, DaPinIntent, DaPinIntentBundle, Funded, Storage};
use crate::account::prepared_decode::{AccountDecodeError, ControllerCustody};
use iroha_allocation::{
    AllocationBudget, AllocationCharge, AllocationRefusal, ChargedBuffer, ChargedBufferError,
    ChargedShared, PendingBufferCharge, RetainedBufferError, SharedFromChargeError,
};
use iroha_crypto::{
    BorrowedSignaturePayloadError, Hash, PreparedCryptoDecodeError, PublicKeyDecodeAdmissionError,
};
use norito::core::{
    self as ncore, CanonicalField, DecodeField, DecodeIntoError, DecodeRecordFields,
    FieldDestination, RetainedElementSequence, SequenceSpan,
};
use std::alloc::Layout;

mod record;
mod witnesses;
use record::PinRow;
use witnesses::WitnessCustody;

/// Canonical decoding, allocation or local source-identity failure for pin intents.
#[derive(Debug, thiserror::Error)]
pub enum DaPinIntentCustodyError {
    /// Input or destination belongs to another original allocation pool.
    #[error("pin intents belong to a different allocation pool")]
    ForeignPool,
    /// The original input, field range or advertised flags changed.
    #[error("pin intent source or advertised layout changed")]
    SourceChanged,
    /// An enclosing field did not install its advertised decode flags.
    #[error("pin intent decode requires an advertised layout")]
    MissingLayout,
    /// The original canonical or cumulative decode limit cause.
    #[error(transparent)]
    Decode(#[from] ncore::DecodeAttemptError),
    /// The canonical failure inside the enclosing logical classification.
    #[error(transparent)]
    Codec(#[from] norito::Error),
    /// Intrinsically invalid account-controller geometry.
    #[error(transparent)]
    Controller(#[from] crate::account::MultisigPolicyError),
    /// Intrinsically invalid signature bytes or changed prepared geometry.
    #[error(transparent)]
    Signature(PreparedCryptoDecodeError),
    /// Admission or physical allocation of an original account, key or span array failed.
    #[error(transparent)]
    Buffer(#[from] ChargedBufferError),
    /// The original pool refused an exact layout.
    #[error(transparent)]
    Admission(#[from] AllocationRefusal),
    /// The physical allocator refused the original prepaid immutable control.
    #[error(transparent)]
    Control(#[from] SharedFromChargeError),
    /// Local destination invariants did not hold.
    #[error("pin intent destination: {0}")]
    Invariant(&'static str),
}
use DaPinIntentCustodyError as Error;
impl From<AccountDecodeError> for Error {
    fn from(e: AccountDecodeError) -> Self {
        match e {
            AccountDecodeError::Codec(e) => Self::Codec(e),
            AccountDecodeError::Multisig(e) => Self::Controller(e),
            AccountDecodeError::Allocation(e) => Self::Buffer(e),
            AccountDecodeError::Invariant(e) => Self::Invariant(e),
        }
    }
}
impl From<PublicKeyDecodeAdmissionError> for Error {
    fn from(e: PublicKeyDecodeAdmissionError) -> Self {
        match e {
            PublicKeyDecodeAdmissionError::Codec(e) => Self::Codec(e),
            PublicKeyDecodeAdmissionError::Allocation(e) => Self::Buffer(e),
        }
    }
}
impl From<BorrowedSignaturePayloadError> for Error {
    fn from(e: BorrowedSignaturePayloadError) -> Self {
        match e {
            BorrowedSignaturePayloadError::Decode(PreparedCryptoDecodeError::Codec(e)) => {
                Self::Codec(e)
            }
            BorrowedSignaturePayloadError::Decode(e) => Self::Signature(e),
            BorrowedSignaturePayloadError::LayoutChanged { .. } => Self::SourceChanged,
        }
    }
}
impl From<ncore::RetainedSequenceError> for Error {
    fn from(e: ncore::RetainedSequenceError) -> Self {
        match e {
            ncore::RetainedSequenceError::Admission(ncore::SequenceAdmissionError::Codec(e)) => {
                Self::Codec(e)
            }
            ncore::RetainedSequenceError::Admission(ncore::SequenceAdmissionError::Allocation(
                e,
            )) => Self::Buffer(e),
            ncore::RetainedSequenceError::SourceMismatch => Self::SourceChanged,
            ncore::RetainedSequenceError::Incomplete => Self::Invariant("unfinished sequence"),
        }
    }
}
impl From<DecodeIntoError<Error>> for Error {
    fn from(e: DecodeIntoError<Error>) -> Self {
        match e {
            DecodeIntoError::Codec(e) => Self::Codec(e),
            DecodeIntoError::Destination(e) => e,
        }
    }
}
fn destination(e: Error) -> DecodeIntoError<Error> {
    match e {
        Error::Codec(e) => DecodeIntoError::Codec(e),
        e => DecodeIntoError::Destination(e),
    }
}
fn complete(bytes: &[u8], used: usize) -> Result<(), norito::Error> {
    if used != bytes.len() {
        return Err(norito::Error::LengthMismatch);
    }
    ncore::finish_context_fields(ncore::Archived::<()>::start_of(bytes), used)
}
fn charge(pool: &AllocationBudget, layout: Layout) -> Result<AllocationCharge, Error> {
    Ok(pool
        .try_reserve(layout)?
        .try_split(layout)
        .expect("just reserved exact layout"))
}

// A physical refusal keeps the original charge. A retry never replaces an initialized sibling.
struct Slot<T> {
    charge: PendingBufferCharge,
    value: Option<ChargedBuffer<T>>,
}
impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self {
            charge: PendingBufferCharge::default(),
            value: None,
        }
    }
}
impl<T> Slot<T> {
    fn ensure(
        &mut self,
        count: usize,
        pool: &AllocationBudget,
    ) -> Result<&mut ChargedBuffer<T>, Error> {
        if self.value.is_none() {
            self.value = Some(
                self.charge
                    .allocate(count, pool)
                    .map_err(|cause| match cause {
                        RetainedBufferError::Allocation(error) => Error::Buffer(error),
                        RetainedBufferError::Destination => {
                            Error::Invariant("pending pin buffer changed pool or layout")
                        }
                    })?,
            );
        }
        let value = self.value.as_mut().expect("initialized buffer");
        if value.capacity() != count {
            return Err(Error::SourceChanged);
        }
        Ok(value)
    }
    fn belongs_to(&self, pool: &AllocationBudget) -> bool {
        self.charge.belongs_to(pool) && self.value.as_ref().is_none_or(|b| b.belongs_to(pool))
    }
    fn initialized(&self) -> &[T] {
        self.value.as_ref().map_or(&[], ChargedBuffer::as_slice)
    }
    fn take(&mut self) -> ChargedBuffer<T> {
        self.value.take().expect("fully prepared buffer")
    }
}
pub(super) struct IntentCustody {
    alias: Option<AllocationCharge>,
    scope_alias: Option<AllocationCharge>,
    owner: ControllerCustody,
    scope_owner: ControllerCustody,
    ingest_witnesses: WitnessCustody,
    scope_witnesses: WitnessCustody,
}
impl IntentCustody {
    pub(super) fn belongs_to(&self, pool: &AllocationBudget) -> bool {
        self.alias.as_ref().is_none_or(|a| a.belongs_to(pool))
            && self.scope_alias.as_ref().is_none_or(|a| a.belongs_to(pool))
            && self.owner.belongs_to(pool)
            && self.scope_owner.belongs_to(pool)
            && self.ingest_witnesses.belongs_to(pool)
            && self.scope_witnesses.belongs_to(pool)
    }
}

/// Retains the exact source, original pool and partial child allocations through retries.
pub struct PreparedDaPinIntentBundle {
    address: usize,
    length: usize,
    digest: Hash,
    span: SequenceSpan,
    flags: u8,
    pool: AllocationBudget,
    sequence: RetainedElementSequence,
    rows: Slot<PinRow>,
    intents: Slot<DaPinIntent>,
    owners: Slot<IntentCustody>,
    published: Option<DaPinIntentBundle>,
    version: Option<u16>,
    shell_charge: Option<AllocationCharge>,
}
impl PreparedDaPinIntentBundle {
    /// Bind the selected field to the complete original funded block and advertised flags.
    /// # Errors
    /// Rejects a foreign input, invalid range or missing enclosing layout.
    pub fn from_source(
        input: &ChargedBuffer<u8>,
        span: SequenceSpan,
        pool: &AllocationBudget,
    ) -> Result<Self, Error> {
        if !input.belongs_to(pool) {
            return Err(Error::ForeignPool);
        }
        span.get(input.as_slice())
            .map_err(|_| Error::SourceChanged)?;
        Ok(Self {
            address: input.as_slice().as_ptr().addr(),
            length: input.as_slice().len(),
            digest: Hash::new(input.as_slice()),
            span,
            flags: ncore::effective_decode_flags().ok_or(Error::MissingLayout)?,
            pool: pool.clone(),
            sequence: RetainedElementSequence::new(pool),
            rows: Slot::default(),
            intents: Slot::default(),
            owners: Slot::default(),
            published: None,
            version: None,
            shell_charge: None,
        })
    }
    fn check(&self, input: &ChargedBuffer<u8>) -> Result<(), Error> {
        if !input.belongs_to(&self.pool) {
            return Err(Error::ForeignPool);
        }
        let bytes = input.as_slice();
        if bytes.as_ptr().addr() != self.address
            || bytes.len() != self.length
            || Hash::new(bytes) != self.digest
            || ncore::effective_decode_flags().ok_or(Error::MissingLayout)? != self.flags
        {
            return Err(Error::SourceChanged);
        }
        Ok(())
    }
    /// All destinations are constructed exclusively from this original pool.
    pub fn belongs_to(&self, pool: &AllocationBudget) -> bool {
        self.pool.same_pool(pool)
            && self
                .published
                .as_ref()
                .is_none_or(|owner| owner.admitted_to(pool))
            && self.sequence.belongs_to(pool)
            && self.rows.belongs_to(pool)
            && self.intents.belongs_to(pool)
            && self.owners.belongs_to(pool)
            && self
                .rows
                .initialized()
                .iter()
                .all(|row| row.belongs_to(pool))
            && self
                .shell_charge
                .as_ref()
                .is_none_or(|charge| charge.belongs_to(pool))
    }
    /// Decode all records with their original charges, retaining partial rows on refusal.
    /// # Errors
    /// Returns the original canonical, resource or allocation error.
    pub fn prepare(&mut self, input: &ChargedBuffer<u8>) -> Result<(), Error> {
        self.check(input)?;
        // A retry may install narrower Norito limits. Replay every field in the
        // active scope while retaining all physical backing from the original walk.
        self.version = None;
        let bytes = self
            .span
            .get(input.as_slice())
            .map_err(|_| Error::SourceChanged)?;
        let version = ncore::classify_decode_attempt(|| {
            match DaPinIntentBundle::decode_fields(bytes, self) {
                // The generated record walk finalizes its payload context before returning.
                Ok(((version, ()), used)) if used == bytes.len() => Ok(Ok(version)),
                Ok(_) => Err(norito::Error::LengthMismatch),
                Err(DecodeIntoError::Codec(e)) => Err(e),
                Err(DecodeIntoError::Destination(e)) => Ok(Err(e)),
            }
        })??;
        self.version = Some(version);
        Ok(())
    }
    /// Publish the original immutable graph after securing its final shared control.
    /// # Errors
    /// Returns this same destination on every refusal, including physical control allocation.
    #[expect(
        clippy::result_large_err,
        reason = "retry preserves the original destination"
    )]
    pub fn finish(mut self, input: &ChargedBuffer<u8>) -> Result<DaPinIntentBundle, (Self, Error)> {
        match self.publish(input) {
            Ok(owner) => Ok(owner.clone()),
            Err(error) => Err((self, error)),
        }
    }
    pub(crate) fn published(&self) -> Option<&DaPinIntentBundle> {
        self.published.as_ref()
    }
    pub(crate) fn publish(
        &mut self,
        input: &ChargedBuffer<u8>,
    ) -> Result<&DaPinIntentBundle, Error> {
        self.check(input)?;
        let version = self.version.ok_or(Error::Invariant("unfinished bundle"))?;
        if self.published.is_none() {
            self.published = Some(self.transfer(version)?);
        }
        Ok(self.published.as_ref().expect("published immutable bundle"))
    }
    #[allow(unsafe_code)]
    fn transfer(&mut self, version: u16) -> Result<DaPinIntentBundle, Error> {
        let original = match self.shell_charge.take() {
            Some(c) => c,
            None => charge(&self.pool, ChargedShared::<Funded>::allocation_layout())?,
        };
        let shell = match ChargedShared::<Funded>::reserve_from_charge(original) {
            Ok(shell) => shell,
            Err((c, e)) => {
                self.shell_charge = Some(c);
                return Err(e.into());
            }
        };
        let mut intents = self.intents.take();
        let mut owners = self.owners.take();
        for row in self
            .rows
            .value
            .as_mut()
            .expect("prepared rows")
            .as_mut_slice()
        {
            let (value, owner) = row.finish();
            intents.push_reserved(value);
            owners.push_reserved(owner);
        }
        // SAFETY: this private immutable aggregate drops every intent and its children before
        // returning the array charge and per-intent ledgers. Neither array can be extracted.
        let (intents, entries_charge) = unsafe { intents.into_allocation_parts() };
        Ok(DaPinIntentBundle {
            storage: Storage::Admitted(shell.initialize(Funded {
                parts: CanonicalParts { version, intents },
                entries_charge,
                owners,
            })),
        })
    }
}
impl FieldDestination for PreparedDaPinIntentBundle {
    type Error = Error;
}
impl DecodeField<0, u16> for PreparedDaPinIntentBundle {
    type Value = u16;
    fn decode_field(&mut self, f: CanonicalField<'_, u16>) -> Result<u16, DecodeIntoError<Error>> {
        f.decode_owned().map_err(DecodeIntoError::Codec)
    }
}
impl DecodeField<1, Vec<DaPinIntent>> for PreparedDaPinIntentBundle {
    type Value = ();
    fn decode_field(
        &mut self,
        f: CanonicalField<'_, Vec<DaPinIntent>>,
    ) -> Result<(), DecodeIntoError<Error>> {
        f.with_payload(|bytes| {
            self.sequence
                .prepare(bytes)
                .map_err(|e| destination(e.into()))?;
            let sequence = self
                .sequence
                .as_prepared(bytes)
                .map_err(|e| destination(e.into()))?;
            complete(bytes, sequence.used())?;
            let n = sequence.len();
            let cached = self.published.as_ref().map(DaPinIntentBundle::intents);
            if cached.is_none() {
                self.intents.ensure(n, &self.pool).map_err(destination)?;
                self.owners.ensure(n, &self.pool).map_err(destination)?;
            }
            let rows = self.rows.ensure(n, &self.pool).map_err(destination)?;
            while rows.as_slice().len() < n {
                rows.push_reserved(PinRow::new(&self.pool));
            }
            sequence.decode_elements::<DaPinIntent, Error>(|i, entry| {
                entry.with_payload(|b| {
                    rows.as_mut_slice()[i]
                        .decode(b, &self.pool, cached.map(|rows| &rows[i]))
                        .map_err(destination)
                })
            })
        })
    }
}

#[cfg(test)]
mod tests;
