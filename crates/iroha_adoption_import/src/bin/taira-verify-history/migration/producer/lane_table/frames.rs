//! Verify the committed frames of one original lane incarnation.
//!
//! The certificate container of these frames is retired: its aggregate signature has a
//! fixed width of 96 bytes. What the committee signed is unchanged, so every check here
//! uses the original preimages and the current signature code. Transactions stay opaque.
//! Their certified hashes prove their bytes, and no old account ID is ever decoded.

use iroha_crypto::{
    Algorithm, BlsNormalPopVerifiedKey, Hash, HashOf,
    bls::consensus::{self, ConsensusDigest},
};
use iroha_data_model::{
    block::BlockHeader,
    parameter::system::SumeragiParameters,
    sumeragi_finality::ChainParamsRecord,
    sumeragi_lanes::{
        SumeragiFixedLane, SumeragiLaneMember, SumeragiLanePolicy, SumeragiLaneRecord,
    },
    transaction::TransactionEntrypoint,
};
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_sumeragi::availability::DataAvailabilityLayout;
use norito::codec::Encode as _;

pub(super) type Checked<T> = Result<T, String>;
pub(super) type Digest = [u8; 32];
const MAX_FRAME: usize = 64 << 20;
const FRAME_NAME: &str = "iroha_core::sumeragi::lanes::LaneRecord";
const COMMIT: u8 = 3;

/// The fields that a lane incarnation fixes at creation, in their signed order.
pub(super) type Created = (
    LaneId,
    DataSpaceId,
    Digest,
    SumeragiParameters,
    DataAvailabilityLayout,
    Vec<SumeragiLaneMember>,
    u64,
    u64,
);

pub(super) fn recorded(record: &SumeragiLaneRecord) -> Created {
    (
        record.lane,
        record.dataspace,
        record.incarnation,
        record.params.clone(),
        record.da_layout,
        record.committee.clone(),
        record.created_at,
        record.active_from,
    )
}

/// The record that `policy` created for its fixed lane `lane` at `height`.
pub(super) fn listed(
    policy: &SumeragiLanePolicy,
    lane: LaneId,
    incarnation: Digest,
    height: u64,
) -> Option<Created> {
    let fixed: &SumeragiFixedLane = policy.fixed.iter().find(|fixed| fixed.lane == lane)?;
    Some((
        lane,
        fixed.dataspace,
        incarnation,
        policy.lane_params.clone(),
        policy.da_layout,
        fixed.committee.clone(),
        height,
        height.checked_add(2)?,
    ))
}

fn hash(parts: &[&[u8]]) -> Digest {
    Hash::new(parts.concat()).into()
}

/// The first height of `heights` that, with a creation counter below `counters`, gives an
/// incarnation of `lane` its identity.
pub(super) fn created_at(
    network: &Digest,
    (lane, dataspace, incarnation): (LaneId, DataSpaceId, Digest),
    mut heights: std::ops::RangeInclusive<u64>,
    counters: u64,
) -> Option<u64> {
    heights.find(|height| {
        (0..counters).any(|counter| {
            hash(&[
                b"iroha/sumeragi/lane/incarnation/v1",
                network,
                &lane.as_u32().to_be_bytes(),
                &dataspace.as_u64().to_be_bytes(),
                &height.to_be_bytes(),
                &counter.to_be_bytes(),
            ]) == incarnation
        })
    })
}

/// Everything that a frame's signatures bind besides its own height and content.
pub(super) struct Identity {
    pub(super) instance: Digest,
    pub(super) genesis: Digest,
    /// Result of the lane's genesis and context of its only epoch.
    pub(super) context: Digest,
    pub(super) committee: Digest,
    keys: Vec<BlsNormalPopVerifiedKey>,
    params: ChainParamsRecord,
}

fn key_bytes(key: &[u8]) -> Checked<Vec<u8>> {
    let mut out = u16::try_from(key.len())
        .map_err(|_| "consensus key is too long")?
        .to_be_bytes()
        .to_vec();
    out.extend(key);
    Ok(out)
}

