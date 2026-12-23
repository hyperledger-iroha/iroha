//! Shared loaders keep exact witnesses and give proofs and fixed sources one layout.

use super::*;
use group::CurveAffine;
use iroha_pasta::{EpAffine, EqAffine};
use iroha_plonk::{
    check::{CheckMode, check_circuit},
    frontend::{Circuit, SimpleFloorPlanner, synthesize},
};

#[derive(Clone)]
struct Loads {
    cells: Cells,
    pallas: Option<FoldInput<Ep>>,
    vesta: Option<AccumulatorT<Eq>>,
    proof: Vec<u8>,
    bounded: Fq,
    frame: usize,
}

impl Loads {
    fn new(known: bool) -> Self {
        let pallas = AccumulatorT::<Ep>::new(EpAffine::generator(), [Fq::from(3); K]).unwrap();
        let vesta = AccumulatorT::<Eq>::new(EqAffine::generator(), [Fp::from(5); K]).unwrap();
        Self {
            cells: Cells { known },
            pallas: Some(pallas.as_input()),
            vesta: Some(vesta),
            proof: vec![7; 64],
            bounded: Fq::from(11),
            frame: PUBLIC_ROWS,
        }
    }
    fn source(known: bool) -> Self {
        Self {
            pallas: None,
            vesta: None,
            ..Self::new(known)
        }
    }
    fn run(&self) -> Result<bool, Error> {
        let public = [vec![Fp::ZERO; PUBLIC_ROWS]];
        check_circuit(self, 16, &public, CheckMode::Strict).map(|report| report.is_satisfied())
    }
}

fn leaf(seed: u64) -> IndexedLeaf<Fp> {
    IndexedLeaf {
        key: Fp::from(seed),
        value: Fp::from(seed + 1),
        next_key: Fp::from(seed + 2),
    }
}

impl Circuit<Fp> for Loads {
    type Config = StageConfig;
    type FloorPlanner = SimpleFloorPlanner;
    type Params = ();
    fn without_witnesses(&self) -> Self {
        Self::source(false)
    }
    fn configure(meta: &mut ConstraintSystem<Fp>) -> StageConfig {
        StageConfig::configure(meta, 3)
    }
    fn synthesize(
        &self,
        config: StageConfig,
        mut layouter: impl Layouter<Fp>,
    ) -> Result<(), Error> {
        let cells = self.cells;
        let (mut chip, mut bytes) = config.chips(&mut layouter)?;
        let frame = layouter.assign_region(
            || "every shared loader",
            |mut region| {
                let words = [Fp::from(2), -Fp::ONE];
                for (word, expected) in cells
                    .words(&mut chip, &mut region, &words)?
                    .iter()
                    .zip(words)
                {
                    assert_eq!(word.value(), cells.value(expected));
                }

                let scalar = -Fq::from(9);
                let [low, high] = foreign_limbs(&scalar).map(Fp::from_u128);
                let columns = [vec![scalar], vec![]];
                let instances = cells.instances(&mut chip, &mut region, &columns)?;
                assert_eq!(instances.iter().map(Vec::len).collect::<Vec<_>>(), [1, 0]);
                assert_eq!(instances[0][0].lo().word().value(), cells.value(low));
                assert_eq!(instances[0][0].hi().word().value(), cells.value(high));

                let claim = cells.pallas(&mut chip, &mut region, self.pallas.as_ref())?;
                let expected = self
                    .pallas
                    .as_ref()
                    .map(|claim| foreign_limbs(&claim.challenges()[0])[0]);
                assert_eq!(
                    claim.challenges()[0].lo().word().value(),
                    cells
                        .present(expected.as_ref())
                        .value(Fp::from_u128(expected.unwrap_or(0))),
                );
                let claim = cells.vesta(&mut chip, &mut region, self.vesta.as_ref())?;
                let expected = self.vesta.as_ref().map(|claim| claim.challenges()[0]);
                assert_eq!(
                    claim.challenges()[0].value(),
                    cells
                        .present(expected.as_ref())
                        .value(expected.unwrap_or(Fp::ZERO)),
                );

                let insertion = IndexedInsert {
                    leaf: leaf(20),
                    leaf_slot: 4,
                    leaf_siblings: [Fp::from(30); DEPTH],
                    slot: 5,
                    slot_siblings: [Fp::from(31); DEPTH],
                };
                let insertion = cells.insertion(&mut chip.uint(), &mut region, &insertion)?;
                assert_eq!(
                    insertion.low.leaf.next_key().value(),
                    cells.value(Fp::from(22))
                );
                let removal = IndexedRemove {
                    predecessor: leaf(40),
                    predecessor_slot: 6,
                    predecessor_siblings: [Fp::from(50); DEPTH],
                    leaf: leaf(60),
                    slot: 7,
                    leaf_siblings: [Fp::from(51); DEPTH],
                };
                let removal = cells.removal(&mut chip.uint(), &mut region, &removal)?;
                assert_eq!(
                    removal.predecessor.leaf.key().value(),
                    cells.value(Fp::from(40))
                );
                assert_eq!(
                    removal.removed.leaf.value().value(),
                    cells.value(Fp::from(61))
                );

                cells.carrier(&mut chip, &mut bytes, &mut region, &[9; 96])?;
                cells.proof(&mut chip, &mut region, &self.proof)?;
                // The native word of a bounded column and the limbs of a field column
                // carry the same scalar.
                let [low, high] = foreign_limbs(&self.bounded).map(Fp::from_u128);
                for ty in [InstanceType::Bounded, InstanceType::Field] {
                    let instance =
                        cells.declared_instance(&mut chip, &mut region, self.bounded, ty)?;
                    assert_eq!(instance.lo().word().value(), cells.value(low));
                    assert_eq!(instance.hi().word().value(), cells.value(high));
                }
                (0..self.frame)
                    .map(|_| chip.uint().glue().constant(&mut region, Fp::ZERO))
                    .collect::<Result<Vec<_>, _>>()
            },
        )?;
        config.expose(&mut layouter, &frame)
    }
}

#[test]
fn known_loads_satisfy_the_circuit() {
    assert_eq!(Loads::new(true).run(), Ok(true));
}

#[test]
fn unknown_values_and_absent_claims_keep_the_proof_layout() {
    let expected = synthesize(&Loads::new(true), 16, None).unwrap().tables;
    for source in [Loads::new(false), Loads::source(false), Loads::source(true)] {
        let tables = synthesize(&source, 16, None).unwrap().tables;
        assert!(tables.fixed() == expected.fixed());
        assert!(tables.fixed_assigned() == expected.fixed_assigned());
        assert!(tables.selectors() == expected.selectors());
        assert!(tables.advice_assigned() == expected.advice_assigned());
        assert!(tables.permutation() == expected.permutation());
    }
}

#[test]
fn malformed_proofs_instances_and_frames_are_refused() {
    let loads = Loads::new(true);
    let refused = [
        Loads {
            proof: vec![7; 33],
            ..loads.clone()
        },
        Loads {
            proof: vec![],
            ..loads.clone()
        },
        // Above the native modulus, so a bounded column has no injective word.
        Loads {
            bounded: -Fq::ONE,
            ..loads.clone()
        },
        Loads {
            frame: PUBLIC_ROWS - 1,
            ..loads.clone()
        },
        Loads {
            frame: PUBLIC_ROWS + 1,
            ..loads
        },
    ];
    for loads in refused {
        assert_eq!(loads.run(), Err(Error::Synthesis));
    }
}
