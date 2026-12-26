//! Framing of the wallet's multi-chunk digests (CX1az Q1). `domain_digest` hashes its chunks
//! without framing, so `original_digest` (two chunks) and `terms_digest_values` (six chunks)
//! rely on each chunk being one complete canonical Norito frame: its own header and the
//! expected type's canonical padding fix where it ends. These tests pin both production
//! digests against an independently assembled preimage, recover every frame from the bare
//! concatenation without split offsets with exact exhaustion, and show that moving an interior
//! boundary by one byte leaves the concatenation unchanged but makes a typed frame invalid.

use super::*;
use iroha_data_model::{account::AccountId, asset::AssetDefinitionId};
use norito::core::{Header, WireLayout, payload_padding_for_layout};

// The opening frame's type, as `stage_authorized` encodes it.
type OpeningFrame = (
    PrivateSettlementPoolGovernanceV1,
    PrivateSettlementAuditPolicyV1,
);

// Length of the canonical `T` frame at the start of `bytes`, from its own header and `T`'s
// canonical padding only. The frame must decode as `T` and re-encode to the same bytes.
fn typed_frame_len<T>(bytes: &[u8]) -> usize
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    let header = Header::read(bytes).unwrap();
    let padding = payload_padding_for_layout::<T>(WireLayout::from_code(header.layout_code()));
    let len = Header::SIZE + padding + usize::try_from(header.length).unwrap();
    let value = norito::decode_canonical::<T>(&bytes[..len]).unwrap();
    assert_eq!(norito::encode_canonical(&value).unwrap(), &bytes[..len]);
    len
}

fn decodes<T>(bytes: &[u8]) -> bool
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    norito::decode_canonical::<T>(bytes).is_ok()
}

fn reservation_decodes(bytes: &[u8], intent: &PrivateSettlementProofIntentV1) -> bool {
    decode_atomic_private_settlement_reservation_v1(Zeroizing::new(bytes.to_vec()), intent, 0)
        .is_ok()
}

// Length of the reservation frame at the start of `bytes`. Its stored type is private to the
// native codec, so its layout padding is not named here: of the paddings the canonical layout
// can place after the header, exactly one gives a frame that the native typed decoder accepts.
fn reservation_frame_len(bytes: &[u8], intent: &PrivateSettlementProofIntentV1) -> usize {
    let header = Header::read(bytes).unwrap();
    let payload = usize::try_from(header.length).unwrap();
    let paddings = [1_usize, 2, 4, 8, 16, 32, 64]
        .map(|align| (align - Header::SIZE % align) % align)
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    let lengths = paddings
        .into_iter()
        .map(|padding| Header::SIZE + padding + payload)
        .filter(|len| *len <= bytes.len() && reservation_decodes(&bytes[..*len], intent))
        .collect::<Vec<_>>();
    assert_eq!(lengths.len(), 1, "{lengths:?}");
    lengths[0]
}

#[test]
fn original_digest_hashes_two_self_delimiting_canonical_frames() {
    let (intent, _, opening, authorized) = original();
    let (material, _) =
        encode_atomic_private_settlement_reservation_v1(&intent, 0, &authorized).unwrap();
    let opening_bytes =
        norito::encode_canonical(&(opening.governance.clone(), opening.policy.clone())).unwrap();

    // Pin: the production digest equals the hash of an independently assembled preimage.
    let preimage = [
        b"iroha:private-settlement:wallet-original:v1\0".as_slice(),
        material.as_slice(),
        opening_bytes.as_slice(),
    ]
    .concat();
    let expected: Digest32 = *Hash::new(&preimage).as_ref();
    assert_eq!(original_digest(&material, &opening_bytes), expected);

    // Recovery from the concatenation alone, with exact exhaustion.
    let concat = [material.as_slice(), &opening_bytes].concat();
    let first = reservation_frame_len(&concat, &intent);
    let second = typed_frame_len::<OpeningFrame>(&concat[first..]);
    assert_eq!(first + second, concat.len());
    assert_eq!(&concat[..first], material.as_slice());
    assert_eq!(&concat[first..], opening_bytes.as_slice());

    // Moving the boundary by one byte keeps the concatenation but breaks a typed frame.
    for boundary in [first - 1, first + 1] {
        assert!(
            !reservation_decodes(&concat[..boundary], &intent),
            "{boundary}"
        );
        assert!(!decodes::<OpeningFrame>(&concat[boundary..]), "{boundary}");
    }
}

#[test]
fn terms_digest_hashes_six_self_delimiting_canonical_frames() {
    let (_, terms, _, _) = original();
    type Frame = (fn(&[u8]) -> usize, fn(&[u8]) -> bool);
    let frames: [Frame; 6] = [
        (
            typed_frame_len::<AssetDefinitionId>,
            decodes::<AssetDefinitionId>,
        ),
        (typed_frame_len::<AccountId>, decodes::<AccountId>),
        (typed_frame_len::<AccountId>, decodes::<AccountId>),
        (typed_frame_len::<u128>, decodes::<u128>),
        (typed_frame_len::<u128>, decodes::<u128>),
        (typed_frame_len::<Vec<u8>>, decodes::<Vec<u8>>),
    ];
    // Variable-size fixtures: memos of three lengths, with and without a reimbursement.
    for (memo, reimbursement) in [
        (Vec::new(), 0_u128),
        (vec![0x41], 7),
        (vec![0x42; 33], u128::MAX),
    ] {
        let encoded = [
            norito::encode_canonical(&terms.asset).unwrap(),
            norito::encode_canonical(&terms.payer).unwrap(),
            norito::encode_canonical(&terms.recipient).unwrap(),
            norito::encode_canonical(&terms.amount).unwrap(),
            norito::encode_canonical(&reimbursement).unwrap(),
            norito::encode_canonical(&memo).unwrap(),
        ];
        let concat = encoded.concat();

        // Pin: the production digest equals the hash of an independently assembled preimage.
        let preimage = [
            b"iroha:private-settlement:wallet-terms:v1\0".as_slice(),
            concat.as_slice(),
        ]
        .concat();
        let expected: Digest32 = *Hash::new(&preimage).as_ref();
        assert_eq!(
            terms_digest_values(
                &terms.asset,
                &terms.payer,
                &terms.recipient,
                terms.amount,
                reimbursement,
                &memo,
            )
            .unwrap(),
            expected
        );

        // Recovery from the concatenation alone, with exact exhaustion.
        let mut boundaries = Vec::new();
        let mut offset = 0;
        for ((frame_len, _), expected) in frames.iter().zip(&encoded) {
            let len = frame_len(&concat[offset..]);
            assert_eq!(&concat[offset..offset + len], expected.as_slice());
            offset += len;
            boundaries.push(offset);
        }
        assert_eq!(offset, concat.len());

        // Moving any interior boundary by one byte keeps the concatenation but breaks the
        // typed frame on each side of it.
        for (index, boundary) in boundaries[..5].iter().enumerate() {
            let start = if index == 0 { 0 } else { boundaries[index - 1] };
            let end = boundaries[index + 1];
            let (_, before) = frames[index];
            let (_, after) = frames[index + 1];
            for moved in [boundary - 1, boundary + 1] {
                assert!(!before(&concat[start..moved]), "{index} {moved}");
                assert!(!after(&concat[moved..end]), "{index} {moved}");
            }
        }
    }
}