impl Identity {
    pub(super) fn new(network: &Digest, chain: &str, created: &Created) -> Checked<Self> {
        let lane = created.0.as_u32().to_be_bytes();
        let genesis = hash(&[
            b"iroha/sumeragi/lane/genesis/v1",
            network,
            &lane,
            &created.2,
        ]);
        let instance = hash(&[
            b"sumeragi/instance",
            &genesis,
            chain.as_bytes(),
            &[2],
            &lane,
        ]);
        let context = hash(&[b"iroha/sumeragi/lane/genesis-result/v1", &created.encode()]);
        let mut keys = Vec::new();
        let mut raw = Vec::new();
        for member in &created.5 {
            let key = member.peer.public_key();
            if key.algorithm() != Algorithm::BlsNormal {
                return Err("an original lane committee has another key type".into());
            }
            raw.push(key.to_bytes().1.to_vec());
            keys.push(
                BlsNormalPopVerifiedKey::new(key, &member.pop)
                    .map_err(|error| format!("proof of possession: {error}"))?,
            );
        }
        if keys.len() < 4 || !raw.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err("an original lane committee is too small or out of order".into());
        }
        let count = u32::try_from(keys.len()).map_err(|_| "committee size")?;
        let mut committee = [b"sumeragi/committee".as_slice(), &count.to_be_bytes()].concat();
        for key in &raw {
            committee.extend(key_bytes(key)?);
        }
        Ok(Self {
            instance,
            genesis,
            context,
            committee: hash(&[&committee]),
            keys,
            params: ChainParamsRecord::from_parameters(&created.3),
        })
    }

    fn quorum(&self) -> usize {
        self.keys.len() - (self.keys.len() - 1) / 3
    }
}

/// The verified content of one frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Frame {
    pub(super) height: u64,
    pub(super) hash: Digest,
    pub(super) result: Digest,
    pub(super) anchor: u64,
    /// View and number of signers of this seat's certificate. Seats may differ here.
    pub(super) view: u64,
    pub(super) signers: usize,
    pub(super) transactions: Vec<Digest>,
}

/// A strict reader over one level of the original bare encoding.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Checked<&'a [u8]> {
        let (head, rest) = self
            .0
            .split_at_checked(count)
            .ok_or("truncated lane frame")?;
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Checked<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("exact length"))
    }

    fn field(&mut self) -> Checked<&'a [u8]> {
        let mut size = 0u64;
        for shift in (0..56).step_by(7) {
            let [byte] = self.array()?;
            size |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                if byte == 0 && shift != 0 {
                    return Err("a length has more than one encoding".into());
                }
                return self.take(usize::try_from(size).map_err(|_| "length overflow")?);
            }
        }
        Err("length overflow".into())
    }

    fn end(&self) -> Checked<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err("trailing bytes in a lane frame".into())
        }
    }
}

/// Split a structure into exactly `N` fields.
fn fields<const N: usize>(bytes: &[u8]) -> Checked<[&[u8]; N]> {
    let mut reader = Reader(bytes);
    let mut out = [&bytes[..0]; N];
    for slot in &mut out {
        *slot = reader.field()?;
    }
    reader.end()?;
    Ok(out)
}

fn exact<const N: usize>(bytes: &[u8]) -> Checked<[u8; N]> {
    bytes
        .try_into()
        .map_err(|_| "a fixed field has another size".into())
}

fn number(bytes: &[u8]) -> Checked<u64> {
    exact(bytes).map(u64::from_le_bytes)
}

fn small(bytes: &[u8]) -> Checked<u32> {
    exact(bytes).map(u32::from_le_bytes)
}

fn digest(bytes: &[u8]) -> Checked<Digest> {
    let [inner] = fields(bytes)?;
    exact(inner)
}

/// A byte string with its own 64-bit length.
fn string(bytes: &[u8]) -> Checked<&[u8]> {
    let mut reader = Reader(bytes);
    let size = u64::from_le_bytes(reader.array()?);
    let value = reader.take(usize::try_from(size).map_err(|_| "length overflow")?)?;
    reader.end()?;
    Ok(value)
}

fn sequence(bytes: &[u8]) -> Checked<Vec<&[u8]>> {
    let mut reader = Reader(bytes);
    let count = u64::from_le_bytes(reader.array()?);
    let mut out = Vec::new();
    for _ in 0..count {
        out.push(reader.field()?);
    }
    reader.end()?;
    Ok(out)
}

struct Header<'a> {
    epoch: &'a [u8],
    parent: Digest,
    parent_result: Digest,
    hash: Digest,
    payload: Digest,
    availability: Digest,
    view: u64,
}

