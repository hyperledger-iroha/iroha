//! Replay the execution-effects commitment from owned, canonical Norito frames.
//! Usage: FastpqJournalOracle FRAME DIGEST_FILE INPUT_FILE CONTEXT_FILE [--decimal|--retire].
//! INPUT_FILE matches FastpqTapeOracle. CONTEXT_FILE is one TSV row with network,
//! height, entry hash, kind, lane ID and incarnation (both "-" if absent), and
//! data space ID. Standard output records the context, each ordered effect, and
//! the complete tape. Byte strings use lowercase hex. Integers are decimal.

use std::{env, fmt::Write as _, fs, path::Path};

use iroha_crypto::Hash;
use iroha_data_model::asset::AssetId;
use iroha_data_model::fastpq::{
    FastpqExecutionBalanceV1 as Balance, FastpqExecutionEffectCommitmentV1 as Commitment,
    FastpqExecutionEffectContextV1 as Context, FastpqExecutionEffectKindV1 as Operation,
    FastpqExecutionEffectsV1 as Tape, FastpqSourceExecutionKindV1 as Kind,
    FastpqSourceRouteV1 as Route, execution_effects_digest_v1,
};
use norito::{NoritoSerialize, codec::Encode, core::WireLayout};

#[path = "FastpqTapeOracle.rs"]
#[expect(
    dead_code,
    reason = "only the shared capture and fixture helpers are needed"
)]
pub(crate) mod fixtures;
use fixtures::hex;

/// Both transfers in the retained Core entry used one ordinary user leg.
/// Replay the six owned frames in `asset.rs::quantity_authorization_context_owned_reference`.
/// This checks the declared purpose digest, independent of transaction admission.
pub(crate) fn check_direct_transfers(tape: &Tape) {
    let id =
        |b: &Balance| AssetId::with_scope(b.asset.definition.clone(), b.account.clone(), b.scope);
    for effect in &tape.effects {
        let Operation::Transfer(t) = &effect.kind else {
            continue;
        };
        let actor = &t.source.account;
        assert_eq!(
            iroha_data_model::block::proofs::fastpq_authority_digest_v1(actor),
            effect.authority_digest
        );
        let frames = [
            norito::encode_canonical(&("user".to_owned(), Some(actor.clone()))).unwrap(),
            norito::encode_canonical(&(
                "transaction".to_owned(),
                "asset transfer".to_owned(),
                Vec::<u8>::new(),
            ))
            .unwrap(),
            norito::encode_canonical(&("User".to_owned(), Vec::<u8>::new())).unwrap(),
            norito::encode_canonical(&("Enforce".to_owned(), "implicit-receive".to_owned()))
                .unwrap(),
            norito::encode_canonical(actor).unwrap(),
            norito::encode_canonical(&vec![(id(&t.source), id(&t.destination), t.amount.clone())])
                .unwrap(),
        ];
        let mut preimage = b"iroha:fastpq:quantity-authorization:v1\0".to_vec();
        for frame in frames {
            preimage.extend_from_slice(&u64::try_from(frame.len()).unwrap().to_le_bytes());
            preimage.extend_from_slice(&frame);
        }
        assert_eq!(Hash::new(preimage), effect.authorization_context);
    }
}

pub(crate) fn context_line(ctx: Context) -> String {
    let entry = ctx.entry;
    let kind = match entry.execution_kind {
        Kind::ExecutionCall => 0,
        Kind::ProtocolPurpose => 1,
    };
    let (lane, incarnation) = match entry.route {
        Route::Unrouted => ("-".to_owned(), "-".to_owned()),
        Route::Lane(route) => (
            route.lane_id.as_u32().to_string(),
            hex(route.lane_incarnation.as_ref()),
        ),
    };
    format!(
        "{}\t{}\t{}\t{kind}\t{lane}\t{incarnation}\t{}\n",
        hex(ctx.source.network_id.as_bytes()),
        ctx.source.height,
        hex(entry.entry_hash.as_ref()),
        entry.dataspace_id.as_u64()
    )
}

/// Encode bare and framed values independently, including the actual frame header.
pub(crate) fn wire<T: NoritoSerialize>(value: &T) -> (String, Vec<u8>) {
    let body = value.encode();
    let frame = norito::encode_canonical(value).unwrap();
    let payload = norito::canonical_frame_payload::<T>(&frame, WireLayout::Compact.code()).unwrap();
    assert_eq!(payload, body);
    (hex(&body), frame)
}

fn source(context: Hash, count: u32, chain: Hash) -> Hash {
    Hash::new(
        [
            b"fastpq:execution-effects:v1:source|".as_slice(),
            context.as_ref(),
            &count.to_le_bytes(),
            chain.as_ref(),
        ]
        .concat(),
    )
}

/// Compare the owned-frame fold against the borrowed production journal for every
/// prefix, then check the public full-tape digest and the source leaf.
fn journal(tape: &Tape, expected: [u8; 32]) -> String {
    let mut public = Commitment::new(tape.context);
    let (body, frame) = wire(&tape.context);
    let context = Hash::new([b"fastpq:execution-effects:v1:context|".as_slice(), &frame].concat());
    let mut chain = Hash::new(b"fastpq:execution-effects:v1:empty|");
    assert_eq!(public.digest().unwrap(), source(context, 0, chain));
    let mut out = format!(
        "context\t{body}\t{}\t{}\t{}\n",
        hex(&frame),
        hex(context.as_ref()),
        hex(chain.as_ref()),
    );
    for (index, effect) in tape.effects.iter().enumerate() {
        let ordinal = u32::try_from(index).unwrap();
        assert_eq!(effect.ordinal, ordinal);
        let (body, frame) = wire(effect);
        let digest =
            Hash::new([b"fastpq:execution-effects:v1:effect|".as_slice(), &frame].concat());
        chain = Hash::new(
            [
                b"fastpq:execution-effects:v1:step|".as_slice(),
                chain.as_ref(),
                &ordinal.to_le_bytes(),
                digest.as_ref(),
            ]
            .concat(),
        );
        public.append(effect.into()).unwrap();
        let count = ordinal.checked_add(1).unwrap();
        assert_eq!(public.count(), count);
        assert_eq!(public.digest().unwrap(), source(context, count, chain));
        writeln!(
            out,
            "effect\t{ordinal}\t{body}\t{}\t{}\t{}",
            hex(&frame),
            hex(digest.as_ref()),
            hex(chain.as_ref()),
        )
        .unwrap();
    }
    let count = u32::try_from(tape.effects.len()).unwrap();
    let digest = source(context, count, chain);
    assert_eq!(digest, execution_effects_digest_v1(tape).unwrap());
    assert_eq!(<[u8; 32]>::from(digest), expected);
    let (body, frame) = wire(tape);
    writeln!(
        out,
        "tape\t{body}\t{}\t{}",
        hex(&frame),
        hex(digest.as_ref())
    )
    .unwrap();
    out
}

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    assert!(
        matches!(args.len(), 4 | 5),
        "expected FRAME DIGEST_FILE INPUT_FILE CONTEXT_FILE [--decimal|--retire]"
    );
    let (tape, leaf) = fixtures::captured(Path::new(&args[0]), Path::new(&args[1]));
    check_direct_transfers(&tape);
    let (tape, leaf) = match args.get(4) {
        Some(mode) => fixtures::synthetic(&tape, leaf, mode.to_str().unwrap()),
        None => (tape, leaf),
    };
    let trace = journal(&tape, leaf.effects_digest);
    fs::write(&args[2], fixtures::input(&tape)).unwrap();
    fs::write(&args[3], context_line(tape.context)).unwrap();
    print!("{trace}");
}
