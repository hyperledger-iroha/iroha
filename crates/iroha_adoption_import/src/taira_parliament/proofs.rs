//! Exact keyed-state responses. The canonical selector digests were
//! obtained independently from the accepted proposals, assignments, closure
//! scopes, native destination encoding and published wallet registration. No response chooses its own keys.

use iroha_data_model::sumeragi_finality::KeyedStateRowsV1;
use sha2::{Digest, Sha256};

/// Failure to authenticate a retained native lookup response.
#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProofError {
    /// A frame was not the independently selected predecessor original.
    #[error("historical frame differs from the original")]
    Original,
    /// A canonical Norito frame did not round trip.
    #[error("malformed historical frame")]
    Frame,
    /// Snapshot, block, schema or height differs from the authenticated cut.
    #[error("different Taira checkpoint or schema")]
    Anchor,
    /// A key, row order, selection or batch count differs.
    #[error("different historical positions")]
    Selection,
    /// An independently selected value or absence was not proven.
    #[error("historical lookup failed")]
    Witness,
}
use ProofError as Error;
type Result<T> = std::result::Result<T, ProofError>;

pub(super) const SCHEMA: &str = "98ffd4857dce82ba4ee9b6b9e5e4a36c9c56a0910e4a745032b7bb4ac6dd6092";
pub(super) const BLOCK: &str = "f8368f116da0a56f404a7252cd5590a3d43383c3d864c7c7fc2001cbaacf0dc7";
pub(super) const SUCCESSOR: &str =
    "0bfd73c1fd2d38dcbd289a2bb52bca0df8d57b7ce5daf8939d538cfe21e06e15";
pub(super) const EXECUTED: &str =
    "8ea77deb805d876cfbf4e1e5f4bfdded53b3056d1526274f88d96a159b99f401";
pub(super) const NEXT_EXECUTED: &str =
    "3bbf4e83b95c8bb151e6aa015082132d8a78a1e31f5f56f12ac26f237a5235b9";
pub(super) const PUBLISHED: &str =
    "5bfb8016b5a44164e2f499f88000f87226226e7dc2573b09b83b1e8f44823bb8";

pub(super) struct Batch {
    size: usize,
    wire: &'static str,
    selectors: &'static str,
    count: usize,
    absent: &'static [usize],
    height: u64,
}

pub(super) const PARLIAMENT: Batch = Batch {
    size: 225_971,
    wire: "6e85553d96be09e874f2bbd9ab7a00d6cb39e14092143d7a9f2613936140bc07",
    selectors: "88c769da895bcf50d631cfc8ad315889817411a3d091a41ffb4ed672868744bc",
    count: 17,
    absent: &[4, 5],
    height: 22_411,
};

pub(super) const SCCP: Batch = Batch {
    size: 87_751,
    wire: "9cba69b03a9f7e0f362ec9dcf8fe839048ac42196ca193061da1d8dc07b97620",
    selectors: "04cde32fd57c26594736a40b815d90f51721d28d642d294a63baf3ea20e643fb",
    count: 8,
    // The original request used the raw word. Its absence proves nothing
    // about the correctly encoded table key, checked separately below.
    absent: &[1],
    height: 22_411,
};

pub(super) const DESTINATION: Batch = Batch {
    size: 1_533,
    wire: "c06be2d641d1438d84f63a80f0d7773f180c11904b5c1600a75818c461080bda",
    selectors: "6f15d422b9b04e31abba1ab02dc046f0e246b25ad7b99f35b0b35378b980d3db",
    count: 1,
    absent: &[],
    height: 22_412,
};

// Predicted from the H21670..=22412 suffix before opening the new row.
pub(super) const TIP_CLIENT: &str =
    "b63590f957f71491463cd2092d90036c6e2ce34bdb5bac3313eac044ba7f621d";