fn header<'a>(
    identity: &Identity,
    height: u64,
    payload: usize,
    bytes: &'a [u8],
) -> Checked<Header<'a>> {
    let [
        instance,
        epoch,
        at,
        view,
        parent,
        parent_result,
        content,
        table,
        size,
        proposer,
        skipped,
        control,
    ] = fields(bytes)?;
    let [number_of_epoch, context] = fields(epoch)?;
    if digest(instance)? != identity.instance {
        return Err("another lane instance".into());
    }
    if number(number_of_epoch)? != 0 || digest(context)? != identity.context {
        return Err("another epoch context than the lane's record gives".into());
    }
    if number(at)? != height || small(size)? as usize != payload {
        return Err("height or payload size differs".into());
    }
    if small(proposer)? as usize >= identity.keys.len() {
        return Err("the proposer is no committee member".into());
    }
    let header = Header {
        epoch,
        parent: digest(parent)?,
        parent_result: digest(parent_result)?,
        hash: [0; 32],
        payload: digest(content)?,
        availability: digest(table)?,
        view: number(view)?,
    };
    let mut image = b"sumeragi/block".to_vec();
    image.extend(identity.instance);
    image.extend(0u64.to_be_bytes());
    image.extend(identity.context);
    image.extend(height.to_be_bytes());
    image.extend(header.view.to_be_bytes());
    for part in [
        &header.parent,
        &header.parent_result,
        &header.payload,
        &header.availability,
    ] {
        image.extend(part);
    }
    image.extend(small(size)?.to_be_bytes());
    image.extend(small(proposer)?.to_be_bytes());
    let skipped = sequence(skipped)?;
    image.extend(
        u32::try_from(skipped.len())
            .map_err(|_| "count")?
            .to_be_bytes(),
    );
    for key in skipped {
        let [key] = fields(key)?;
        image.extend(key_bytes(string(key)?)?);
    }
    let control = string(control)?;
    image.extend(
        u32::try_from(control.len())
            .map_err(|_| "size")?
            .to_be_bytes(),
    );
    image.extend(control);
    Ok(Header {
        hash: hash(&[&image]),
        ..header
    })
}

/// Check the certificate: a Commit vote of at least a quorum for this block and result.
fn certificate(
    identity: &Identity,
    height: u64,
    header: &Header<'_>,
    bytes: &[u8],
) -> Checked<(Digest, u64, usize)> {
    let [
        kind,
        instance,
        epoch,
        at,
        view,
        block,
        result,
        signers,
        signature,
    ] = fields(bytes)?;
    let view = number(view)?;
    if small(kind)? != 1
        || digest(instance)? != identity.instance
        || epoch != header.epoch
        || number(at)? != height
        || view < header.view
        || digest(block)? != header.hash
    {
        return Err("the certificate is for another vote".into());
    }
    let [bitmap] = fields(signers)?;
    let bitmap = string(bitmap)?;
    if bitmap.len() != identity.keys.len().div_ceil(8) {
        return Err("the signer set has another size".into());
    }
    let mut chosen = Vec::new();
    for (index, byte) in bitmap.iter().enumerate() {
        for bit in (0..8).filter(|bit| byte >> bit & 1 == 1) {
            chosen.push(
                identity
                    .keys
                    .get(index * 8 + bit)
                    .ok_or("a signer is no committee member")?,
            );
        }
    }
    if chosen.len() < identity.quorum() {
        return Err(format!(
            "{} of {} signers are no quorum",
            chosen.len(),
            identity.keys.len()
        ));
    }
    let result = digest(result)?;
    let mut vote = b"sumeragi/sig".to_vec();
    vote.push(COMMIT);
    vote.extend(identity.instance);
    vote.extend(0u64.to_be_bytes());
    vote.extend(identity.context);
    vote.extend(height.to_be_bytes());
    vote.extend(view.to_be_bytes());
    vote.extend(header.hash);
    vote.extend(result);
    let message = ConsensusDigest::from_preimage(&vote).ok_or("not a consensus vote")?;
    let [signature] = fields(signature)?;
    if !consensus::verify_fast_aggregate(&chosen, &message, &exact(signature)?) {
        return Err("the committee's signature is not valid".into());
    }
    Ok((result, view, chosen.len()))
}

/// The result that the committee certifies, as the original release computed it.
#[derive(norito::Encode)]
struct Certified {
    anchor_height: u64,
    anchor_hash: HashOf<BlockHeader>,
    transactions: Vec<HashOf<TransactionEntrypoint>>,
    payload_bytes: u64,
    next_committee: Digest,
    next_params: ChainParamsRecord,
}

pub(super) fn certified(
    identity: &Identity,
    (anchor_height, anchor_hash): (u64, Digest),
    transactions: &[Digest],
    payload: usize,
) -> Digest {
    let content = Certified {
        anchor_height,
        anchor_hash: HashOf::from_untyped_unchecked(Hash::prehashed(anchor_hash)),
        transactions: transactions
            .iter()
            .map(|hash| HashOf::from_untyped_unchecked(Hash::prehashed(*hash)))
            .collect(),
        payload_bytes: payload as u64,
        next_committee: identity.committee,
        next_params: identity.params.clone(),
    };
    hash(&[b"iroha/sumeragi/lane/result/v1", &content.encode()])
}

struct Batch {
    anchor: u64,
    anchor_hash: Digest,
    transactions: Vec<Digest>,
}

