//! Column layout and witness loaders shared by every native stage circuit.
//!
//! The assignment order here is part of each family's compiled source: changing
//! it changes every installed verifying key.

use ff::{Field, PrimeField};
use iroha_pasta::{Ep, Eq, Fp, Fq};
use iroha_plonk::{
    VerifyingKey,
    cs::{Column, ConstraintSystem, Instance, InstanceType},
    frontend::{Error, Layouter, Region, Value},
    transcript::{TranscriptRepr, generator_coordinates},
};
use iroha_plonk_gadgets::{
    UintChip, Word,
    bytes::{
        element::{LeElement, le_message_segments},
        tape::{ByteRun, BytesChip, BytesConfig, SegmentSpec},
        variable::ActiveBytes,
    },
    imt::{DEPTH, LeafCells, OpeningCells, PathCells},
    statement::{STATEMENT_FIELDS, foreign_limbs},
};
use iroha_plonk_recursion::{
    AccumulatorT, FoldInput, K,
    accumulation_circuit::FoldInputCells,
    codec::ScalarCells,
    obligation::ledger::Variant,
    verifier::{VerifierChip, VerifierConfig, VerifierKeyCells},
};

use crate::{
    a_relation::{LineagePublicCells, ProofMessageCells, VestaClaimCells},
    admin_sigma::StateWitness,
    operation_relation::{
        incoming_statement::IncomingStatementCells,
        map_effects::{InsertCells, RemoveCells},
        state::StateCells,
        statement::StatementCells,
    },
    tree::{IndexedInsert, IndexedLeaf, IndexedRemove},
};

/// Rows of the single public column of every stage proof.
const PUBLIC_ROWS: usize = 69;

/// Source `k` of a complete claim, with one challenge per round.
const FULL_K: u32 = 16;
const _: () = assert!(FULL_K as usize == K);

/// Fixed serialized-foreign verifier, byte tape and public columns of one stage.
#[derive(Clone, Debug)]
pub struct StageConfig {
    verifier: VerifierConfig<Ep>,
    bytes: BytesConfig,
    public: Column<Instance>,
}

impl StageConfig {
    pub(super) fn configure(meta: &mut ConstraintSystem<Fp>, range_buses: usize) -> Self {
        let verifier = VerifierConfig::configure_serialized_foreign_tagged(meta, range_buses)
            .expect("every native stage uses a supported range-bus profile");
        let a = meta.advice_column();
        let b = meta.advice_column();
        let bytes = BytesConfig::configure(meta, a, b);
        let public = meta.instance_column(PUBLIC_ROWS);
        meta.enable_equality(public);
        Self {
            verifier,
            bytes,
            public,
        }
    }

    /// Construct both chips and load their fixed tables.
    pub(super) fn chips(
        &self,
        layouter: &mut impl Layouter<Fp>,
    ) -> Result<(VerifierChip<Ep>, BytesChip<Fp>), Error> {
        let chip = VerifierChip::new(self.verifier.clone());
        let bytes = BytesChip::new(self.bytes);
        chip.load_tables(layouter)?;
        bytes.load_table(layouter)?;
        Ok((chip, bytes))
    }

    /// Bind the complete stage frame to the public column.
    pub(super) fn expose(
        &self,
        layouter: &mut impl Layouter<Fp>,
        frame: &[Word<Fp>],
    ) -> Result<(), Error> {
        if frame.len() != PUBLIC_ROWS {
            return Err(Error::Synthesis);
        }
        for (row, word) in frame.iter().enumerate() {
            layouter.constrain_instance(word.cell(), self.public, row)?;
        }
        Ok(())
    }
}

/// Assigns native witnesses, or unknown values when reconstructing a fixed source.
#[derive(Clone, Copy)]
pub(super) struct Cells {
    pub(super) known: bool,
}

impl Cells {
    pub(super) fn value<T>(self, value: T) -> Value<T> {
        if self.known {
            Value::known(value)
        } else {
            Value::unknown()
        }
    }

