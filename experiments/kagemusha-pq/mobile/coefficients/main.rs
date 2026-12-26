//! Isolated diagnostic for the two incoming payment records in the three-leg fixture.

use std::sync::Arc;

use akita_config::{CommitmentConfig, TrustedScheduleCatalog};
use akita_cpu_backend::{CpuBackend, GroupContext};
use akita_error::AkitaError;
use akita_params::sis::CommittedSourceClass;
use akita_params::zk::{AdmittedZkSchedule, AkitaZkConfig, ResidualGeometry};
use akita_params::{BasisMode, ChunkedWitnessCfg, PolynomialGroupLayout, ScheduleLookupKey};
use akita_pcs::AkitaCommitmentScheme;

use akita_transcript::new_verifier_channel;
use akita_types::{
    AkitaExpandedSetup, GroupBatchStatement, MaskedOpeningClaims, OpeningClaims,
    PolynomialGroupClaims,
};
use akita_zk::sigma::{
    FirstMessageCommitSetup, ResidualCommitmentSetup, SigmaParams, SigmaWitnessLayout,
};
use akita_zk::{
    required_zk_shared_matrix_elements, AkitaZkProfile, PadCommitmentParams, PadCommitmentSetup,
    TwoLevelBinaryCompression,
};
use jolt_field::{CanonicalEncoding, One, Ring, Zero};
use jolt_zk::masking::{AffineRow, CommittedPadsView, OperandShapeDomain, PadIndex};
use rand_chacha::ChaCha20Rng;
use rand_core::SeedableRng;
fn run_on_large_stack<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(f)
        .expect("spawn large-stack worker")
        .join()
        .expect("large-stack worker panicked")
}

#[path = "support/completion.rs"]
mod completion_fixture;
use completion_fixture::{plan_aux_catalog, plan_z_catalog, RealAkitaCompletionHarness};

// All catalogs are local public parameters. The release binary embeds six
// immutable artifacts and never reads schedules from the prover or the wire.
fn test_catalog<C: CommitmentConfig>(
    name: &str,
    chunking: ChunkedWitnessCfg,
    _plan: impl FnOnce() -> TrustedScheduleCatalog<C>,
) -> TrustedScheduleCatalog<C> {
    let bytes: &[u8] = match name {
        "q64-completion-z-21" => include_bytes!("catalogs/q64-completion-z-21.json"),
        "q64-completion-aux-21-21" => include_bytes!("catalogs/q64-completion-aux-21-21.json"),
        _ => panic!("unexpected completion"),
    };
    TrustedScheduleCatalog::from_artifact_bytes(bytes, chunking).expect("admit embedded schedule")
}
macro_rules! zk_test_config {
    ($name:ident,$preset:ty,$family:literal) => {
        #[derive(Clone, Copy, Debug)]
        struct $name;

        impl CommitmentConfig for $name {
            type Field = <$preset as CommitmentConfig>::Field;
            type ExtField = <$preset as CommitmentConfig>::ExtField;

            const RING_DIMENSION_SCHEDULE: akita_config::RingDimensionSchedule =
                <$preset>::RING_DIMENSION_SCHEDULE;
            const EXT_DEGREE: usize = <$preset>::EXT_DEGREE;
            const IS_ZK: bool = true;

            fn schedule_family_name() -> &'static str {
                $family
            }

            fn decomposition() -> akita_params::DecompositionParams {
                <$preset>::decomposition()
            }

            fn ring_challenge_config(
                d: usize,
            ) -> Result<akita_challenges::SparseChallengeConfig, AkitaError> {
                <$preset>::ring_challenge_config(d)
            }

            fn sis_modulus_profile() -> akita_params::SisModulusProfileId {
                <$preset>::sis_modulus_profile()
            }

            fn opening_basis_range() -> (u32, u32) {
                <$preset>::opening_basis_range()
            }

            fn inner_basis_range() -> (u32, u32) {
                <$preset>::inner_basis_range()
            }

            fn committed_source_class() -> CommittedSourceClass {
                <$preset>::committed_source_class()
            }

            fn recursive_setup_planning() -> bool {
                <$preset>::recursive_setup_planning()
            }
        }
    };
}

zk_test_config!(
    TestZkDense64,
    akita_config::proof_optimized::fp64::Dense,
    "test_zk_dense64_e2e"
);

mod opening;
fn main() {
    let mut a = std::env::args().skip(1);
    let cmd = a.next().expect("coefficient index or verify-bound");
    if cmd == "verify-bound" {
        let input = a.next().unwrap();
        let path = a.next().unwrap();
        let groups = a.next().unwrap();
        assert!(a.next().is_none());
        run_on_large_stack(move || opening::verify(&input, &path, &groups));
    } else {
        let i = cmd.parse::<usize>().unwrap();
        assert!(i < 12 && a.next().is_none());
        run_on_large_stack(move || opening::run(i));
    }
}
