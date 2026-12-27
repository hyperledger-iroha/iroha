# Ordinary World tables

`iroha_world_tables` compiles concrete storage operations shared by the node
and its test consumers. The crate depends on model types, MV and Norito.
It has no access to a running World or its publication authority.

Core owns the ordered field inventory. In [the table registry](src/tables.rs)
list a key and value pair once. The first group restores canonical current and
undo data. The second group covers derived tables and custom decoders. Both
groups compile writer initialization, mutable resumption, attached and frozen
publication, and frozen recovery. The third group names additional fields sharing
those pairs. A selected slot must have a matching concrete implementation.
Cells, prepaid storage, triggers and Core-owned types use their existing owners.

Core checks field phases and lends the original typed slot for each operation.
It retains every journal, partially acquired writer and release notice. A
suspended field can resume mutable execution. A frozen field can only recover
its original journal or publish under the aggregate fence.

When moving an ordinary field here, check the Core field type and its decoding
policy. Keep missing fields, field diagnostics, ordering and canonical byte
checks at the same points. Run the [build checks](../../docs/profile_build.md)
and the full table library tests. They exercise every concrete decoder and
writer operation, including current and undo replacement, refusal and retry.
