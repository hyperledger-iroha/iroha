//! Gate tags inside the independently pinned verifier setup. Each gate has
//! one explicit family byte, followed by the family's own canonical encoding.

use plonky2::{
    gates::gate::{Gate, GateRef},
    plonk::circuit_data::CommonCircuitData,
    util::serialization::{
        Buffer, DefaultGateSerializer, GateSerializer, IoError, IoResult, Read, Write,
    },
};

use super::thirds::PhaseGate;
use crate::F;

const BACKEND: u8 = 0;
const POSEIDON2: u8 = 2;

/// Codec for the pinned wallet's verifier gates, including all three Poseidon2 rows.
pub(crate) struct WalletGates;

impl GateSerializer<F, 2> for WalletGates {
    fn read_gate(
        &self,
        buf: &mut Buffer<'_>,
        common: &CommonCircuitData<F, 2>,
    ) -> IoResult<GateRef<F, 2>> {
        match buf.read_u8()? {
            BACKEND => DefaultGateSerializer.read_gate(buf, common),
            POSEIDON2 => Ok(GateRef::new(PhaseGate::deserialize(buf, common)?)),
            _ => Err(IoError),
        }
    }

    fn write_gate(
        &self,
        buf: &mut Vec<u8>,
        gate: &GateRef<F, 2>,
        common: &CommonCircuitData<F, 2>,
    ) -> IoResult<()> {
        if gate.0.as_any().is::<PhaseGate>() {
            buf.write_u8(POSEIDON2)?;
            gate.0.serialize(buf, common)
        } else {
            buf.write_u8(BACKEND)?;
            DefaultGateSerializer.write_gate(buf, gate, common)
        }
    }
}

#[cfg(test)]
mod tests {
    use plonky2::gates::noop::NoopGate;

    use super::*;
    use crate::{
        B,
        suite::{Config, config},
    };

    #[test]
    fn gate_families_and_roles_round_trip_without_ambiguous_tags() {
        let mut builder = B::new(config());
        builder.add_gate(NoopGate, vec![]);
        let common = builder.build_with_options::<Config>(false).common;
        let gates = [
            GateRef::new(NoopGate),
            GateRef::new(PhaseGate::First),
            GateRef::new(PhaseGate::Middle),
            GateRef::new(PhaseGate::Last),
        ];
        assert_ne!(gates[1], gates[2]);
        assert_ne!(gates[1], gates[3]);
        assert_ne!(gates[2], gates[3]);
        let mut bytes = Vec::new();
        for gate in &gates {
            WalletGates.write_gate(&mut bytes, gate, &common).unwrap();
        }
        assert_eq!(bytes[0], BACKEND);
        assert!(bytes.ends_with(&[POSEIDON2, 0, POSEIDON2, 1, POSEIDON2, 2]));
        let mut input = Buffer::new(&bytes);
        for gate in gates {
            assert_eq!(WalletGates.read_gate(&mut input, &common).unwrap(), gate);
        }
        assert!(input.unread_bytes().is_empty());
        for bad in [
            &[][..],
            &[BACKEND],
            &[BACKEND, 255, 255, 255, 255],
            &[POSEIDON2],
            &[POSEIDON2, 3],
            &[POSEIDON2, 255],
            &[1, 0],
        ] {
            assert!(
                WalletGates
                    .read_gate(&mut Buffer::new(bad), &common)
                    .is_err()
            );
        }
    }
}
