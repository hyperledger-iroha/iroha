//! Decode a locally decrypted BGV result into the canonical V1 opening slots.

use super::{
    RAM_LFE_V1_MAX_OUTPUTS, RAM_LFE_V1_PLAINTEXT_MODULUS, RamLfeError, RamLfeOrderedOutputV1,
    clearing::ClearingArray,
};
use iroha_fhe::bgv::{BgvProfile, Plaintext, SlotEncoding};

impl RamLfeOrderedOutputV1 {
    /// Decode the 64 padded output slots from an already decrypted BGV plaintext.
    ///
    /// The same decoding applies after single-key or threshold decryption. It
    /// preserves emitted zeros and never infers an output count from the tape.
    /// This local conversion does not authenticate the decryption or authorize release.
    ///
    /// # Errors
    /// Refuses another profile, effective precision or slot geometry, a
    /// plaintext outside the scalar subalgebra, or nonzero upper padding.
    pub fn from_bgv_plaintext(
        profile: &BgvProfile,
        plaintext: &Plaintext,
    ) -> Result<Self, RamLfeError> {
        let precision = plaintext.plaintext_precision();
        if precision.modulus() != u64::from(RAM_LFE_V1_PLAINTEXT_MODULUS) {
            return Err(RamLfeError::InvalidCanonicalValue(
                "BGV output requires effective F257 precision",
            ));
        }
        let encoding = SlotEncoding::new(profile, precision)
            .map_err(|_| RamLfeError::InvalidCanonicalValue("invalid BGV output profile"))?;
        if encoding.slots() != 2 * RAM_LFE_V1_MAX_OUTPUTS {
            return Err(RamLfeError::InvalidCanonicalValue(
                "BGV output requires 128 scalar slots",
            ));
        }
        let slots = encoding
            .decode(plaintext)
            .map_err(|_| RamLfeError::InvalidCanonicalValue("invalid BGV scalar output"))?;
        let (outputs, padding) = slots.split_at(RAM_LFE_V1_MAX_OUTPUTS);
        if padding.iter().fold(0, |bits, value| bits | value) != 0 {
            return Err(RamLfeError::InvalidCanonicalValue(
                "nonzero BGV output padding",
            ));
        }
        let mut values = ClearingArray::<u16, RAM_LFE_V1_MAX_OUTPUTS>::zeroed();
        for (value, &output) in values.iter_mut().zip(outputs) {
            *value = u16::try_from(output).expect("decoded F257 residue fits u16");
        }
        Self::from_scalars(&*values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_fhe::bgv::BgvParameters;

    #[test]
    fn opening_decoder_preserves_trailing_zeros_and_refuses_foreign_or_noncanonical_plaintexts() {
        let profile = |degree, exponent| {
            BgvProfile::new(
                BgvParameters::derive(degree, 257, exponent, (50, 4), (60, 2), 2).unwrap(),
            )
            .unwrap()
        };
        let master = profile(8, 2);
        let precision = master.plaintext_precision(1).unwrap();
        let encoding = SlotEncoding::new(&master, precision).unwrap();
        let mut slots = [0; 128];
        slots[0] = 256;
        slots[62] = 255;
        let plain = encoding.encode(&master, &slots).unwrap();
        let output = RamLfeOrderedOutputV1::from_bgv_plaintext(&master, &plain).unwrap();
        assert_eq!(output.scalars().len(), 64);
        assert_eq!(output.scalars()[0], 256);
        assert_eq!(&output.scalars()[62..], &[255, 0]);
        let small = profile(6, 2);
        assert!(RamLfeOrderedOutputV1::from_bgv_plaintext(&small, &plain).is_err());
        for index in [64, 127] {
            slots[index] = 1;
            let polluted = encoding.encode(&master, &slots).unwrap();
            assert!(RamLfeOrderedOutputV1::from_bgv_plaintext(&master, &polluted).is_err());
            slots[index] = 0;
        }
        let mut coefficients = vec![0; master.degree()];
        coefficients[1] = 1;
        let off_stride = Plaintext::new(&master, precision, coefficients).unwrap();
        assert!(RamLfeOrderedOutputV1::from_bgv_plaintext(&master, &off_stride).is_err());
        let wrong_precision = Plaintext::constant(&master, master.master_plaintext(), 0).unwrap();
        assert!(RamLfeOrderedOutputV1::from_bgv_plaintext(&master, &wrong_precision).is_err());
        let wrong_slots =
            Plaintext::constant(&small, small.plaintext_precision(1).unwrap(), 0).unwrap();
        assert!(RamLfeOrderedOutputV1::from_bgv_plaintext(&small, &wrong_slots).is_err());
    }
}
