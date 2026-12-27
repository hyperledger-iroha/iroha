//! Compare Axiom IPA proof creation for a chain of P128Pow5T3 hashes.
//!
//! The chip harness constrains each hash in the circuit. The native harness
//! computes the same chain on the host and assigns the intermediate digests.
//!
//! ```sh
//!   cargo bench -p iroha_core --bench zk_poseidon \
//!       --features zk-halo2,zk-halo2-ipa,zk-halo2-ipa-poseidon
//! ```

use criterion::{criterion_group, criterion_main};

#[cfg(all(feature = "zk-halo2-ipa", feature = "zk-halo2-ipa-poseidon"))]
#[path = "../src/zk/pow5.rs"]
mod pow5;

#[cfg(all(feature = "zk-halo2-ipa", feature = "zk-halo2-ipa-poseidon"))]
mod benches {
    use std::hint::black_box;

    use criterion::{BenchmarkId, Criterion};
    use halo2_proofs::{
        circuit::{Layouter, SimpleFloorPlanner, Value},
        halo2curves::pasta::{EqAffine as Curve, Fp as Scalar},
        plonk::{
            Advice, Circuit, Column, ConstraintSystem, Error as PlonkError, VerifyingKey,
            create_proof, keygen_pk, keygen_vk,
        },
        poly::{
            commitment::ParamsProver as _,
            ipa::{
                commitment::{IPACommitmentScheme, ParamsIPA},
                multiopen::ProverIPA,
            },
        },
        transcript::{Blake2bWrite, Challenge255, TranscriptWriterBuffer as _},
    };
    use rand_core_06::OsRng;

    use super::pow5;

    #[derive(Clone, Copy)]
    struct ChipHarness<const REPS: usize>;
    impl<const REPS: usize> Circuit<Scalar> for ChipHarness<REPS> {
        type Config = (pow5::Config, Column<Advice>);
        type FloorPlanner = SimpleFloorPlanner;
        type Params = ();

        fn without_witnesses(&self) -> Self {
            Self
        }

        fn configure(meta: &mut ConstraintSystem<Scalar>) -> Self::Config {
            let config = pow5::Config::configure(meta);
            let inputs = meta.advice_column();
            meta.enable_equality(inputs);
            (config, inputs)
        }

        fn synthesize(
            &self,
            (config, inputs): Self::Config,
            mut layouter: impl Layouter<Scalar>,
        ) -> Result<(), PlonkError> {
            layouter.assign_region(
                || "chained Pow5 hashes",
                |mut region| {
                    let a = Value::known(Scalar::from(1));
                    let b = Value::known(Scalar::from(2));
                    let mut left = (region.assign_advice(inputs, 0, a).cell(), a);
                    let right = (region.assign_advice(inputs, 1, b).cell(), b);
                    // The two seeds occupy their own column alongside the chip.
                    let mut offset = 0;
                    for _ in 0..REPS {
                        left = config.hash(&mut region, &mut offset, [left, right])?;
                    }
                    Ok(())
                },
            )
        }
    }

    #[derive(Clone, Copy)]
    struct NativeHarness<const REPS: usize>;
    impl<const REPS: usize> Circuit<Scalar> for NativeHarness<REPS> {
        type Config = Column<Advice>;
        type FloorPlanner = SimpleFloorPlanner;
        type Params = ();

        fn without_witnesses(&self) -> Self {
            Self
        }

        fn configure(meta: &mut ConstraintSystem<Scalar>) -> Self::Config {
            meta.advice_column()
        }

        fn synthesize(
            &self,
            out: Self::Config,
            mut layouter: impl Layouter<Scalar>,
        ) -> Result<(), PlonkError> {
            layouter.assign_region(
                || "native Pow5 digests",
                |mut region| {
                    let mut cur = Scalar::from(1);
                    let b = Scalar::from(2);
                    for row in 0..REPS {
                        cur = pow5::hash(cur, b);
                        region.assign_advice(out, row, Value::known(cur));
                    }
                    Ok(())
                },
            )
        }
    }

    fn bench_group<const REPS: usize>(c: &mut Criterion) {
        let mut group = c.benchmark_group(format!("poseidon_pow5_reps_{REPS}"));
        // Each hash occupies 65 rows. Give both harnesses the same domain
        // and reserve extra rows for blinding and the floor planner.
        let k = (65 * REPS + 16).next_power_of_two().ilog2();
        let params = ParamsIPA::<Curve>::new(k);
        let instances: &[&[&[Scalar]]] = &[&[]];

        let chip = ChipHarness::<REPS>;
        let vk_chip: VerifyingKey<Curve> = keygen_vk(&params, &chip).expect("chip verifying key");
        let pk_chip = keygen_pk(&params, vk_chip, &chip).expect("chip proving key");
        group.bench_function(BenchmarkId::new("chip", REPS), |b| {
            b.iter(|| {
                let mut transcript = Blake2bWrite::<_, Curve, Challenge255<Curve>>::init(vec![]);
                create_proof::<
                    IPACommitmentScheme<Curve>,
                    ProverIPA<'_, Curve>,
                    Challenge255<Curve>,
                    _,
                    _,
                    _,
                >(
                    black_box(&params),
                    black_box(&pk_chip),
                    black_box(std::slice::from_ref(&chip)),
                    black_box(instances),
                    black_box(OsRng),
                    black_box(&mut transcript),
                )
                .expect("chip proof");
                black_box(transcript.finalize());
            });
        });

        let native = NativeHarness::<REPS>;
        let vk_nat: VerifyingKey<Curve> =
            keygen_vk(&params, &native).expect("native verifying key");
        let pk_nat = keygen_pk(&params, vk_nat, &native).expect("native proving key");
        group.bench_function(BenchmarkId::new("native", REPS), |b| {
            b.iter(|| {
                let mut transcript = Blake2bWrite::<_, Curve, Challenge255<Curve>>::init(vec![]);
                create_proof::<
                    IPACommitmentScheme<Curve>,
                    ProverIPA<'_, Curve>,
                    Challenge255<Curve>,
                    _,
                    _,
                    _,
                >(
                    black_box(&params),
                    black_box(&pk_nat),
                    black_box(std::slice::from_ref(&native)),
                    black_box(instances),
                    black_box(OsRng),
                    black_box(&mut transcript),
                )
                .expect("native proof");
                black_box(transcript.finalize());
            });
        });

        group.finish();
    }

    /// Measure both harnesses with the same number of chained hashes.
    pub fn criterion_benchmarks(c: &mut Criterion) {
        bench_group::<1>(c);
        bench_group::<8>(c);
        bench_group::<32>(c);
    }
}

#[cfg(all(feature = "zk-halo2-ipa", feature = "zk-halo2-ipa-poseidon"))]
criterion_group!(benches, benches::criterion_benchmarks);
#[cfg(all(feature = "zk-halo2-ipa", feature = "zk-halo2-ipa-poseidon"))]
criterion_main!(benches);
