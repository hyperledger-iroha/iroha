# Original account-rekey occurrence relation

One bounded relation consumes four sealed original current/undo pairs: continuity
records, account existence rows, alias bindings and historical occurrence buckets.
It completes Current's record, binding, inverse and ambiguity phases before
Predecessor. It preserves the original Source reasons and Corrupt categories.
The existing canonical provenance method alone selects the maximal explicit
AccountIdRekey suffix. AliasReassignment breaks lineage while retaining audit
occurrences; historical audit ids can repeat or remain live, and records can
outlive bindings. This relation adds no instruction, account-content, domain,
permission, economic, identity-hash or finalized-execution authority.

Before inspection the relation pays for every native advance, predecessor
mask and lookup, member and history scan, including the tails after a match.
Equality charges both operands. Each alias costs its label and optional domain
name bytes, a one-byte domain option and eight bytes for the data space ID.
Every account ID costs 50 bytes, so a history step costs `1 + 2 × 50 = 101`
units including the advance. For `P` provenance entries the relation prepays
`16 + 5P` for two `u64` lengths and each possible advance and `u32` tag.
Native vector storage and snapshot reconstruction need separate allocation funding.

The independent tests charge both images and check that one fewer unit fails.

| Fixture | Record, binding, inverse and ambiguity costs per image | Total work |
| --- | --- | ---: |
| Two accounts and one reassignment, no undo | 728 + 334 + 472 + 108 | 3,284 |
| Bootstrap | 287 + 233 + 135 + 49 | 1,408 |
| One retired predecessor | 729 + 233 + 472 + 311 | 3,490 |
| Two accounts, one reassignment, 255-byte label and 255-byte domain | 4,001 + 1,342 + 2,488 + 2,124 | 19,910 |
| 128 repeated reassignments | 31,081 + 334 + 26,126 + 1,378 | 117,838 |

The first fixture costs 3,482 units with an absent source preimage and 3,680
with both the absent preimage and a redundant write. `ACCOUNT_REKEY_WORK_PER_ROW`
uses the 19,910-unit reference to schedule local capture. The dense fixture
exceeds one row's budget and fits the sixteen-row retry at 318,560 units.
Both attempts use the same source and 16 MiB pool. This allowance changes no
row, name, history or ledger validity limit and carries no gas charge.

Committed capture retains all four native readers, materializes all currentness
Results before propagation, holds the real encoder Result, drops readers, then
checks the final stable/even State publication fence. Frozen capture authenticates
all four actual State targets, all equal Ordinary/Replace modes and the original
State allocation pool. Both use the same relation and current-row codec. No source
is refreshed, cloned, point-looked-up or reconstructed in production. Refusal and
retry retain the same source and original pool; charged output backing survives
until the final output owner drops.

The frozen adapter checks `world.account_rekey_records`.
Complete State/publication/history, recovery, Kura/finality, private proof and
release qualification remain open. Tests require a fresh successful same-source
build and runtime evidence; source integration establishes no test pass.
