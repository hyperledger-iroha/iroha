# Storage wrapper identities

`owned_storage_identity_frames.json` preserves 144 complete frames across nine
values, 40 nominal identities and two declared layouts (0x00 and COMPACT_LEN).
It covers account details, asset quantities, NFT and RWA storage values, and a
boxed string whose root identity already projects to `String`.

The current capture is 297,224 bytes with SHA-256
`857c0ebb1cabbe642735ae8b750c5e08c73ecf43e7e6bebd48b732c186f5c50b`.

The account commitment changes 48 frames for the NFT and two RWA cases.
Both requested layouts use the original public keys to construct current
account IDs. All 40 nominal identities, directional hashes and layout flags
remain unchanged. The other 96 frames are byte-identical. The test renders
all nine cases with the same Rust constructors and compares the complete JSON.

The original pre-declaration capture was 360,896 bytes with SHA-256
`3d291812d99e26e8e85860f0521a2790d201af1dfc3e2e04d10b7d6f92204f53`.
Its provenance applies to that earlier measurement only.
The [capture record](owned_storage_identity_capture.json) retains the observed
artifact and harness identities, validation result and scope limitations.
The [retained input manifest](owned_storage_identity_capture_inputs.json)
is kept alongside it so the surviving source hashes remain inspectable
without local build outputs.

`Owned<T>` forwards the inner type's root frame and preserves its bytes.
Generic parents retain the wrapper's distinct nominal identity: vectors,
options and maps must reject the corresponding unwrapped container's header.
The permanent tests compare the declared identities directly with the current
capture and check truncation and exact `SchemaMismatch` rejection. A separate
marker-only test requires neither a binary nor a JSON codec, including through
nested wrappers. The temporary capture writer is removed.

The initial layout matrix exposed invalid metadata frames. Entry serializers
were merging default compact flags into explicit fixed-width layouts; the
handwritten packed writer also failed to advertise its offset table. The
capture above follows the correction: inherited field layouts, checked packed
offsets and streamed entry payloads. The prior failing logs remain under
untracked `target/architecture-redesign/owned-storage-identity/`. They are not
accepted frame fixtures. Default tuple/metadata bytes remain covered by the
existing parity tests; no alternate decoding path was added. Records for the
retired packed layouts were dropped when Norito v1 was pinned to the non-packed
layouts; surviving bytes are unchanged.

The JSON map uses string keys. The separately discovered numeric JSON map-key
writer mismatch remains a distinct correction; this fixture does not qualify
that writer.
