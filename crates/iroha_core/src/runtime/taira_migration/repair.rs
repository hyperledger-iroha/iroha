//! Authenticate one immutable deployment receipt at 10,471. Its signed grant
//! payload uses the predecessor account encoding. Never interpret or install
//! those grants here. No other certificate, version or instruction is accepted.
use super::{
    ChangeSetV1, Digest, NetworkId, PublicKey, REPAIR_PARENT, REPAIRED, RootScopeV1,
    SelectionTransitionV1, Sha256, Signature, TAIRA_NETWORK_ID_V1, pin,
};
use iroha_data_model::runtime::sorafs_repair::SORAFS_REPAIR_SIGNATURE_DOMAIN_V1;
use iroha_model_base::chain::ChainId;
use norito::core as codec;

const RECEIPT: &str = "584a8f2673a7804a0e7da8384b1e1bc12a0d3beea001130c19c6bb33e0295fc3";
const CHANGE: &str = "6d97d5a4192a292e816749a1555b555daff5876b2d0441e8c7c06410281fba35";
const PARENT_CORE: &str = "335a624f5b7a74433880091013a5081ae2f59d03ecb4c28ecc7d1c02f8eed345";
const PARENT_RESULT: &str = "6f23f32c8820948801a7fba27dd3c0f8d8542ca3abb8ea4ca66166eca4cf5bcc";
const GRANT: &str = "77f8dfa152e841fa8ea3c42a18bbe0953b999132942afc504796bf88d67e80a5";
// Original single-plan frame supplied by the reviewed December codec. This
// header, including its checksum, is part of every validator's signed bytes.
const HEADER: &str =
    "4e5254300000427a70214986fb62844356539d9af4f7003aee000000000000bc130864abc1a71302";
const PLAN: &str = "69465f9741973119e13ee0b94afa9c2fa12ba4d48e6cc370d544bd2e15119184";
// Committed timestamp of archived block 10,471. Never consult a wall clock.
const AT_MS: u64 = 1_794_054_860_464;

fn field<'a>(source: &mut &'a [u8]) -> Result<&'a [u8], String> {
    let (len, skip) = codec::inspect_len_from_slice(source).map_err(|e| e.to_string())?;
    let (value, tail) = source
        .get(skip..)
        .and_then(|s| s.split_at_checked(len))
        .ok_or("truncated Taira repair record")?;
    *source = tail;
    Ok(value)
}

// These fields used the fixed-width byte-array representation.
fn commitment(source: &mut &[u8]) -> Result<[u8; 32], String> {
    field(source)?
        .try_into()
        .map_err(|_| "bad Taira repair commitment".into())
}

pub(super) fn verify(raw: &[u8], committee: &[PublicKey; 4]) -> Result<(), String> {
    if raw.len() != 61_839 || <[u8; 32]>::from(Sha256::digest(raw)) != pin(RECEIPT) {
        return Err("wrong original Taira repair receipt".into());
    }
    let _flags = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
    let mut cert = &raw[codec::Header::SIZE..];
    let mut body = field(&mut cert)?;
    let mut plan = hex::decode(HEADER).expect("original plan header");
    plan.extend_from_slice(body);
    if <[u8; 32]>::from(Sha256::digest(&plan)) != pin(PLAN) {
        return Err("wrong signed Taira repair plan".into());
    }
    macro_rules! take {
        ($input:ident,$ty:ty) => {{
            let bytes = field(&mut $input)?;
            let (value, n) =
                codec::decode_field_canonical::<$ty>(bytes).map_err(|e| e.to_string())?;
            if n != bytes.len() {
                return Err("trailing Taira repair field".into());
            }
            value
        }};
    }
    let signatures = take!(cert, [Signature; 4]);
    let version = take!(body, u16);
    let chain = take!(body, ChainId);
    let network = take!(body, NetworkId);
    let operation = commitment(&mut body)?;
    let height = take!(body, u64);
    let core = commitment(&mut body)?;
    let result = commitment(&mut body)?;
    let change = take!(body, ChangeSetV1);
    let roster = take!(body, [PublicKey; 4]);
    let expires = take!(body, u64);
    let evidence = [
        commitment(&mut body)?,
        commitment(&mut body)?,
        commitment(&mut body)?,
    ];
    let grants = field(&mut body)?;
    if !body.is_empty()
        || !cert.is_empty()
        || version != 1
        || chain.to_string() != "fc56984b-2be7-431d-840e-21514d1883f0"
        || network.as_bytes() != &TAIRA_NETWORK_ID_V1
        || operation == [0; 32]
        || height != 10_470
        || core != pin(PARENT_CORE)
        || result != pin(PARENT_RESULT)
        || &roster != committee
        || expires < AT_MS
        || evidence.contains(&[0; 32])
        || <[u8; 32]>::from(Sha256::digest(grants)) != pin(GRANT)
        || change.network != network
        || change.effective_height != 10_471
        || change.root != RootScopeV1::Universal
        || change.id().map_err(|e| e.to_string())?.0 != pin(CHANGE)
        || change.predecessor.0 != pin(REPAIR_PARENT)
        || change.successor.0 != pin(REPAIRED)
        || change
            .transitions
            .iter()
            .any(|s| matches!(s, SelectionTransitionV1::SetServicesProfile(_)))
    {
        return Err("invalid original Taira repair provenance".into());
    }
    let mut message = SORAFS_REPAIR_SIGNATURE_DOMAIN_V1.to_vec();
    message.extend_from_slice(&plan);
    for (signature, key) in signatures.iter().zip(committee) {
        signature
            .verify(key, &message)
            .map_err(|_| "invalid original Taira repair signature")?;
    }
    Ok(())
}
