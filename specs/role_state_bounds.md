# Work limits for role instructions

Check the live transaction overlay, including earlier instructions. Apply the
same rules in genesis, native calls and ordinary execution. There is no total
role, assignment or role-byte quota.

* A role may hold at most 65,536 units of distinct permissions. Each costs
  `64 + 2 * (name_bytes + json_bytes)`. Count UTF-8 bytes of the stored spelling,
  including JSON punctuation. Overflow exceeds the limit. Count both copies
  even for an implicit epoch zero. Registration normalizes and coalesces seeds.
  Amendment checks delegation on the normalized permission and stores, compares
  and emits the submitted token. Renaming the role consumes no units.
* An account may hold at most 64 different roles, including implicit assignments
  and the initial assignment at registration. A multisig rekey moves the account prefix and
  renames no role. Multisig registration and signatory changes write no role, so naming an
  account as a signatory consumes none of its 64 assignments.
  Revocation releases capacity immediately. Scheduled compliance activation
  requires an available assignment at its effective height.

Preserve normalization, authority, reference and duplicate checks. Excess
growth raises the instruction invariant violation `role permission limit exceeded`
or `account role limit exceeded`, respectively. Check both before publishing
registration. Ordinary rejection rolls back the whole business transaction
and retains the applicable fees. Revocation and deletion need no free space.

## Scope and costs

Let P count one role's tokens, B their bytes, H one account's memberships,
M one role's members, A all assignments and T all role tokens. Ordered key
operations below also pay comparison costs. The 64 units cover compact
framing and the epoch for the two entries (at most 45 bytes). Doubling B
accounts for the set and epoch-map keys. The role identifier is separately
bounded to 255 bytes. Even ignoring names, P is at most 1,024. A compact role
fits in 66,560 bytes, including its header. A complete inherited walk touches
at most 4 Mi units. Each bound applies to the object whose contents are read.

* An exact permission lookup checks the direct set and visits the account
  prefix, probing each role's ordered set. This takes H role lookups and
  O(H log(P+1)) token comparisons. Building an uncached permission summary
  can visit every inherited token. Granting or revoking membership checks
  delegation for each permission. Resource-specific checks have their own costs.
* Registration reads the entire input, normalizes, deduplicates, assigns epochs
  and creates one assignment. Insertion into ordered sets costs O(P log(P+1))
  comparisons plus input processing. The creation event contains the role.
  The input can be larger than its normalized representation.
* A grant or revoke can rebuild the set and epochs, doing O(P log(P+1))
  comparisons and copying O(B) bytes. Invalidating member summaries visits M
  accounts. An amendment event echoes the changed token. Duplicate, missing
  and other instruction failures can carry the original input, even when
  that input exceeds the stored size. Budget rejection output by wire limits.
* The derived (role, account) index mirrors the canonical (account, role)
  relation through transactions, rollback and snapshot restoration. Enumerating
  affected accounts costs O(log(A+1) + M). Deletion performs M removals and
  emits M revocations, plus the role deletion. It pays O(M log(A+1)) index
  work. A popular role can still have arbitrarily many members. Snapshot
  restoration reconstructs the index and its undo state from the canonical
  relation. Only the canonical relation contributes committed rows.
* FASTPQ hashes each bare role identifier and token and sorts T tuples of
  32 + 32 + 8 bytes. Rust's full projection takes O(T log(T+1)) comparisons
  plus reading the inputs. The digest covers the domain, count and ordered
  byte stream, or is zero for an empty stream. Preserving this flat digest
  requires rehashing the affected suffix. The per-object rules leave this
  ledger-wide cost and member fan-out visible.

The ignored `state::role_membership_tests::role_operation_costs` test reports
31-sample medians for exact misses, cold summaries, grant plus revoke, and
indexed versus full membership enumeration. It doubles H to 128 in a synthetic
World to measure the additional inherited work.

On the development host, the unoptimized Rust test measured the following
medians in microseconds. The 256-token rows contain distinct strings with
64 padding bytes each, close to the proposed per-role rewrite size. These
are operation samples with setup excluded. They do not predict block times.