    pub(super) fn bytes(self, source: &[u8]) -> Vec<Value<u8>> {
        source.iter().map(|byte| self.value(*byte)).collect()
    }

    pub(super) fn words<const N: usize>(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        values: &[Fp; N],
    ) -> Result<[Word<Fp>; N], Error> {
        self.glue_words(&mut chip.uint(), region, values)
    }

    fn glue_words<const N: usize>(
        self,
        uint: &mut UintChip<'_, Fp>,
        region: &mut Region<'_, Fp>,
        values: &[Fp; N],
    ) -> Result<[Word<Fp>; N], Error> {
        uint.glue()
            .witnesses(region, &values.map(|v| self.value(v)))?
            .try_into()
            .map_err(|_| Error::Synthesis)
    }

    pub(super) fn scalar(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        value: Fq,
    ) -> Result<ScalarCells<Ep>, Error> {
        let [low, high] = foreign_limbs(&value);
        let low = chip.uint().assign::<128>(region, self.value(low))?;
        let high = chip.uint().assign::<127>(region, self.value(high))?;
        ScalarCells::from_limbs(&mut chip.uint(), region, &low, &high)
    }

    /// Assign a hard Q input by its declared type. A bounded column has an injective
    /// native `Fp` representation, and keeping that checked certificate spares the
    /// downstream context and type checks. No foreign scalar is reduced modulo `p`.
    pub(super) fn declared_instance(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        value: Fq,
        ty: InstanceType,
    ) -> Result<ScalarCells<Ep>, Error> {
        if !matches!(ty, InstanceType::Bounded | InstanceType::Bits(0..=253)) {
            return self.scalar(chip, region, value);
        }
        let native = Option::<Fp>::from(Fp::from_repr(value.to_repr())).ok_or(Error::Synthesis)?;
        let word = chip.uint().glue().witness(region, self.value(native))?;
        ScalarCells::from_native_word(&mut chip.uint(), region, &word)
    }

    /// Assign every declared instance column of one Q proof.
    pub(super) fn instances(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        columns: &[Vec<Fq>],
    ) -> Result<Vec<Vec<ScalarCells<Ep>>>, Error> {
        columns
            .iter()
            .map(|column| {
                column
                    .iter()
                    .map(|value| self.scalar(chip, region, *value))
                    .collect()
            })
            .collect()
    }

    /// Assign a normalized Pallas claim. A source specimen has no claim, only the
    /// fixed full k16 shape.
    pub(super) fn pallas(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        claim: Option<&FoldInput<Ep>>,
    ) -> Result<FoldInputCells<Ep>, Error> {
        let cells = self.present(claim);
        let generator = claim.map_or_else(Ep::default, |claim| Ep::from(*claim.g()));
        let generator = chip.witness_generator(region, cells.value(generator))?;
        let challenges = claim.map_or([Fq::ZERO; K], |claim| *claim.challenges());
        let challenges = cells.scalars(chip, region, challenges)?;
        let source_k = claim.map_or(FULL_K, FoldInput::source_k);
        FoldInputCells::from_normalized(chip, region, source_k, generator, challenges)
    }

    /// Assign a complete Vesta claim. A source specimen has no claim.
    pub(super) fn vesta(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        claim: Option<&AccumulatorT<Eq>>,
    ) -> Result<VestaClaimCells, Error> {
        let cells = self.present(claim);
        let (x, y) = claim.map_or((Fq::ZERO, Fq::ZERO), |claim| {
            generator_coordinates::<Eq>(claim.g())
        });
        let coordinates = cells.scalars(chip, region, [x, y])?;
        let challenges = claim.map_or([Fp::ZERO; K], |claim| *claim.challenges());
        let challenges = cells.words(chip, region, &challenges)?;
        VestaClaimCells::constrain(chip, region, FULL_K, coordinates, challenges)
    }

    /// An absent claim stays unknown, whatever this circuit's own witnesses are.
    fn present<T>(self, claim: Option<&T>) -> Self {
        Self {
            known: self.known && claim.is_some(),
        }
    }

