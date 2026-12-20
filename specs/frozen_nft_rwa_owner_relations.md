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
retain absent/noop entries; lookup and member scans continue after matches.
Typed equality prepays both complete original operands: domain name+dataspace,
NFT name, RWA hash32, the complete fixed 50-byte AccountId,
Option status tag+active Name bytes and bool1. It uses borrowed typed equality,
never point lookup, Ord, parsing, surrogate hashes or reconstructed production
maps. Work refusal remains local preparation refusal, separate from physical
allocation refusal and index inconsistency.

For a no-undo singleton group the two-image cost is `8+8*ID+8*group`.
The original fixture has a 16-byte domain, 19-byte NFT ID, 48-byte RWA ID,
50-byte owner, one-byte absent status and one-byte frozen flag. An NFT costs
`560 + 288 = 848` and an RWA costs `792 + 400 + 400 = 1,592`. A six-byte
status name raises the RWA cost to 1,640. A six-byte absent NFT undo adds
`4 * 44` to the original NFT cost for a total of 1,024. An absent RWA undo
adds `6 * 99` for a total of 2,186.

Local per-row schedules of 4,448 and 4,736 refer to a singleton without undo,
with two 63-byte domain components and a 63-byte NFT name or optional RWA
status. Owner comparisons cost the same for all controller types. Longer names,
more memberships and undo images can require more admitted work. The reference
values do not bound physical storage or change gas or ledger validity.

Committed capture materializes all three NFT or four RWA native currentness
Results before propagation. It holds the actual row encoder Result and original
readers, observes their identities, drops those readers and applies the final
State generation fence before returning either output or refusal. Frozen capture
retains the actual State World fields, verifies every exact target and equal
Ordinary/Replace mode, checks the same sole relation, and encodes original
current rows with the original State allocation pool. No refreshed owner or
parallel allocation pool is introduced; charged output backing lives through
its final owner drop. Existing16MiB test pools and LeafLimits are unchanged.

The frozen adapters check `world.nfts` and `world.rwas`. These scoped relations do not
complete State authority, publication or recovery, Kura, finality, private proof,
joint commitment or release qualification. TODO: join every remaining original
cell, history and owner to the sole complete StatePublication and Kura path.