// Independent full 22,412 lookup. The selectors are the union of the
// 17 original Parliament positions and seven effective SCCP positions.
pub(super) const TIP: Batch = Batch {
    size: 236_981,
    wire: "2148bdfc1daf217a7c4560a03642381d27abfb3ef60b19ec61bb945e05ab040f",
    selectors: "013013ccbce4693d3375ec5e8b850bcb47ad84a69cfd63a091259e5e48911446",
    count: 24,
    absent: &[4, 5],
    height: 22_412,
};

pub(super) const WALLET: Batch = Batch {
    size: 482_086,
    wire: "632b3c510dbcdc33238dec2b5d7d6d48e696cef1c09a2197a3d5fdf3b8c32c51",
    selectors: "80a821c110475dd4e05a4ab56cbc6351aace33c34cd0e697d026a092a7de0dc1",
    count: 2,
    absent: &[],
    height: 22_412,
};

// check_successor.py verifies this execution root against the signed
// 22412 -> 22413 NPoS continuation. It is not a published snapshot root.
const HEAD_BLOCK: &str = "db774d4162180e1b51618908f5d32f60b82f67458d8467ea323d6b89a7696a0f";
const HEAD_EXECUTED: &str = "6ada12b489a217ec0f7647f5a8f8e37fbc88a932d2c94e1c9c53aad0927aa7eb";
// Predicted independently by the original H21670..=22413 suffix.
pub(super) const HEAD_CLIENT: &str =
    "429663af8500ba4ad1427e18ca126c3258b1addc42737941bcc7947f1a74e5df";
pub(super) const HEAD: Batch = Batch {
    height: 22_413,
    wire: "3c59949c34190671a10a8b4907a83df7a7a918e5775333da59a1b418288d55f6",
    ..TIP
};
pub(super) const HEAD_WALLET: Batch = Batch {
    height: 22_413,
    wire: "cbde1392b8508237b60582958875e1d6f745cf9143e3f20a27f4d503cac49c29",
    ..WALLET
};

// The first certificate following the retained 22413 snapshot. Only
// execution witnesses at 22414 may be checked against this new root.
const FOLLOWING_BLOCK: &str = "9ddd2a77461a0f26205835c0766059191e63d364bc2518ab151addc36c78b36d";
const FOLLOWING_EXECUTED: &str = "f636f2cfbdab505463eee1b9ba2c5bc9f39964a9b6475e6eecb6a7664bb816e3";
pub(super) const FOLLOWING_CLIENT: &str =
    "7b193ae8cdeaffe5820dc9decd3772b4bf758771ab717c4d33394943902f68c3";
pub(super) const FOLLOWING: Batch = Batch {
    height: 22_414,
    wire: "8ac2fa8406dd355174a608220679421b07f59a7fbd03c87d38df64b53c5e445d",
    ..TIP
};
pub(super) const FOLLOWING_WALLET: Batch = Batch {
    height: 22_414,
    wire: "d29273de49bd3c467a865cc29cd320ca10bf145211d8eb216ed8761ece5f50e8",
    ..WALLET
};

// First subsequent TON update in a distinct stake-unlock window.
const LAST_BLOCK: &str = "01df02d01368788884909ba5047c98d946c870e8984024640de6d57a9a28652b";
const LAST_EXECUTED: &str = "a9bc38b94cf38403019f05220d6b6f8e9064a055f3da8e4de1a3e36ed10bc27a";
pub(super) const LAST_CLIENT: &str =
    "4afbad7ab8e5335049ed429fb573e28b37986d6bcdfe1e2a46ea4c7769406f74";
pub(super) const LAST: Batch = Batch {
    height: 22_415,
    wire: "bc53dad0810c7be0b13a8463db738790f16b60b5f4c6a6d5b1ae7ec0d075037e",
    ..TIP
};
pub(super) const LAST_WALLET: Batch = Batch {
    height: 22_415,
    wire: "2b52cd41aafd0add4f4e15fd6f77406a73479ee79743f63ff882dcd0881a02db",
    ..WALLET
};

