# Original repo participant relation

`grouped_ownership/repo_agreements.rs` owns the sole private relation for committed and frozen repo agreement images. Initiator Current/Predecessor checks precede counterparty Current/Predecessor, then optional custodian Current/Predecessor; each source membership pass precedes its inverse membership-row pass. Each index stores one `(participant, RepoAgreementId) -> ()` row per membership, so MissingMember and ForeignMember are its only mismatches and no empty group can exist. Storage keys identify members; the relation adds no record-ID, account/asset/reference, economics, quantity/rate/time, settlement, consent, permission, finality or replay predicate.

The sealed `RawStorageImages` accepts only actual committed or frozen owners.
Every physical advance, complete current×undo mask, final undo option,
custodian option, lookup and membership scan is admitted before access.
Matching does not shorten the scan. Borrowed equality charges both complete
operands. Each `RepoAgreementId` pays for the UTF-8 bytes of its name. Each
`AccountId` pays for one 50-byte commitment, regardless of account class.
Membership rows pay for both components. No parser, key or member inspection,
normalization, clone, surrogate hash, native lookup or rebuilt image is needed.
Local work admission sets no gas charge, ledger validity rule or physical bound.

For a 15-byte name and no undo, each required group costs
`4*(1+1+100+30)=528` across both images. The custodian group costs 4 when
absent and 532 when present. The totals are 1060 and 1588 for single-key
and multisig participants alike. The latter total is the local per-row
capture reference. With a custodian, names of 2 and 255 bytes cost 1276
and 7348 respectively.

Adding a custodian while exchanging participants costs 2687. Removing one
while exchanging participants costs 2588. An absent source undo adds 140
without a custodian or 168 with one. An absent participant membership undo
adds 256 to a populated index or 2 to the empty optional index. The physical
scan costs 108, the two lookups cost 162 and 150, and the two membership
scans cost 256 and 244. The restored fixture checks its actual current and
undo widths and prior-value presence before accepting 8272 and refusing 8271.

Committed capture retains all four original readers, materializes row/initiator/counterparty/custodian currentness Results before propagation, and holds the real canonical paired-encoding Result through native checks, reader drop and the final State generation fence. Publication change supersedes stale success, work, stable corruption or encoding refusal. Encoding borrows the original State allocation pool.

`complete/frozen_repo_agreements.rs` authenticates four actual frozen fields from one aggregate Frozen StateBlock: exact State targets, equal Ordinary/Replace modes and its original State pool. Executing, partial, released, foreign or mixed owners refuse. The same relation checks both original images before canonical original current-row encoding. Tests construct actual native insert/delete/noop/absence/untouched migrations and replacement histories, compare roots and complete encoded rows, and cover every index mismatch, owner refusal, pool retry/refund, held errors and inability of later publications to refresh originals.

Only `world.repo_agreements` is added to the frozen router. Catalog 217/raw 192 are unchanged; prospective checked 12/missing 13 require this adapter's actual integration and qualification. Original physical 16 MiB and LeafLimits remain unchanged. Component source/static checks do not establish runtime or release qualification.

TODO: native reader/control backing, complete Name/controller/value graph, serializer/schema scratch and restore physical funding remain open. All remaining tables/cells/frontiers/history/currentness must still join sole StatePublication/Kura durable publication/recovery. No complete State, native/private proof, AXT, economic/settlement/replay, consensus/network/hardware/SDK/release authority is granted by these scoped rows.
