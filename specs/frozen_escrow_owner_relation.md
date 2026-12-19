# Original escrow grouping relation

Committed `CheckedEscrows` and frozen `world.asset_escrows` capture share one sealed `validate_original_escrows` over the actual canonical source and seller, optional-buyer and status indexes. Seller Current/Predecessor precedes buyer Current/Predecessor, then status Current/Predecessor; every image checks source membership before inverse membership rows. Each index stores one `(group, EscrowId) -> ()` row per membership, so MissingMember and ForeignMember are its only mismatches and no empty group can exist. Buyerless rows require no buyer row and cannot occur in any buyer row. Snapshot restoration derives both complete images, including the old and new memberships of every touched source. The bounded relation does not compare record.id, require referenced accounts/assets, validate custody/amounts/kind/conditions/times or grant native instruction/settlement authority.

Each original advance, full predecessor current×undo masking, final undo Option,
full lookup/membership-row tail and actual buyer Option is prepaid before access.
Eq prepays both complete operands at 32 bytes per escrow ID, one byte per status
and 50 bytes per account ID across every account class. Masking, lookup and
membership scans continue after a match. Malformed retained keys use the existing
Eq without reparsing or validity grants. No native get/contains/range/Ord,
cloned or reconstructed rows or second validator remains in this relation.
Local WorkLimit may precede latent corruption. This work is separate from
protocol gas and physical backing.

Across both singleton images the seller costs 664, a present buyer costs 668
and status costs 272. With no buyer, the source and Option visits cost four,
giving a total of 940. A present buyer gives 1604. Single-key and multisig
accounts have the same cost. This local scheduling reference sets no maximum
on work or new validity, row or configuration limit.

One extra absent source undo costs 67 per predecessor source visit, adding 335
without a buyer or 402 with one. One absent membership undo row adds 334 to a
populated seller or buyer index and 138 to the status index. The physical
scan (266), lookup (394), two-row membership (258) and masked current row
with two absent preimages (135) controls include full tails and exact-minus-one
refusal. The existing 16 MiB physical pool and original semantic and allocation
assertions remain unchanged.

All four native currentness Results are materialized before first original refusal propagation. Committed capture holds its actual paired encoding Result through native checks, reader drop and final State fence before returning a snapshot or refusal. Frozen capture borrows the actual four same-target/matching-Ordinary-or-Replace fields and immutable original State pool through validation and encoding. Executing, partial, foreign, mixed or released input refuses. Later publication cannot refresh original frozen rows. Work/encoding refusal preserves the same block for retry; admitted output charges survive until the last shared output owner drops.

This supplies one scoped original output. TODO: remaining structural/trigger/Musubi/membership relations, canonical cells/frontiers/authenticated history and joint predecessor/currentness must join sole StatePublication and durable Kura publication/recovery. Native reader/control backing, schema-name/serializer scratch, record graph/restore and full-State physical funding remain open. Component controls establish no complete State, native/private proof, AXT, settlement, consensus, hardware/network/SDK or release qualification.