    fn scalars<const N: usize>(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        values: [Fq; N],
    ) -> Result<[ScalarCells<Ep>; N], Error> {
        values
            .into_iter()
            .map(|value| self.scalar(chip, region, value))
            .collect::<Result<Vec<_>, _>>()?
            .try_into()
            .map_err(|_| Error::Synthesis)
    }

    pub(super) fn state(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        state: &StateWitness,
    ) -> Result<(StateCells, LineagePublicCells), Error> {
        let core = self.words(chip, region, &state.core)?;
        let rest = self.words(chip, region, &state.rest)?;
        let cells = StateCells::constrain_with_verifier(chip, region, &core, &rest)?;
        Ok((cells, self.lineage(chip, region, &state.lineage)?))
    }

    pub(super) fn lineage(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        fields: &[Fp; crate::a_relation::LINEAGE_FIELDS],
    ) -> Result<LineagePublicCells, Error> {
        let fields = self.words(chip, region, fields)?;
        LineagePublicCells::constrain(&mut chip.uint(), region, &fields)
    }

    pub(super) fn statement(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        variant: Variant,
        fields: &[Fp; STATEMENT_FIELDS],
    ) -> Result<StatementCells, Error> {
        let fields = self.words(chip, region, fields)?;
        StatementCells::constrain_with_verifier(chip, region, variant, &fields)
    }

    /// Load the statement that arrived with incoming evidence of `variant`.
    pub(super) fn incoming_statement(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        variant: Variant,
        fields: &[Fp; STATEMENT_FIELDS],
    ) -> Result<IncomingStatementCells, Error> {
        let fields = self.words(chip, region, fields)?;
        let lanes = chip.operation_lanes()?;
        IncomingStatementCells::constrain(
            &mut UintChip::new(lanes.glue, lanes.range),
            lanes.hash,
            region,
            variant,
            &fields,
        )
    }

    /// Assign an indexed insertion: the low leaf's opening, then the empty slot's path.
    pub(super) fn insertion(
        self,
        uint: &mut UintChip<'_, Fp>,
        region: &mut Region<'_, Fp>,
        insertion: &IndexedInsert<Fp>,
    ) -> Result<InsertCells, Error> {
        let low = self.opening(
            uint,
            region,
            &insertion.leaf,
            insertion.leaf_slot,
            &insertion.leaf_siblings,
        )?;
        let slot = self.path(uint, region, insertion.slot, &insertion.slot_siblings)?;
        Ok(InsertCells { low, slot })
    }

    /// Assign an indexed removal: the predecessor's opening, then the removed leaf's.
    pub(super) fn removal(
        self,
        uint: &mut UintChip<'_, Fp>,
        region: &mut Region<'_, Fp>,
        removal: &IndexedRemove<Fp>,
    ) -> Result<RemoveCells, Error> {
        let predecessor = self.opening(
            uint,
            region,
            &removal.predecessor,
            removal.predecessor_slot,
            &removal.predecessor_siblings,
        )?;
        let removed = self.opening(
            uint,
            region,
            &removal.leaf,
            removal.slot,
            &removal.leaf_siblings,
        )?;
        Ok(RemoveCells {
            predecessor,
            removed,
        })
    }

    fn opening(
        self,
        uint: &mut UintChip<'_, Fp>,
        region: &mut Region<'_, Fp>,
        leaf: &IndexedLeaf<Fp>,
        slot: u32,
        siblings: &[Fp; DEPTH],
    ) -> Result<OpeningCells<Fp>, Error> {
        let words = self.glue_words(uint, region, &[leaf.key, leaf.value, leaf.next_key])?;
        Ok(OpeningCells {
            leaf: LeafCells::from_words(words),
            path: self.path(uint, region, slot, siblings)?,
        })
    }

    fn path(
        self,
        uint: &mut UintChip<'_, Fp>,
        region: &mut Region<'_, Fp>,
        slot: u32,
        siblings: &[Fp; DEPTH],
    ) -> Result<PathCells<Fp>, Error> {
        let index = uint
            .glue()
            .witness(region, self.value(Fp::from(u64::from(slot))))?;
        let siblings = self.glue_words(uint, region, siblings)?;
        PathCells::from_words(uint, region, &index, siblings)
    }

