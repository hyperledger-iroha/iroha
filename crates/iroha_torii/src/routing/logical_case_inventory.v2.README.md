# Routing logical-case inventory v2

`logical_case_inventory.v2.tsv` authenticates the live-current target of the
original 529-case routing inventory. The v1 inventory maps those opening cases
to 499 current targets; v2 retains the 37 names found by the whole-repository
selector scan as literal wrappers and maps the other 462 targets, in order, to
`routing_case_v2_0001` through `routing_case_v2_0462`.

Each row pins its owning source, signature kind, complete attribute token hash,
body token hash, and ordered assertion token hash. The 162,881-byte TSV has
SHA-256 `6a4df9606cf13709a1d4f3c21bd5166bc307766d0cb40da4c8f8bb6cd8126a9c`
and exactly one `include_str!` consumer.

The in-place family changed from 73,028 to 58,199 Rust lines: 15,324 gross
deletions and 495 replacement lines yield a 14,829-line net reduction. It does
not add or split Rust files. Run
`python3 scripts/check_torii_routing_logical_registry.py` to authenticate both
inventories, the five-file source closure, stable mappings, external wrappers,
and accounting.
