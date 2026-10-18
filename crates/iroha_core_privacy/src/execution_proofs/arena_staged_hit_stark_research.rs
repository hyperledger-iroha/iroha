//! Unregistered native proof of the generic ordered Arena ray-stop relation.
//!
//! The complete ray-relevant public snapshot, attacker and claimed result are
//! bound into Fiat–Shamir and verifier-reconstructed fixed columns. Aim, signed
//! slab arithmetic, eligibility and nearest selection are polynomial constraints.
//! This is a conditional component proof: it establishes neither authenticated
//! World state, legal attack initiation, damage, a kill, custody nor settlement.

pub use super::arena_staged_hit_air::{
    ArenaHitEntityV1, ArenaHitOutputV1, ArenaHitPlayerV1, ArenaHitSnapshotV1,
};
use super::{
    arena_staged_hit_air::StagedArenaHitAirV1,
    stark::{
        aggregate_stark::{
            AggregateProofLayoutV1, AggregateStarkDomainsV1, AggregateStarkParametersV1,
            AggregateTraceGroupLayoutV1, maximum_encoded_proof_with_deep_bytes_v1,
        },
        proof_managed_note_stark::{
            NOTE_COPY_AUX_WIDTH_V1, NOTE_COPY_FIXED_WIDTH_V1, NOTE_COPY_WIDTH_V1,
            NoteCopyCellPolicyV1, NoteCopyChallengesV1, NoteCopyScheduleV1,
            ProofManagedNoteStarkAdapterV1, ProofManagedNoteStarkErrorV1 as Error,
            ProofManagedNoteStarkProtocolV1, prove_proof_managed_note_stark_v1,
            verify_proof_managed_note_stark_v1,
        },
        transparent_stark::{
            GoldilocksDigest384V1, GoldilocksFieldV1 as F, TransparentStarkDigestContextV1,
            TransparentTranscriptV1, goldilocks_digest384_frame_v1,
        },
    },
};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Instant};

const TRACE_LOG: u8 = 13;
const TRACE_SIZE: usize = 1 << TRACE_LOG;
const MAX_PROOF_BYTES: usize = 4 * 1024 * 1024;
const CONTEXT: TransparentStarkDigestContextV1 =
    TransparentStarkDigestContextV1::execution_v1(b"arena-staged-hit-research-v1");
const DESCRIPTOR: &[u8] = b"unregistered-arena-staged-hit-research-v1:players=1..12:walls=0..64:entities=0..48:ordered-public-ray-snapshot:aim=bhaskara-q15:slabs=signed-trunc-q20:wall-entity-player-strict-nearest:fixed-stage-schedule:complete-scratch-carry:trace=8192:degree=4:queries=136:lde=8:fri-terminal=1024:fri-degree=143:composition-chunks=4:proof-cap=4194304:no-world:no-attack-legality:no-damage:no-custody:no-qualification";
const DOMAINS: AggregateStarkDomainsV1 = AggregateStarkDomainsV1 {
    digest_context: CONTEXT,
    base_leaf: b"arena-staged-hit-base-leaf-v1",
    base_node: b"arena-staged-hit-base-node-v1",
    aux_leaf: b"arena-staged-hit-aux-leaf-v1",
    aux_node: b"arena-staged-hit-aux-node-v1",
    composition_leaf: b"arena-staged-hit-composition-leaf-v1",
    composition_node: b"arena-staged-hit-composition-node-v1",
    fri_leaf: b"arena-staged-hit-fri-leaf-v1",
    fri_node: b"arena-staged-hit-fri-node-v1",
    layout_label: b"arena-staged-hit-layout-v1",
    base_root_label: b"arena-staged-hit-base-root-v1",
    aux_root_label: b"arena-staged-hit-aux-root-v1",
    composition_root_label: b"arena-staged-hit-composition-root-v1",
    fri_root_label: b"arena-staged-hit-fri-root-v1",
    fri_beta_label: b"arena-staged-hit-fri-beta-v1",
    query_seed: b"arena-staged-hit-query-seed-v1",
};

/// Component layout and conservative native proof-wire bound, before trace allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArenaStagedHitLayoutV1 {
    /// Fixed native trace row count, including padding.
    pub trace_rows: usize,
    /// Scheduled arithmetic rows plus the output boundary.
    pub minimum_rows: usize,
    /// Committed base columns, including the shared eight byte-copy columns.
    pub base_columns: usize,
    /// Committed shared permutation columns.
    pub aux_columns: usize,
    /// Verifier-reconstructed columns, including shared copy preprocessing.
    pub fixed_columns: usize,
    /// Arena polynomial residues, excluding the shared permutation residues.
    pub profile_constraints: usize,
    /// Conservative full native proof wire bound, including DEEP openings.
    pub maximum_wire_bytes: usize,
    /// Whether the conservative bound fits the unchanged four-MiB cap.
    pub fits_proof_cap: bool,
}