/// Hash of one external transaction: its kind, then the signed payload with its length.
/// The length is taken from the frame, so no byte is written anew.
fn transaction(entry: &[u8]) -> Checked<Digest> {
    let mut reader = Reader(entry);
    let kind: [u8; 4] = reader.array()?;
    if u32::from_le_bytes(kind) != 0 {
        return Err("a lane entry is no external transaction".into());
    }
    let signed = reader.field()?;
    reader.end()?;
    let mut rest = Reader(signed);
    rest.field()?; // the signature, which the entrypoint hash does not cover
    let from = rest.0;
    rest.field()?;
    let body = &from[..from.len() - rest.0.len()];
    rest.field()?; // further signatures of a multisig account
    rest.end()?;
    Ok(hash(&[&kind, body]))
}

fn batch(payload: &[u8]) -> Checked<Batch> {
    let [anchor, anchor_hash, transactions] = fields(payload)?;
    Ok(Batch {
        anchor: number(anchor)?,
        anchor_hash: exact(anchor_hash)?,
        transactions: sequence(transactions)?
            .into_iter()
            .map(transaction)
            .collect::<Checked<_>>()?,
    })
}

/// Bind the availability table to the header. Its author signatures are not checked: the
/// payload itself is present and its hash is in the certified header.
fn availability(header: &Header<'_>, table: &[u8]) -> Checked<()> {
    let count: [u8; 4] = exact(table.get(..4).ok_or("truncated availability table")?)?;
    let chunks = u32::from_be_bytes(count) as usize;
    let size = |unit: usize, fixed: usize| {
        chunks
            .checked_mul(unit)
            .and_then(|bytes| bytes.checked_add(fixed))
    };
    let content = size(32, 4)
        .filter(|_| chunks != 0 && size(128, 100) == Some(table.len()))
        .and_then(|end| table.get(..end))
        .ok_or("the availability table has another shape")?;
    if hash(&[b"sumeragi/availability/content", content]) != header.availability {
        return Err("the availability table differs from the header".into());
    }
    Ok(())
}

fn payload_of(frame: &[u8]) -> Checked<&[u8]> {
    let mut reader = Reader(frame);
    let [magic, version, schema] = [reader.take(4)?, reader.take(2)?, reader.take(16)?];
    let [compression] = reader.array()?;
    let size = u64::from_le_bytes(reader.array()?);
    let checksum = u64::from_le_bytes(reader.array()?);
    let [layout] = reader.array()?;
    if magic != b"NRT0"
        || version != [0, 0]
        || schema != norito::core::schema_hash_for_name(FRAME_NAME)
        || compression != 0
        || layout != norito::core::WireLayout::Compact.code()
        || size != reader.0.len() as u64
        || checksum != norito::crc64_fallback(reader.0)
    {
        return Err("not one complete original lane frame".into());
    }
    Ok(reader.0)
}

/// Verify frame `height` as the successor of `parent`.
///
/// `global` gives the authenticated hash of an original global block, up to the cut.
pub(super) fn verify(
    identity: &Identity,
    parent: Option<&Frame>,
    bytes: &[u8],
    global: &dyn Fn(u64) -> Option<Digest>,
) -> Checked<Frame> {
    if bytes.len() > MAX_FRAME {
        return Err("a lane frame is too large".into());
    }
    let (height, hash_before, result_before, anchor_before) = parent
        .map_or((1, identity.genesis, identity.context, 0), |parent| {
            (parent.height + 1, parent.hash, parent.result, parent.anchor)
        });
    let [head, table, content, commit] = fields(payload_of(bytes)?)?;
    let content = string(content)?;
    let header = header(identity, height, content.len(), head)?;
    if header.parent != hash_before || header.parent_result != result_before {
        return Err("the frame does not follow its parent".into());
    }
    if hash(&[b"sumeragi/payload", content]) != header.payload {
        return Err("the payload differs from the header".into());
    }
    availability(&header, string(table)?)?;
    let (result, view, signers) = certificate(identity, height, &header, commit)?;
    let batch = batch(content)?;
    if batch.anchor < anchor_before || global(batch.anchor) != Some(batch.anchor_hash) {
        return Err(format!(
            "anchor {} is not an original global block at or before the cut",
            batch.anchor
        ));
    }
    let expected = certified(
        identity,
        (batch.anchor, batch.anchor_hash),
        &batch.transactions,
        content.len(),
    );
    if expected != result {
        return Err("the certified result does not follow from the payload".into());
    }
    Ok(Frame {
        height,
        hash: header.hash,
        result,
        anchor: batch.anchor,
        view,
        signers,
        transactions: batch.transactions,
    })
}