| Held | Tokens per role | Unrelated assignments | Full scan | Member prefix | Cold summary | Exact miss | Grant + revoke |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 0 | 1.88 | 2.13 | 2.29 | 1.21 | 15.75 |
| 1 | 1 | 5,000 | 345.25 | 2.96 | 4.54 | 3.58 | 20.79 |
| 1 | 256 | 0 | 1.88 | 2.13 | 18.46 | 1.67 | 1,327.50 |
| 64 | 256 | 0 | 6.54 | 2.63 | 1,104.08 | 89.92 | 1,327.33 |
| 128 | 256 | 0 | 11.08 | 2.58 | 2,209.75 | 192.79 | 3,028.13 |

The role allowance keeps a typical near-full ordered rewrite on the scale
of the measured 256-token case and reserves space for both copies. A single
32,640-byte padded token took 17.71 microseconds for the pair of edits,
illustrating why charging a fixed amount per entry matters alongside bytes.
The account allowance keeps even a full inherited traversal to 4 Mi units.
Doubling that allowance roughly doubled both measured read costs. Neither
number is a timing guarantee. Permission type, comparisons, direct grants
and member fan-out also affect execution.

## Other admission and pricing

Standalone JSON permits 1,048,576 bytes and 33 levels including the root.
Enclosing wire values may tighten these limits. Default transaction ceilings
are 100,000 instructions and 10 MiB on wire and decompressed. Default block
ceilings include 512 transactions and 16 MiB, subject to lane, proof, execution
and fee admission. Parameters vary by chain. The shipped genesis selects
1,680,000 gas per block and the parameter fallback is 4,000,000.

The native schedule charges 200 for registering a role, 150 for deleting
one and 96 for a grant or revocation. Asset definition registration costs
200 and trigger registration costs 250. Account registration adds a fixed
32,768 read escrow to 200. These charges are independent of stored bytes.
Domain registration prices one specific relay allowlist. Metadata writes
include JSON bytes. IVM durable writes price path and value bytes. The
existing schedule therefore mixes flat and byte charges across several
state-growing families. The role limits preserve those charges. See the
[native schedule](../crates/iroha_core/src/gas.rs) and
[IVM schedule](../crates/ivm/src/gas.rs).

## Cross-implementation evidence

Run the `makoto_certified_world_execution` example with an output directory
and `--role-scale`. H3 exercises equality, one extra stored JSON byte and a
repeat at equality. The unit formula advances by two per byte. H4 and H5
exercise 64 and 65 assignments, including rollback and reuse of a freed
slot. H46 has 2,064 roles and 5,064 assignments across 1,002 accounts.
H47 deletes and recreates a team role. The closing permission projection
and the full block, including fees, are compared through H48 in Makoto's
`tools/check_separate_assets.py --role-scale`. The entry and book fixtures
also cross the previous single-record and aggregate storage thresholds.

## Landing this branch

Commit `a7c8b5846b` adds the multisig authority tests before the handler
change that makes them pass, `9cb7836dd1`, and it fails by design. History is
not rewritten on this branch, so the squash is done when the branch lands:

```text
git rebase -i c108684daf
  pick   aa776ad71b Refuse grants of existing roles in the reserved multisig namespace
  pick   a7c8b5846b Test that multisig membership writes no role and roles confer no authority
  squash 9cb7836dd1 Authorize multisig proposals and approvals from the specification alone
```

`aa776ad71b` moves ahead of the pair because one test that `a7c8b5846b` adds,
the refused grant of an existing marker role, passes only once that refusal
exists (the commit message of `a7c8b5846b` says so). `aa776ad71b` changes only
`executor.rs` and does not depend on the handler change. Squashing all three
commits into one is equivalent. The squashed message keeps both descriptions:
the rule the tests state and the consensus-visible verdicts the handler
changes. The intermediate revisions were not rebuilt to confirm this order.