struct Adapter<'a> {
    snapshot: &'a ArenaHitSnapshotV1,
    attacker: usize,
    expected: ArenaHitOutputV1,
    compiled: StagedArenaHitAirV1,
}

impl<'a> Adapter<'a> {
    fn new(
        snapshot: &'a ArenaHitSnapshotV1,
        attacker: usize,
        expected: ArenaHitOutputV1,
    ) -> Result<Self, String> {
        let compiled = StagedArenaHitAirV1::compile(
            snapshot.players.len(),
            snapshot.walls.len(),
            snapshot.entities.len(),
            attacker,
        )?;
        // Validation and fixed-domain selection never invoke witness generation.
        compiled.fixed_row(snapshot, expected, 0, TRACE_SIZE)?;
        Ok(Self {
            snapshot,
            attacker,
            expected,
            compiled,
        })
    }

    fn layout(&self) -> Result<ArenaStagedHitLayoutV1, String> {
        let protocol = self.protocol_v1();
        protocol.validate().map_err(|error| error.to_string())?;
        let layout = AggregateProofLayoutV1::new(
            protocol.parameters,
            vec![AggregateTraceGroupLayoutV1 {
                native_trace_log2: TRACE_LOG,
                segment_instances: 1,
                base_width: self.base_width_v1(),
                aux_width: NOTE_COPY_AUX_WIDTH_V1,
            }],
        )
        .map_err(|error| error.to_string())?;
        let maximum_wire_bytes =
            maximum_encoded_proof_with_deep_bytes_v1(protocol.parameters, &layout)
                .map_err(|error| error.to_string())?;
        Ok(ArenaStagedHitLayoutV1 {
            trace_rows: TRACE_SIZE,
            minimum_rows: self.compiled.minimum_rows(),
            base_columns: self.base_width_v1(),
            aux_columns: NOTE_COPY_AUX_WIDTH_V1,
            fixed_columns: NOTE_COPY_FIXED_WIDTH_V1 + self.compiled.fixed_width(),
            profile_constraints: self.compiled.constraint_count(),
            maximum_wire_bytes,
            fits_proof_cap: maximum_wire_bytes <= MAX_PROOF_BYTES,
        })
    }

    fn columns(&self) -> Result<Vec<Vec<F>>, String> {
        let (rows, derived) = self.compiled.witness(self.snapshot, TRACE_SIZE)?;
        if derived != self.expected {
            return Err("claimed ray result differs from generated witness".into());
        }
        let mut columns = vec![vec![F::ZERO; TRACE_SIZE]; self.base_width_v1()];
        for (index, row) in rows.into_iter().enumerate() {
            for (column, value) in columns[NOTE_COPY_WIDTH_V1..].iter_mut().zip(row) {
                column[index] = value;
            }
        }
        Ok(columns)
    }
}

