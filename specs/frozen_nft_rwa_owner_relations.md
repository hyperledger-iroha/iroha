# Original NFT and RWA owner relations

`grouped_ownership/nfts_rwas.rs` checks each authority over the same sealed
`RawStorageImages` current and undo readers used by committed capture and frozen
capture. NFT checks owner Current/Predecessor, then domain Current/Predecessor;
RWA checks owner, status, then frozen in that same image order. Each phase checks
sources before inverse membership rows. Every index stores one `(group, id) -> ()`
row per membership, so MissingMember and ForeignMember are its only mismatches.
The relation adds no account/domain existence, quantity, reference, time,
controller validity or embedded identifier authority.

Each physical advance is prepaid. Predecessor masks scan every undo key and
retain absent and no-op entries. Lookup and membership scans continue after
matches. Equality prepays both complete operands. A domain pays for its name
and data space name. An NFT ID adds its name and an RWA ID adds a 32-byte
hash. Each owner pays for one 50-byte `AccountId` commitment, regardless of
account class. Status pays for its option tag and any name bytes. The frozen
flag costs one unit. Comparisons use borrowed typed equality without reading
keys or members, parsing, point lookup or rebuilding maps. Work refusal remains
local to preparation, separate from allocation refusal and index inconsistency.

For a no-undo singleton group the two-image cost is `8+8*ID+8*group`.
The fixture has a 16-byte domain, a 19-byte NFT ID and a 48-byte RWA ID.
The NFT owner and domain cost `560+288=848`. The RWA owner, absent status
and frozen flag cost `792+400+400=1592`. The six-byte status `active` raises
the RWA total to 1640. An absent NFT undo with a six-byte name adds `4*44`
to the original fixture for 1024. An absent RWA undo adds `6*99` for 2186.

The local per-row references are 4448 for NFTs and 4736 for RWAs. Both assume
one row, no undo and two 63-byte domain components. The NFT name and the
present RWA status each have 63 bytes. Longer names, additional memberships
and undo images can require more admitted work. These references set no
physical bound, gas charge or ledger validity rule.

Committed capture materializes all three NFT or four RWA native currentness
Results before propagation. It holds the actual row encoder Result and original
readers, observes their identities, drops those readers and applies the final
State generation fence before returning either output or refusal. Frozen capture
retains the actual State World fields, verifies every exact target and equal
Ordinary/Replace mode, checks the same sole relation, and encodes original
current rows with the original State allocation pool. No refreshed owner or
parallel allocation pool is introduced; charged output backing lives through
its final owner drop. Existing16MiB test pools and LeafLimits are unchanged.

The two checked frozen adapters change catalog coverage only when integrated:
217 total,192 raw,14 checked and11 missing. These scoped relations do not
complete State authority, publication or recovery, Kura, finality, private proof,
joint commitment or release qualification. TODO: join every remaining original
cell, history and owner to the sole complete StatePublication and Kura path.
