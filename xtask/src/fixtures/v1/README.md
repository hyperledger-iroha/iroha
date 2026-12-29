# SoraFS xtask fixtures

taikai-01.json is the versioned package-local preimage for
taikai_cache_bundle_writes_artifacts. At opening revision
1db922ca891cf0f1ec8c8487b0975bc6a875c141, the same 473 bytes were embedded
as a raw Rust string in xtask/src/sorafs.rs. The asset has 20 lines and SHA-256
4ee8a78c499dc236117c98f338092f83b1641d068739b082476fb8c8e548df7c.
It has exactly one literal include_str! consumer.

The surrounding current-aware SoraFS xtask consolidation keeps all 88 named
tests and attributes. Its Rust accounting is 10,896 opening lines, 2,549 gross
deletions, 810 replacement lines, 9,157 closing lines, and a 1,739-line net
reduction. Current-only conflict regions win over the donor design.