/// Computational-source tripwire for this unregistered component, not a release profile ID.
/// Build/toolchain and dependency provenance must additionally be retained by the caller.
pub fn staged_hit_source_digest_v1() -> [u8; 32] {
    let sources: &[(&str, &[u8])] = &[
        (
            "arena_staged_hit_air.rs",
            include_bytes!("arena_staged_hit_air.rs"),
        ),
        ("arena_aim_air.rs", include_bytes!("arena_aim_air.rs")),
        (
            "arena_geometry_air.rs",
            include_bytes!("arena_geometry_air.rs"),
        ),
        (
            "checked_integer_air.rs",
            include_bytes!("checked_integer_air.rs"),
        ),
        ("integer_air.rs", include_bytes!("integer_air.rs")),
        (
            "arena_staged_hit_stark_research.rs",
            include_bytes!("arena_staged_hit_stark_research.rs"),
        ),
        ("stark/mod.rs", include_bytes!("stark/mod.rs")),
        (
            "stark/transparent_stark.rs",
            include_bytes!("stark/transparent_stark.rs"),
        ),
        (
            "stark/aggregate_stark.rs",
            include_bytes!("stark/aggregate_stark.rs"),
        ),
        (
            "stark/proof_managed_note_stark.rs",
            include_bytes!("stark/proof_managed_note_stark.rs"),
        ),
        (
            "stark/proof_managed_note_stark_execution_fixed.rs",
            include_bytes!("stark/proof_managed_note_stark_execution_fixed.rs"),
        ),
        (
            "privacy_engines/transparent_stark.rs",
            include_bytes!("../privacy_engines/transparent_stark.rs"),
        ),
    ];
    let mut hash = Sha256::new();
    hash.update(b"iroha:unregistered-arena-staged-hit-source:v1\0");
    for (name, bytes) in sources {
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    hash.finalize().into()
}

impl ProofManagedNoteStarkAdapterV1 for Adapter<'_> {
    type ProfileChallenges = ();
    fn protocol_v1(&self) -> ProofManagedNoteStarkProtocolV1 {
        ProofManagedNoteStarkProtocolV1 {
            parameters: AggregateStarkParametersV1 {
                proof_magic: *b"ASH1",
                proof_version: 1,
                security_lanes: 1,
                query_count: 136,
                blowup_log2: 3,
                terminal_log2: 10,
                terminal_degree_bound: 143,
                composition_degree_chunks: 4,
                minimum_trace_log2: TRACE_LOG,
                maximum_trace_log2: TRACE_LOG,
                maximum_trace_groups: 1,
                maximum_segment_instances: 1,
                maximum_base_columns_per_instance: self.base_width_v1(),
                maximum_aux_columns_per_instance: NOTE_COPY_AUX_WIDTH_V1,
                maximum_proof_bytes: MAX_PROOF_BYTES,
            },
            domains: DOMAINS,
            maximum_constraint_degree: 4,
            profile_binding_label: b"arena-staged-hit-profile-binding-v1",
            profile_descriptor: DESCRIPTOR,
            relation_layout_domain: b"arena-staged-hit-relation-layout-v1",
        }
    }
    fn public_input_digest_v1(&self) -> Result<GoldilocksDigest384V1, Error> {
        let mut values = Vec::new();
        // Explicit lengths prevent ambiguous splits of the ordered candidate vectors.
        for value in [
            self.attacker,
            self.snapshot.players.len(),
            self.snapshot.walls.len(),
            self.snapshot.entities.len(),
        ] {
            values.extend_from_slice(&(value as u64).to_le_bytes());
        }
        for value in self.snapshot.values() {
            values.extend_from_slice(&value.to_le_bytes());
        }
        for value in [
            i64::from(self.expected.kind),
            i64::from(self.expected.identity),
            self.expected.fraction_q20,
        ] {
            values.extend_from_slice(&value.to_le_bytes());
        }
        goldilocks_digest384_frame_v1(
            CONTEXT,
            b"arena-staged-hit-public-statement-v1",
            b"statement",
            0,
            0,
            0,
            &[&staged_hit_source_digest_v1(), &values],
        )
        .map_err(|_| Error::InvalidProfile)
    }
    fn trace_log2_v1(&self) -> u8 {
        TRACE_LOG
    }
    fn base_width_v1(&self) -> usize {
        NOTE_COPY_WIDTH_V1 + self.compiled.width()
    }
    fn profile_aux_width_v1(&self) -> usize {
        0
    }
    fn profile_fixed_width_v1(&self) -> usize {
        self.compiled.fixed_width()
    }
    fn profile_constraint_count_v1(&self) -> usize {
        self.compiled.constraint_count()
    }
    fn copy_schedule_v1(&self) -> Result<NoteCopyScheduleV1, Error> {
        Ok(NoteCopyScheduleV1 {
            policies: vec![[NoteCopyCellPolicyV1::Inactive; NOTE_COPY_WIDTH_V1]; TRACE_SIZE],
            sigma: (0..TRACE_SIZE)
                .map(|row| {
                    std::array::from_fn(|column| (row * NOTE_COPY_WIDTH_V1 + column + 1) as u32)
                })
                .collect(),
        })
    }
    fn profile_fixed_columns_v1(&self) -> Result<Vec<Vec<F>>, Error> {
        let mut columns = vec![Vec::with_capacity(TRACE_SIZE); self.compiled.fixed_width()];
        for row in 0..TRACE_SIZE {
            let values = self
                .compiled
                .fixed_row(self.snapshot, self.expected, row, TRACE_SIZE)
                .map_err(|_| Error::InvalidTrace)?;
            for (column, value) in columns.iter_mut().zip(values) {
                column.push(value);
            }
        }
        Ok(columns)
    }
    fn derive_profile_challenges_v1(
        &self,
        _: &mut TransparentTranscriptV1,
        _: NoteCopyChallengesV1,
    ) -> Result<(), Error> {
        Ok(())
    }
    fn build_profile_aux_columns_v1(
        &self,
        _: &[Vec<F>],
        _: &[Vec<F>],
        _: &[Vec<F>],
        _: NoteCopyChallengesV1,
        _: &(),
    ) -> Result<Vec<Vec<F>>, Error> {
        Ok(vec![])
    }
    fn profile_constraint_residues_v1(
        &self,
        current: &[F],
        next: &[F],
        _: &[F],
        _: &[F],
        fixed: &[F],
        _: NoteCopyChallengesV1,
        _: &(),
    ) -> Result<Vec<F>, Error> {
        self.compiled
            .residues(
                &current[NOTE_COPY_WIDTH_V1..],
                &next[NOTE_COPY_WIDTH_V1..],
                &fixed[NOTE_COPY_FIXED_WIDTH_V1..],
            )
            .map_err(|_| Error::InvalidTrace)
    }
}