    /// Witness an installed verifying key by its exact base representation.
    pub(super) fn key(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        key: &VerifyingKey<Ep>,
    ) -> Result<VerifierKeyCells<Ep>, Error> {
        let source = self.key_source(key)?;
        chip.witness_key(
            region,
            source.representation,
            &source.fixed,
            &source.permutation,
        )
    }

    pub(super) fn key_source(self, key: &VerifyingKey<Ep>) -> Result<KeySource, Error> {
        let TranscriptRepr::Base(representation) = *key.transcript_repr() else {
            return Err(Error::Synthesis);
        };
        let points = |points: &[iroha_pasta::EpAffine]| {
            points
                .iter()
                .map(|point| self.value(Ep::from(*point)))
                .collect()
        };
        Ok(KeySource {
            representation: self.value(representation),
            fixed: points(key.fixed_commitments()),
            permutation: points(key.permutation_commitments()),
        })
    }

    /// Assign a proof as length-prefixed bytes on the shared tape.
    pub(super) fn carrier(
        self,
        chip: &mut VerifierChip<Ep>,
        bytes: &mut BytesChip<Fp>,
        region: &mut Region<'_, Fp>,
        proof: &[u8],
    ) -> Result<ProofMessageCells, Error> {
        let mut segments = vec![SegmentSpec::little(0, 4)];
        segments.extend(le_message_segments(4, proof.len() / 32));
        let run = self.framed(bytes, region, proof, &segments)?;
        ProofMessageCells::from_run(chip, region, &run, 0, proof.len())
    }

    /// Run a little-endian `u32` length and its body through 31-byte tape chunks.
    pub(super) fn framed(
        self,
        bytes: &mut BytesChip<Fp>,
        region: &mut Region<'_, Fp>,
        body: &[u8],
        segments: &[SegmentSpec],
    ) -> Result<ByteRun<Fp>, Error> {
        let length = u32::try_from(body.len()).map_err(|_| Error::BoundsFailure)?;
        let mut source = self.bytes(&length.to_le_bytes());
        source.extend(self.bytes(body));
        let chunks: Vec<_> = source.chunks(31).map(<[_]>::len).collect();
        bytes.run(region, &source, &chunks, segments)
    }

    /// Assign a proof as its whole 32-byte messages, without a byte tape.
    pub(super) fn proof(
        self,
        chip: &mut VerifierChip<Ep>,
        region: &mut Region<'_, Fp>,
        proof: &[u8],
    ) -> Result<ProofMessageCells, Error> {
        let (messages, []) = proof.as_chunks::<32>() else {
            return Err(Error::Synthesis);
        };
        let length = u128::try_from(proof.len()).map_err(|_| Error::BoundsFailure)?;
        let length = chip.uint().assign::<32>(region, self.value(length))?;
        let messages = messages
            .iter()
            .map(|message| LeElement::assign(&mut chip.uint(), region, self.value(*message)))
            .collect::<Result<Vec<_>, _>>()?;
        ProofMessageCells::from_messages(messages, length)
    }

    /// Assign an original into its fixed-capacity active prefix.
    pub(super) fn active(
        self,
        chip: &mut VerifierChip<Ep>,
        bytes: &mut BytesChip<Fp>,
        region: &mut Region<'_, Fp>,
        source: &[u8],
        capacity: usize,
        segments: &[SegmentSpec],
    ) -> Result<ActiveBytes<Fp>, Error> {
        let source = self.value(source.to_vec());
        ActiveBytes::assign(&mut chip.uint(), bytes, region, capacity, &source, segments)
    }
}

/// Witness values of one verifying key, all unknown in a fixed source.
pub(super) struct KeySource {
    pub(super) representation: Value<Fp>,
    pub(super) fixed: Vec<Value<Ep>>,
    pub(super) permutation: Vec<Value<Ep>>,
}

#[cfg(test)]
#[path = "cells/tests.rs"]
mod tests;
