//! Public readback of published Taikai media.
//!
//! An operator serves the signed evidence and the retained shards of each fragment.
//! None of it is trusted: a viewer checks the publisher's signature, the manifest
//! and every shard commitment before it uses a byte.

use norito::{NoritoDeserialize, NoritoSchema, NoritoSerialize};

/// Most fragments returned by one index page.
pub const TAIKAI_FRAGMENT_PAGE_MAX: u32 = 64;
/// Largest encoded index page. The server ends a page early instead of exceeding it.
pub const TAIKAI_FRAGMENT_PAGE_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Evidence of one published fragment.
#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::da::taikai::TaikaiFragmentV1")]
pub struct TaikaiFragmentV1 {
    /// Position in the stream's DA order, shared by all renditions.
    pub sequence: u64,
    /// Canonical `DaManifestV1` with every shard commitment.
    pub manifest: Vec<u8>,
    /// Canonical `TaikaiSegmentEnvelopeV1`.
    pub envelope: Vec<u8>,
    /// Publisher-signed `TaikaiSegmentSigningManifestV1`.
    pub signing_manifest: Vec<u8>,
}

/// Published fragments of one stream in DA order.
#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::da::taikai::TaikaiFragmentPageV1")]
pub struct TaikaiFragmentPageV1 {
    /// The first DA sequence this operator still retains.
    pub first_retained: u64,
    /// One past the last DA sequence this operator has accepted. Fragments near it may
    /// still wait for their pin. A live viewer starts a few fragments before it.
    pub head: u64,
    /// The `from` value of the next page, or the next sequence to wait for.
    pub next: u64,
    /// Published fragments with a DA sequence of at least the requested `from`.
    pub fragments: Vec<TaikaiFragmentV1>,
}