/// Inspect the real native layout before allocating a witness or attempting a proof.
pub fn inspect_staged_hit_v1(
    snapshot: &ArenaHitSnapshotV1,
    attacker: usize,
    expected: ArenaHitOutputV1,
) -> Result<ArenaStagedHitLayoutV1, String> {
    Adapter::new(snapshot, attacker, expected)?.layout()
}

/// Generate a genuine native proof for an explicitly supplied public ray snapshot.
/// Fail before witness allocation if its conservative wire bound exceeds four MiB.
pub fn prove_staged_hit_v1(
    snapshot: &ArenaHitSnapshotV1,
    attacker: usize,
    expected: ArenaHitOutputV1,
) -> Result<Vec<u8>, String> {
    let adapter = Adapter::new(snapshot, attacker, expected)?;
    if !adapter.layout()?.fits_proof_cap {
        return Err("staged hit exceeds unchanged native proof cap".into());
    }
    let columns = adapter.columns()?;
    prove_proof_managed_note_stark_v1(&adapter, &columns).map_err(|error| error.to_string())
}

/// Verify the native proof without running the ray witness generator or host hit selection.
pub fn verify_staged_hit_v1(
    snapshot: &ArenaHitSnapshotV1,
    attacker: usize,
    expected: ArenaHitOutputV1,
    proof: &[u8],
) -> Result<(), String> {
    let adapter = Adapter::new(snapshot, attacker, expected)?;
    if proof.len() > MAX_PROOF_BYTES || !adapter.layout()?.fits_proof_cap {
        return Err("staged hit exceeds unchanged native proof cap".into());
    }
    verify_proof_managed_note_stark_v1(&adapter, proof).map_err(|error| error.to_string())
}