// Separate contemporaneous projections. The 22416 snapshot has a different,
// post-publication root authenticated by the 22417 successor. Only the
// original 22416 execution decision can authenticate these six witnesses.
const DONOR_BLOCK: &str = "00a7e0718e9e806779310d3d4457d75b3b384ccd307df29246102b67804fc5bb";
const DONOR_EXECUTED: &str = "dcaed560b720f49f32c426812f0f88ab644e81f22104bb7bd5142a3fb91e46f9";
pub(super) const DONOR_POLICY: Batch = Batch {
    height: 22_416,
    size: 43_185,
    wire: "b230b93b344625c68b2291915fcc31968efff16fb79863b0a1f341993cf6d5d7",
    selectors: "de2bd1de15b30190dfec2452cb08a6fd0b3c2684c69df2fe301e3ef03401a190",
    count: 2,
    absent: &[],
};
pub(super) const DONOR_TON: Batch = Batch {
    height: 22_416,
    size: 16_372,
    wire: "2c03a0aa0c457e30e3553ab89b3ed1c3136bc15a6623b3b8f505a30c5969ac18",
    selectors: "ef7522477b57af958eb12b1284c54c796aca6730b4eda47d607188d70428d6cb",
    count: 4,
    absent: &[],
};

impl Batch {
    pub(super) fn authenticate(&self, original: &[u8]) -> Result<KeyedStateRowsV1> {
        if original.len() != self.size || hex::encode(Sha256::digest(original)) != self.wire {
            return Err(Error::Original);
        }
        let proof: KeyedStateRowsV1 = norito::decode_canonical_with_limits(
            original,
            norito::canonical_decode_limits(self.size),
        )
        .map_err(|_| Error::Frame)?;
        if norito::encode_canonical(&proof).map_err(|_| Error::Frame)? != original {
            return Err(Error::Frame);
        }
        self.check(&proof)?;
        Ok(proof)
    }

    pub(super) fn check(&self, proof: &KeyedStateRowsV1) -> Result<()> {
        let (header, executed) = match self.height {
            22_411 => (BLOCK, EXECUTED),
            22_412 => (SUCCESSOR, NEXT_EXECUTED),
            22_413 => (HEAD_BLOCK, HEAD_EXECUTED),
            22_414 => (FOLLOWING_BLOCK, FOLLOWING_EXECUTED),
            22_415 => (LAST_BLOCK, LAST_EXECUTED),
            22_416 => (DONOR_BLOCK, DONOR_EXECUTED),
            _ => return Err(Error::Anchor),
        };
        if proof.height != self.height
            || hex::encode(proof.block_hash.as_ref()) != header
            || hex::encode(proof.schema_hash) != SCHEMA
        {
            return Err(Error::Anchor);
        }
        if proof.rows.len() != self.count
            || proof
                .rows
                .windows(2)
                .any(|p| p[0].position >= p[1].position)
        {
            return Err(Error::Selection);
        }
        let mut selectors = Sha256::new();
        let mut root = [0_u8; 32];
        hex::decode_to_slice(executed, &mut root).map_err(|_| Error::Anchor)?;
        for (i, row) in proof.rows.iter().enumerate() {
            for part in [row.position.table.as_bytes(), row.position.key.as_slice()] {
                let len = u32::try_from(part.len()).map_err(|_| Error::Selection)?;
                selectors.update(len.to_be_bytes());
                selectors.update(part);
            }
            if row.value.is_none() != self.absent.contains(&i)
                || !row.witness.verify(
                    &proof.schema_hash,
                    &root,
                    &row.position,
                    row.value.as_deref(),
                )
            {
                return Err(Error::Witness);
            }
        }
        if hex::encode(selectors.finalize()) != self.selectors {
            return Err(Error::Selection);
        }
        Ok(())
    }
}