/// Opt-in component experiment with a fresh output directory and retained proof evidence.
/// The caller supplies a fixture independently derived from the game kernel. This does
/// not authenticate that fixture. `prove=false` records layout only, never proof success.
pub fn run_staged_hit_research_v1(
    snapshot: &ArenaHitSnapshotV1,
    attacker: usize,
    expected: ArenaHitOutputV1,
    output: &Path,
    prove: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir(output)?;
    let layout = inspect_staged_hit_v1(snapshot, attacker, expected)?;
    println!("layout={layout:?}");
    std::fs::write(output.join("layout.txt"), format!("{layout:#?}\n"))?;
    let source_hex = staged_hit_source_digest_v1()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    std::fs::write(
        output.join("public-statement.txt"),
        format!(
            "attacker={attacker}\ncounts={:?}\nsnapshot_values={:?}\nexpected={expected:?}\nsource_digest={source_hex}\n",
            [
                snapshot.players.len(),
                snapshot.walls.len(),
                snapshot.entities.len()
            ],
            snapshot.values(),
        ),
    )?;
    if !layout.fits_proof_cap {
        return Err("layout exceeds unchanged four-MiB cap; no proof attempted".into());
    }
    if !prove {
        return Ok(());
    }
    println!("stage=prove");
    let started = Instant::now();
    let proof = prove_staged_hit_v1(snapshot, attacker, expected)?;
    let prove_ms = started.elapsed().as_millis();
    std::fs::write(output.join("staged-hit.stark"), &proof)?;
    println!(
        "stage=verify proof_bytes={} prove_ms={prove_ms}",
        proof.len()
    );
    let started = Instant::now();
    verify_staged_hit_v1(snapshot, attacker, expected, &proof)?;
    let verify_ms = started.elapsed().as_millis();
    let mut rejected = 0;
    for (name, changed) in [
        (
            "kind",
            ArenaHitOutputV1 {
                kind: (expected.kind + 1) % 4,
                ..expected
            },
        ),
        (
            "identity",
            ArenaHitOutputV1 {
                identity: expected.identity.wrapping_add(1),
                ..expected
            },
        ),
        (
            "fraction",
            ArenaHitOutputV1 {
                fraction_q20: (expected.fraction_q20 + 1) % ((1 << 20) + 1),
                ..expected
            },
        ),
    ] {
        verify_staged_hit_v1(snapshot, attacker, changed, &proof)
            .err()
            .ok_or("altered public result accepted")?;
        println!("altered_{name}=rejected");
        rejected += 1;
    }
    let mut changed = snapshot.clone();
    changed.yaw = changed.yaw.wrapping_add(1);
    verify_staged_hit_v1(&changed, attacker, expected, &proof)
        .err()
        .ok_or("altered public control accepted")?;
    println!("altered_yaw=rejected");
    rejected += 1;
    let mut changed = snapshot.clone();
    let x = &mut changed.players[attacker].position[0];
    *x += if *x < (1 << 20) { 1 } else { -1 };
    verify_staged_hit_v1(&changed, attacker, expected, &proof)
        .err()
        .ok_or("altered public actor accepted")?;
    println!("altered_actor_position=rejected");
    rejected += 1;
    if !snapshot.walls.is_empty() {
        let mut changed = snapshot.clone();
        let shift = if changed.walls[0].1[0] < (1 << 20) {
            1
        } else {
            -1
        };
        changed.walls[0].0[0] += shift;
        changed.walls[0].1[0] += shift;
        verify_staged_hit_v1(&changed, attacker, expected, &proof)
            .err()
            .ok_or("altered public wall accepted")?;
        println!("altered_wall=rejected");
        rejected += 1;
    }
    if !snapshot.entities.is_empty() {
        let mut changed = snapshot.clone();
        changed.entities[0].team ^= 1;
        verify_staged_hit_v1(&changed, attacker, expected, &proof)
            .err()
            .ok_or("altered public entity accepted")?;
        println!("altered_entity_team=rejected");
        rejected += 1;
    }
    let mut trailing = proof.clone();
    trailing.push(0);
    let mut corrupt = proof.clone();
    let index = corrupt.len() / 2;
    corrupt[index] ^= 1;
    for (name, bytes) in [
        ("truncated", &proof[..proof.len() - 1]),
        ("trailing", trailing.as_slice()),
        ("tampered", corrupt.as_slice()),
    ] {
        verify_staged_hit_v1(snapshot, attacker, expected, bytes)
            .err()
            .ok_or("malformed proof accepted")?;
        println!("{name}_proof=rejected");
        rejected += 1;
    }
    let report = format!(
        "research_only=true\nqualified=false\nrelation=generic_public_ordered_ray_stop\nproof_bytes={}\nproof_sha256={:x}\nprove_ms={prove_ms}\nverify_ms={verify_ms}\nnegative_verifications={rejected}\n",
        proof.len(),
        Sha256::digest(&proof)
    );
    std::fs::write(output.join("measurements.txt"), &report)?;
    print!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> ArenaHitSnapshotV1 {
        ArenaHitSnapshotV1 {
            team_mode: false,
            melee: false,
            allies: false,
            range_mm: 45000,
            yaw: 0,
            pitch: 0,
            players: vec![
                ArenaHitPlayerV1 {
                    position: [0, 0, 0],
                    team: 0,
                    alive: true,
                    protection: 0,
                },
                ArenaHitPlayerV1 {
                    position: [2000, 0, 0],
                    team: 1,
                    alive: true,
                    protection: 0,
                },
            ],
            walls: vec![],
            entities: vec![],
        }
    }
    #[test]
    fn component_layout_and_public_binding_are_exact() {
        let snapshot = fixture();
        let expected = ArenaHitOutputV1 {
            kind: 3,
            identity: 1,
            fraction_q20: 38447,
        };
        let adapter = Adapter::new(&snapshot, 0, expected).unwrap();
        let layout = adapter.layout().unwrap();
        assert_eq!(layout.trace_rows, 8192);
        assert_eq!(layout.aux_columns, 118);
        assert!(layout.fits_proof_cap, "{layout:?}");
        let digest = adapter.public_input_digest_v1().unwrap();
        let mut changed = snapshot.clone();
        changed.players[1].protection = 1;
        assert_ne!(
            digest,
            Adapter::new(&changed, 0, expected)
                .unwrap()
                .public_input_digest_v1()
                .unwrap()
        );
        assert_ne!(
            digest,
            Adapter::new(
                &snapshot,
                0,
                ArenaHitOutputV1 {
                    identity: 0,
                    ..expected
                }
            )
            .unwrap()
            .public_input_digest_v1()
            .unwrap()
        );
        assert!(verify_staged_hit_v1(&snapshot, 0, expected, b"not a proof").is_err());
    }
}
