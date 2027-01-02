# SCCP v1 on Solana

Status: **draft, private, not deployed**. The Solana program (§3) and the light client (§5) are
implemented and tested on a local validator, on synthetic blocks and on recorded blocks of public
testnet. §8 lists what is missing before any use.

This document extends `specs/sccp.md` ("the main spec"), whose rules apply unless a rule here
replaces them. Section numbers with a leading "main" refer to it.

## 1. Decision and profile

**Amendment of D7.** SCCP adds Solana testnet as a network. Solana mainnet needs a separate decision
(§8). Domains 3 and 5, tag `0x43` and codecs 4–6 stay unassigned.

| Field | `solana-testnet` |
|---|---|
| tag | `0x47` |
| identity word | the genesis hash `4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY` (32 bytes) |
| domain | `8` |
| account codec | `8`: a 32-byte wallet address, not all zeros |
| `route_id` | `taira_solana_testnet_xor` |
| asset | `xor`, 9 decimals, an SPL token of the classic token program |
| amount bound | `1 ≤ amount ≤ 2^64 − 1`, in payloads and in the supply cap: SPL supply is a `u64` |
| destination word | the address of the bridge account (§3.1) |

## 2. Trust

Solana users trust what main §1.1 states: Taira's committee, through `CommitQC`. The program has no
owner, no admin key and no upgrade authority. A relayer supplies data and pays fees.

Taira users trust, for tokens coming back:

1. Solana's validators, through their finality certificates (§5.1);
2. the bootstrap of the light client, and a handover at least once per epoch (§5.4);
3. **one consensus rule of Solana that has open proposals to remove it** (§5.3). This is the weakest
   point of the design. It is why the profile's `supported_until` is short and why mainnet is not
   part of this decision.

## 3. The Solana program (`contracts/solana/sccp`)

### 3.1 Accounts

All addresses are program addresses of the program.

| Account | Seeds | Contents |
|---|---|---|
| Bridge | `"bridge"`, `config_id` | configuration and the state of main §5.1.1 |
| Mint | `"mint"`, bridge | the SPL mint; its only authority is the bridge account; no freeze authority |
| Committee | `"committee"`, root | the decompressed keys of a committee, content-addressed |
| Checkpoint | `"checkpoint"`, bridge, `be64(height)` | the 221-byte `X`; never deleted |
| Consumed page | `"consumed"`, bridge, `be64(nonce / 2048)` | one bit per nonce |
| Event | `"event"`, `event_id` | an outgoing event; never deleted |
| Witness | `"witness"`, `event_id`, authority | a system nonce account (§5.3) |
| Locator | `"locator"`, witness | where the witness was last spent, 96 bytes (§5.6) |
| Buffer | `"buffer"`, author, `be32(id)` | bytes that do not fit in one transaction |
| Validator set | `"set"`, author, `u8(epoch mod 2)` | the hash and the records of a validator set (§5.4) |
| Epoch | `"epoch"`, `be64(epoch)` | the address of the account with the recorded validators; never deleted |

`config_id = keccak256("SCCP/SOLANA/CONFIG/V1" ‖ arguments)` over the 133 bytes of `Initialize`:
network id, consensus instance, tag, revision, cap, generation, committee root, start height and
expiry. The bridge address thus commits to the program and to every argument. Initializing first
with the same arguments creates the same bridge, so there is nothing to front-run.

`event_id = keccak256("SCCP/SOLANA/EVENT/V1" ‖ bridge ‖ u8 kind ‖ body)`:

| Kind | Body |
|---|---|
| 1 transfer | `message_id ‖` the payload of main §3.2 |
| 2 expired void | `be64 nonce ‖ be64 1 ‖ message_id` |
| 3 frozen void | `be64 first ‖ be64 count ‖ 0^32` |
| 4 rotation | `be64 height ‖ keccak256(X) ‖ be64 generation ‖ root ‖ be64 start ‖ be64 until_ms ‖ be64 now_ms` |
| 5 finalized mint | `message_id ‖ be64 nonce ‖ be64 amount` |
| 6 validator set | `be64 epoch ‖ be32 count ‖ be64 total ‖ hash`, with 32 zero bytes as the bridge (§5.4) |

### 3.2 Instructions

| # | Instruction | Main spec |
|---|---|---|
| 0 | `Initialize` | §5.2.1. Refused with `ProgramUpgradeable` while the program has an upgrade authority |
| 1, 2 | `WriteBuffer`, `CloseBuffer` | only the author writes and closes |
| 3 | `RegisterCommittee` | validates every key (subgroup, order, distinct) once per root |
| 4 | `SubmitCheckpoint` | §5.1.2–§5.1.3, one certificate, including rotation and the latch |
| 5 | `Finalize` | §5.1.5 from a checkpoint |
| 6 | `ApplyControl` | §5.1.6 from a checkpoint |
| 7, 8 | `VoidExpired`, `VoidFrozen` | §5.1.8; at most 256 nonces, within one page |
| 9 | `TransferToTaira` | §5.1.7 |
| 10 | `CreateWitness` | creates the witness account of an event for an authority (§5.3), and its locator |
| 11, 12 | `AppendSet`, `FinishSet` | record the validators of the next epoch (§5.4) |
| 13 | `Describe` | writes the token's name and symbol, `Taira XOR` and `XOR`, once and for good |
| 14 | `Locate` | notes a spend of a witness in its locator, or closes the locator of a closed witness (§5.6) |

Differences from EVM, each forced by the platform:

- **No inline certificates.** A relayer puts `SubmitCheckpoint` and `Finalize` in one transaction, or
  sends them one after the other.
- **Recipients are wallets.** `Finalize` mints to the recipient's associated token account only and
  creates it when missing. If that account belongs to somebody else or is frozen, the message is
  refused with `BadRecipient` and stays refundable.
- **The sender chooses the burn nonce.** The event record of a payload can be created once, so the same
  burn cannot be repeated with one nonce. Two burns that differ in amount or recipient can share a nonce:
  they are two messages with two ids, and Taira pays each once. A shared counter would make concurrent
  burns fail.
- **The sender must own the burned token account**, not merely be its delegate, because a refund goes
  to the sender.
- **The name is another program's account.** Wallets read it from the token metadata program,
  `metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s`, which its owner can upgrade. It needs the signature of the
  mint authority, which is the bridge, so `Describe` passes that on, and the mint only for reading: that
  program can neither mint nor change the authority. The runtime lets a program write to an account that
  any place in the call names writable, so `Describe` also checks the address of the metadata account.
  The payer signs too, so it should hold no more than the fees. Nothing else depends on the name.
- **The chain is not checked.** A program cannot read the genesis hash. The same program on another
  cluster has another state but the same addresses; what binds the network is the payload's domain and
  the lane in the message id. Taira registers only the deployment on the named cluster.

### 3.3 BLS

Solana has BLS12-381 group and pairing syscalls and no hash-to-curve syscall. The program hashes to
G2 itself (RFC 9380, `BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_`). The relayer passes a 288-byte hint
with two square roots and one inverse. The program checks each by multiplication, so a wrong hint
fails and cannot change the point.

Measured on a local validator (Agave 4.5.2):

| Instruction | Compute units | Transaction bytes |
|---|---|---|
| `SubmitCheckpoint` | 699,000–713,000 | 1,067 |
| `SubmitCheckpoint` with a rotation | 704,000 | 1,100 |
| `RegisterCommittee`, 31 keys | 88,000 | 313 |
| `Finalize` | 23,000–49,000 | 577–840 |
| `TransferToTaira` | 13,000–15,000 | 574 |

The limit is 1,400,000 per transaction. The build fails if the compiler reports a stack frame above
4 KiB: the toolchain itself only prints that error and produces a broken program.

## 4. Solana facts that verification relies on

Checked in Agave 4.5.2 (`cc3309b`) and, where marked ●, observed on a local validator and on public
testnet (2026-12-31):

1. ● A finalized block has a certificate: `Notarize` votes with at least 80 % of the stake, or
   `Finalize` and `Notarize` votes with at least 60 % each. The signed messages are
   `01 ‖ le64 slot ‖ block_id ‖ le16 shred_version` and `02 ‖ le64 slot ‖ le16 shred_version`, under the
   same ciphersuite as Taira's certificates.
2. ● `block_id` is the root of a tree over the roots of the block's FEC sets and one last leaf,
   `sha256(le64 parent_slot ‖ parent_id ‖ le32 set_count)`. Nodes hash 20-byte prefixes.
3. ● Each FEC set is a tree over 32 data and 32 coding shreds.
4. ● A block's footer carries the certificate of an earlier block. A validator's repair port serves
   shreds, FEC-set roots and the parent leaf to anyone who answers a ping. So a prover needs neither a
   full node nor stake. The public RPC interface has none of these data. ● Testnet's validators serve a
   block for about nine hours: of 96 asked, 93 held blocks 40,000 slots old, 91 blocks 150,000 slots old
   and none 400,000. A client that asks hundreds of them at once is taken for a flood and gets nothing.
5. Votes are counted by rank: stake descending, then BLS key ascending. An epoch admits at most 2,000
   vote accounts. Those without a BLS key have no rank. Neither do accounts that share a BLS key or a
   node identity with another one that has a key. **They do not count in the total stake.** ● For epoch
   1131, testnet's RPC listed 504 vote accounts with stake and Solana had admitted 485. No RPC method
   tells them apart. The header of a snapshot does.
6. A block does not commit to the success of its transactions. The bank hash in the footer commits to
   all accounts through a sum that has no membership proof.
7. A replaying validator rejects a whole block if one of its transactions has a blockhash that is
   neither recent nor the value of the nonce account that its first instruction advances.
8. Every entry hash is checked in replay. A blockhash is therefore SHA-256 of 32 or 64 bytes.

## 5. Proving a Solana event to Taira

### 5.1 The block

A source proof carries, in this order:

1. a certificate of a block `C` of epoch `E`, checked against the stored set of `E` (§5.4). The set
   names the shred version that every vote signs;
2. one parent link for each block from `C` down to the event block `B`, at most 32 below `C`. A link
   opens the last leaf of a block id and so gives the slot and id of the parent, and the number of FEC
   sets;
3. the first shred of `B`, whose header MUST name the parent of the parent leaf. This excludes blocks
   whose leader discarded a first part after a parent change (`UpdateParent`): the discarded entries are
   in the block and were never executed, and nobody checked a footer among them;
4. the footer of `B`: the shred before it, which MUST be marked `DATA_COMPLETE`, and its first shred.
   The footer holds the leader's clock, which validators bound against the parent's. A block later than
   the profile's `supported_until` or in Taira's future is refused;
5. the shred before one entry batch, marked `DATA_COMPLETE`, and the FEC sets from the start of the
   batch through the transaction. A batch starts at an FEC set. Each set carries its 32 data shreds and
   the hash over its coding shreds, from which the verifier rebuilds its root. Data after the
   transaction is not needed;
6. the position of the transaction: its entry in the batch and its place in the entry.

Blocks that move the light client carry parts 1 to 4 as well.

The verifier rebuilds the batch and parses it from its first byte. It reads legacy and v0 transactions,
steps over those of version 1 (first byte `0x81`, in use on testnet), and refuses a batch with any other
format before the position. Guessing the length of an unknown format would let a sender place forged
transaction bytes inside instruction data.

### 5.2 The transaction

The transaction MUST be `AdvanceNonceAccount` in instruction 0 on a writable static account `W`, with

- `W` = the program address of `"witness", event_id, authority` under the registered program, where the
  proof carries the event body, the authority and the bump seed, and
- a blockhash equal to `sha256("DURABLE_NONCE" ‖ b)` for a 32-byte `b` in the proof. By fact 8 this value
  cannot be a recent blockhash, so the block is valid only through the nonce rule.

The bump seed is not searched on Taira. The program creates `W` with the first valid bump. An address
with another bump belongs to nobody: no program creates it, and nobody knows a private key for it.

A failed transaction spends the nonce too, so it is an equally good witness.

### 5.3 Why this proves the event

`W` is a program address, so only the program can create an account there, and it does so only in
`CreateWitness`, for an event record that exists. If `W` were missing, was not a nonce account or held
another value, fact 7 makes every honest validator reject `B`, and `B` would have no certificate.

**This argument ends if Solana drops fact 7.** Two proposals would do so:

| Proposal | State on 2026-12-31 | Effect here |
|---|---|---|
| SIMD-0297 "Relax Invalid Nonced Transactions Constraint" | merged as "Review" on 2025-10-13; no feature gate in Agave. SIMD-0723 names it as a rejected alternative | **forgeable**: a block could contain the transaction although `W` does not exist |
| SIMD-0723 "Remove Durable Nonces" | merged as "Draft" on 2026-12-22. Agave PR 17685 implements it behind a feature gate with a placeholder key, which is to be replaced only after consultation | no new proofs and no new handovers; nothing forgeable |

**SIMD-0723 has to be expected.** Once a cluster activates it, tokens on Solana cannot return to Taira by
this route, and the light client ages out. A replacement needs another proof of an event, which is a new
light client and a new source proof.

Therefore:

- each profile version ends at most 90 days after the one before it, and activating a later one (main
  §4.13.2) requires a check that neither proposal has a feature gate on the cluster. It also requires a look at
  the vote program of every version that holds much of the stake: each place that writes a BLS key must still verify its proof of possession
  (§5.4). On 2026-12-31 this was read for 4.5.2 and for 5.0.0-beta.0, which write a key in the same two places and verify its proof in both.
  The vote program is the same, file by file, in all versions from 4.5.0-beta.0 to 4.5.2. These versions held 72 % of testnet's stake and
  5.0.0-beta.0 6 %. Not read: 21.5 %, of which Firedancer 26.12 has 10 % and 5.1.0-alpha.0, which has no public source yet, 2 %;
- a release that sees a feature gate for SIMD-0297, or for executing blocks after the vote on them, MUST ship
  a profile that ends before its activation. Validators that vote before they execute could finalize a block
  with a transaction whose nonce is invalid;
- **somebody must watch for those gates, and the light client must be frozen before one is active.** Nothing on Taira notices an activation, and
  `supported_until` is the only bound that works by itself. On a network whose genesis fixed a test-network operator, a proposal signed by
  that operator takes effect at once (main §4.14.8). Elsewhere it takes a round of Parliament, and the supply cap limits the
  loss until then, so keep it small. Two signs can come before an activation:
  - months or weeks ahead, a release of Agave or Firedancer holds a gate for one of the two proposals with a real key. **Only a person who
    reads the releases sees this sign**, and it is the only one that comes in time for users. Then
    `DeactivateOutbound` ends transfers to Solana for good, holders are told to bring their tokens back, and `FreezeLightClient`
    follows **before the first epoch in which the gate can be active**. Nothing can be proven after that;
  - an account of the feature program appears on the cluster, and **the change is active in the first slot of the next epoch**
    (`compute_and_apply_new_feature_activations` in `bank.rs`, read in Agave 4.5.2 and 5.0.0-beta.0). So there is no shortest time between this sign and the
    activation: it can be seconds. The account can also be there long before any release knows the feature, and then nothing new appears later. So this
    is only the last net. What always comes before a forged return is the change of versions: a certificate needs 60 % of the stake, and only
    validators that run a version with the feature follow it. The limit of 40 % on unread versions below stands before that, but no rule says how
    long it takes the stake to go from 40 % to 60 %. **An alarm that nobody can explain at once therefore means: pause and freeze first, and look afterwards.** A pause
    holds every payout and refund on Taira (main §4.14.2), takes nothing away and can be lifted. But Taira still accepts proofs meanwhile and would pay them after it. A freeze
    accepts no more proofs, but does not hold what is proven already. So both belong together, the pause first, and no pause is lifted before somebody has explained every payout that waits.
    After `end-outbound.json` a pause has no effect any more, and only the freeze is left. A freeze loses no money, but it cannot be undone. It costs a new start of the light client, which takes about a day, because it needs the validators of the next epoch (§5.4).
    `scripts/watch-gates.mjs` compares these accounts with the list that somebody has looked at
    (`service/known-gates.json`, 326 on 2026-12-31) and fails if there is another one, if one is not active and the list does not say why, if a
    waiting one has become active, if more than 40 % of the
    stake runs versions that nobody has read, or if it cannot find out after four tries. A systemd timer of the relayer's package runs it every ten minutes,
    so it can also report a change only when that is active already. If it fails, `scripts/alarm.mjs` sends a fixed text to one address of the operator's
    choice. There is one text for each kind of problem, each at most once an hour, so that none hides another of a different kind. That takes systemd 251 or newer. An older one sends one
    text for all of them. Two new features within an hour are one message, so an explained account belongs on the list at once. `scripts/watch-relayer.mjs` looks after the relayer in the same way (§5.4). Once a day a message says whether both looks were finished within the
    last hour, because a server that is down cannot report itself. That message does not prove that the alarm itself works: `systemctl start sccp-solana-alarm@test.service` does. Anyone can create accounts of the feature program. Each one has to be looked at
    and added to the list, because the script fails until then;
  - **the relayer does not stop by itself on such an alarm.** That would protect nothing: whoever can forge a return submits it to Taira directly. And
    it would let any stranger stop all returns with an account that costs next to nothing. Only Taira itself can protect the escrow: a pause holds the payouts, and `FreezeLightClient` refuses
    every proof from Solana, whoever brings it. `operator/` holds the four action files for a test network with an operator:
    `pause.json`, `resume.json`, `end-outbound.json` and `freeze.json`, for `iroha sccp governance propose --actions <file>`;
- `supported_until_ms > t + outbound_ttl_ms + forgery_evidence_grace_ms` (main §4.4) stops outbound
  transfers in time, so nobody is left without a way back.

**Dates of the compiled versions.** With the founding's parameters (7 days each) Taira refuses transfers to Solana 14 days
before the active version ends. Burns on Solana can be proven until it ends.

| Version | Ends at 00:00 UTC on | Last full day of transfers to Solana |
|---|---|---|
| 1 | 2027-03-30 | 2027-03-15 |
| 2 | 2027-06-28 | 2027-06-13 |
| 3 | 2027-09-26 | 2027-09-11 |
| 4 | 2027-12-25 | 2027-12-10 |

A network starts under version 1. A genesis that also selects the later verifiers keeps them asleep (main §4.13.2): the
next one works only after an `ActivateLightClientProfile`, which comes after the check above and before the last day of the
version in force. Activate them one at a time: Taira also accepts a version after the next one, which would skip a check.
On a network that did not select them, and after version 4, an extension takes a release, a runtime change and a
vote of Parliament.

No sturdier proof exists today: transaction receipts (SIMD-0064) are stagnant, and opening the account
sum needs every account that a block changed, several megabytes for an idle block because votes credit
hundreds of vote accounts.

### 5.4 Validator sets

**Stored set.** The set id is the epoch, which the compiled schedule gives for each slot. A set holds the
BLS key and stake of every ranked validator (fact 5) in ascending order of vote accounts, the shred
version, and `set_program`, the program whose set events hand over. The bootstrap fixes the last two.
The set of testnet's 485 validators takes about 27 KB. ● Agave's stored total stake is the sum over the
validators it admitted, which is the total that a certificate is measured against.

**Recording.** During epoch `E` the runtime already knows the stakes of `E + 1` and answers
`sol_get_epoch_stake` with them.

- `AppendSet` reads vote accounts in strictly ascending order of addresses. It passes over an account
  without stake in `E + 1`, because a relayer cannot tell which accounts Solana admitted (fact 5). For
  each other one it stores and hashes the 120-byte record `vote ‖ node identity ‖ BLS key ‖ be64 stake`. A
  validator without a BLS key has 48 zero bytes there. **A vote account in a format that the program does not
  know gets 48 bytes `0xff`**, and so does one that was closed since the epoch began. The program cannot
  change, but the vote program can. The hash starts as `keccak256("SCCP/SOLANA/SET/V1" ‖
  be64 epoch)` and continues as `keccak256(hash ‖ record)`.
- `FinishSet` requires that the stakes add up to the total stake of the epoch, so no validator can be
  left out. It records event kind 6 with 32 zero bytes in place of the bridge, and the address of the set
  account in the epoch account. An epoch is recorded once.
- **A recorded set cannot change until its epoch has ended.** Nobody else holds its records: the RPC serves
  the stakes and keys of the moment only. An author has one set account for even and one for odd epochs,
  so a set stays readable during `E` and `E + 1`. Each holds 58 KB for testnet. The deposit, 0.15 SOL at
  testnet's price of 2,575 lamports a byte, serves again every second epoch.

An account that closes soon after the boundary is on no list of the RPC. The relayer passes every address that it has
seen in this or the epoch before. **Stake counts from the start of an epoch if it was there a moment earlier, so an account can
also open after the relayer's last reading and close right after the start.** If stake is still missing, the relayer therefore
reads the blocks between that reading and the start, which name every such account, and adds the accounts that had no key at
the reading and are gone. This takes minutes and only happens then. By hand, `record-set <address>…` adds one.

**Handover.** An advance on Taira carries the proof of that event, signed by the stored set of the slot
that holds it, and all records. Taira checks the hash, the count and the total, and derives the ranked
validators itself. An account in an unknown format counts in the total and can never sign. Left out, it would
hand the light client to the few validators that remain in the old format: 80 % of a small rest is little.
Counted, it stops the light client once such accounts hold more than 20 to 40 %, which is the safe side. Only the epoch after the newest stored one is added; a stored epoch must be equal.
The new set supersedes the old one at the time of the block.

**Changed keys.** A validator can change its keys between the epoch boundary, when Solana fixes the keys
of the next epoch, and `AppendSet`. The set then holds the new key and the votes are signed with the old
one, or the reverse. A certificate may therefore name up to 512 *extra signers*: vote account,
key and the proof of possession that the vote program demanded. **Extra signers never count towards the stake**, and the
proof of possession stops anyone from cancelling other keys. The safety of the whole rule rests on these two: whoever
is named, the recorded keys still have to reach the threshold alone, and all of them must have signed. Each
started eight of them cost as much of the work budget as one aggregate check, so about 400 fit in one transaction
beside a set of testnet's size. A small number would let anyone stop the light client with a few cheap
validators that change their keys at the right moment.

**Who proves the keys of a stored set.** Solana's vote program does, and Taira does not repeat it. Only that program can
write the data of an account that it owns, and an account changes its owner only while its data are zero. Agave 4.5.2 writes a key
in two places, a new vote account and `VoterWithBLS`, and both verify the proof of possession first (`programs/vote/src/vote_state/mod.rs`,
lines 745 and 1181). An account that is converted from an older format starts without a key. The rule that
80 % of a stored set's stake is final rests on this for every key, with or without extra signers. A key without a proof in a set could
forge a certificate of that epoch directly. The first set comes from the bootstrap, whose content Parliament
vouches for as a whole.

An extra signer whose key the stored set of the epoch before holds therefore needs no proof of possession, and its field is
empty. This matters because the proof stands only in the transaction that set the key, and no node keeps
that for long. The exception cannot spread or wear out the rule:

- extra signers belong to one certificate and never enter a set. Sets come only from the bootstrap and from recorded vote
  accounts, so a key that passed by this exception vouches for nothing later;
- only the set right before counts. A key of two epochs ago needs its proof again;
- the epoch of the first bootstrap has no set before it, so there every extra signer needs its proof. After a new bootstrap of
  an aged light client the set before can still be stored, however old it is. That changes nothing: its age says that it may no
  longer sign, not that the vote program had accepted other keys;
- a stored set names no accounts, so the key of another validator passes too. That gives nothing: the signer has no stake,
  and whoever signs with the key holds it.

A changed key also moves others: the bitmap of a certificate counts ranks, and Solana ranks neither an account
without a key nor two that share a node or a key. One account that stops sharing its node right at the start of an epoch
moves the rank of every signer with less stake, and then no certificate with one of them can be read. The builder therefore needs
the nodes and keys of the exact moment when the epoch began. **The relayer finds them out**, in two steps:

1. It reads the keys of all vote accounts every two minutes, every minute near the end of an epoch and at once after it. The last
   reading before the start and the first one after it are two notes that are there at once. One of them is right unless
   accounts changed on both sides of the start.
2. It then reads every block from the last reading to the start and follows the instructions that change a node or a key
   (0, 1, 4, 7, 10, 11 and 16 of the vote program, also those that another program calls). That gives the exact moment and stands
   first in the file. An account that was closed before the start is not in the recorded set, so closing needs no attention. The blocks
   form a chain, so the relayer notices if the RPC leaves one out, and tries again.

It also notes **proofs of possession**. The builder looks for a proof in the 128 newest transactions of a vote account, and
anybody can push it out of them with others that name the account. The relayer knows between which two readings each new key
appeared. If such a key signs an epoch, but was changed before the recording and is not in the set before, it reads the blocks
between those readings, where nothing can be hidden. This takes minutes at the pace that public RPC nodes allow (six blocks in ten
seconds, of which it uses half), and there is time: the signers that were recorded sign only from the next epoch on.

What differs from the recorded set goes into a file for `--solana-noted-keys`. The builder tries the recorded
keys first and each note after them. The file is a hint for the builder and never reaches Taira: a wrong note or proof can only
fail to produce evidence, because Taira checks every signer of the certificate itself.

**What remains.** Validators with recorded keys must hold the threshold alone. Certificates of testnet stop just above 80 % of the
stake (159 in a row on 2026-12-31: 0.33 % above it in the median, 0.002 % at least), and 30
validators with 39.5 % of the stake signed all of them. So these cases need a new bootstrap, or they delay proofs:

- a validator with more stake than that surplus changes its key between the start of an epoch and the recording, and
  no certificate without it reaches 80 %. The record is made within a minute or two of the start, which
  is the time that such a change has to hit. **Keepers therefore record a set right after the epoch boundary;**
- a validator changes its key after the start, and nobody has the proof of the key before: no relayer ran when the account got it,
  the set before does not hold it, and more than 128 newer transactions name the account. Then every certificate with this
  signer is useless, and the validator can cause that itself;
- no relayer read the keys in the 10,000 slots (35 minutes) before the epoch began, or its RPC does not serve those blocks, and accounts
  changed on both sides of the start. Then no note is right. **So at least one relayer has to run all the time.**

**Restart of the cluster.** Votes sign the shred version, which changes when a cluster restarts after an
outage or a hard fork. The stored version comes from the bootstrap and never changes, because no
certificate vouches for a new one. So a restart ends the light client, and Parliament has to bootstrap it again
(main §4.13.4). The builder says so when it reads a block of another version.

**Deadline.** The next set must be recorded and its witness spent within the epoch, and the handover must
reach Taira while validators still serve that block (fact 4). An epoch has 432,000 slots. Testnet's slots take
about 0.21 s, so **an epoch lasts about 26 hours**, not two days. A light client that misses a handover ages
out after `ws_bound_ms` (72 hours) and needs a new bootstrap (main §4.13.4). The keeper warns with
`sccp_keeper_handover_overdue` from the middle of an epoch.

**The epoch of the spend decides.** The validators of `E` vouch for those of `E + 1`, so only a spend made during `E`
hands the light client over. **A later spend proves nothing and takes the place of the good one in the locator.** The relayer
spends the witness again every hour for as long as Taira does not hold the set. It replaces no good spend in the last 2,160 slots (8 minutes) of an
epoch, sends none after it, and believes no RPC node that is an epoch behind another one. One case is left: a spend that was sent and not included stays
valid, so whoever holds it back can still bring it in after the end. The witnesses of others then remain.

**What an operator does.** `missingOnTaira` in the relayer's `status.json` names the epoch that Taira lacks, here `E + 1`, since when, and the locator of
the relayer's own witness. It is also set for a while in normal operation, until Taira has taken the set. **After two hours it is an alarm.** It says nothing if the relayer
cannot ask, so `scripts/watch-relayer.mjs` also reports a task of `status.json` that has not worked for two hours (`generations`: a day), a relayer that has written nothing for 30
minutes, transfers that failed twelve times or more or have waited half an hour for a cut that is new enough, the limits of the day (the XOR from three quarters on), and missing SOL or XOR. Only the first three end returns, and they have their own text. A light client that somebody froze shows up at the next return or handover. `boundary` is left out, because it can fail for long for good reasons. If tasks fail with "the RPC is behind", some node of the RPC named an epoch that is too high.
Start the relayer again. If that does not help, the state directory is that of another cluster: look at `recorded` in `validators.json`. Every command for Taira
below also needs `--solana-noted-keys <directory>/noted-keys.json`, if the relayer has written that file, because validators may have changed their keys.

| Situation | What to do |
|---|---|
| Epoch `E` still runs and `E + 1` is not recorded | `relay.mjs record-set`. If it says `IncompleteSet`, name the missing vote accounts |
| `E + 1` is recorded and its witness was spent during `E`, but Taira has not taken it | `iroha sccp light-client advance --network solana-testnet --solana-locator <locator> --solana-noted-keys <file>` through any node that answers, also after `E` has ended. There are about nine hours after the last spend, then validators stop serving the block. Taira's own nodes and the relayer try it by themselves. **Never run `relay.mjs witness` or `record-set` for `E + 1` once `E` has ended** |
| The relayer's own witness is lost or late, somebody else spent one during `E` | the same command without `--solana-locator`. It tries the witnesses of others, the last eight that were spent while a set signed that Taira holds |
| `E` has ended and nobody recorded `E + 1`, or nobody spent a witness of it during `E`, or the block is no longer served | nothing repairs this light client. No return to Taira and no refund of an expired transfer is possible until it has a new bootstrap: `record-set` for a following epoch, `iroha sccp solana save-set` in the same epoch, `light-client bootstrap build --reinitialize --solana-set <file>` in the next one, and its enactment within `ws_bound_ms` of that block. **Taira takes it only if the old light client is frozen or has aged out**, which is 72 hours after its last finalized block, and refuses it before that. So wait for that and take the bootstrap then, or enact `FreezeLightClient` first, which also discards the sets that Taira has learned. Until then burns wait and stay provable: their witnesses are spent again under the new sets. Taira also refuses new transfers to Solana once the light client has aged out (main §4.4), but what was sent before is still minted |

### 5.5 Equivocation

Evidence is two certificates of one slot that finalize different block ids under one stored set. It
freezes the light client (main §4.13.2). An advance that contradicts the stored head is refused.

### 5.6 Building proofs

Nothing here is trusted: Taira verifies every result.

**Sources.** The JSON-RPC serves accounts and names the nodes. The validators of an epoch
come from the program's epoch and set accounts, never from the RPC's list. Shreds
come from the validators' repair ports over UDP. The client answers their ping, asks several of them and
spreads the shreds of a block over those that hold it.

**Finality.** Block ids and certificates exist only inside blocks. The builder reads the event block and
then its descendants until the footer of one carries a certificate of a block that it has read.

**Which spend.** A proof needs the slot of the spend and the slot whose block set the spent nonce, since that
block's previous blockhash is the preimage. The transactions of an account do not serve to find them: anyone can
name the witness in thousands of transactions, for a few cents, and bury the right one. So the program keeps a
**locator**: `SCCPloc1 ‖ event record ‖ authority ‖ be64 nonce_slot ‖ be64 spent_slot ‖ be64 origin_slot`.
`CreateWitness` writes the current slot as `nonce_slot`. `Locate`, in the transaction that spends the nonce and signed
by the authority, moves `nonce_slot` to `origin_slot` and writes the current slot as the other two. The builder reads
the locator, checks that its event record and authority give its address, and proves that spend.

Taira trusts none of this. A wrong locator yields no proof, and only the owner of the witness can write one. If
the owner spends the nonce without `Locate`, the next note names a wrong origin and the one after it a right one.
If the last spend is too old, the owner spends the nonce again. So a burn never becomes unprovable, and Solana
needs no backfill.

**A transfer to Taira.** The sender signs `TransferToTaira` and `CreateWitness`, in one transaction or
two, and then one transaction `AdvanceNonceAccount`, `Locate`, which needs a later block. The proof is named by the
address of the locator, not by a transaction. Anyone can make a witness of any event, so a relayer can do all but
the burn for the sender. A witness and its locator hold 0.0039 SOL, which their owner takes back after the claim.

**Commands** (`iroha sccp`; none of them sends a Solana transaction):

| Command | Purpose |
|---|---|
| `solana save-set --output <file>` | saves the recorded set of the next epoch, or with `--current` that of this one |
| `light-client bootstrap build --solana-set <file>` | builds the bootstrap once that epoch has begun |
| `solana bridge` | prints the arguments of a bridge and, once it exists, checks the deployed program and account and prints the `RegisterRoute` action |

Both read what the program recorded, so the first bootstrap needs one `record-set` in the epoch before.

**Relayer** (`contracts/solana/sccp/scripts/relay.mjs`; its key pays the fees and holds no other power):

| Command | Purpose |
|---|---|
| `initialize --config <hex>` | creates the bridge from the arguments that `solana bridge` printed |
| `describe` | writes the token's name and symbol; 0.0156 SOL, of which 0.01 is a fee of the metadata program |
| `record-set [address…]` | records the validators of the next epoch unless someone has, and spends a witness (§5.4) |
| `sync --taira <url>` | installs Taira's newer generations, one after the other. **Run it every day**: Taira starts a generation each day (main §4.2), the program takes them only in order, and it freezes for good when the newest one it knows runs out after 14 days |
| `mint --bundle <file> --taira <url>` | brings a Taira proof bundle to Solana: missing generations, committee, checkpoint, mint |
| `burn --amount <XOR> --recipient <hex>` | burns XOR of the key's own wallet for a Taira account and spends the witness; prints the locator for `claim` |
| `witness --event <hex>` | creates the witness of a burn and spends its nonce; prints the locator for `claim` |

`client/hint.mjs` computes the 288 bytes of §3.3 in plain JavaScript, so a browser can relay as well.

The event record of a rotation names the second in which the cluster runs the transaction. The relayer cannot
know it before, so it sends one transaction for each of the next six seconds and the program accepts the one that fits.

**The relayer that runs by itself** (`scripts/relayer.mjs <settings.json>`, `client/service.mjs`) does all of this without
a person:

- it records the validators as soon as an epoch has begun, finds out who changed a key around that moment (§5.4), and hands the sets over itself, the
  oldest first, if Taira's nodes have not after an hour;
- it brings the bridge to Taira's newest generation;
- it mints every provable message, and voids and refunds those whose deadline has passed;
- it finds burns among the program's event records, which nobody can hide, makes their witnesses, claims for the
  recipient and takes the deposits back. A user therefore signs one transaction in each direction.

It needs a Solana key and a Taira account with fee money, and no other power. Rules that keep it going:

- each transfer moves on by one step at a time, so one that waits or fails holds up no other. Taira's own record and the finalized
  record on Solana say when it is done, whoever did it;
- a step that a network refused is tried again after a pause that doubles up to a day, because each try costs money. A node
  that does not answer is asked again after ten minutes at most;
- every transfer of anybody changes the route on Taira, and every advance the light client. A command whose cut is older than that is
  refused before it signs anything. That is no failure: the relayer takes a newer cut at once, up to five times. Then it runs no other
  command in this direction until its next round, and the oldest transfer goes first again after five to ten seconds. Messages are still
  minted, and no witness is spent again. After half an hour each transfer gets its turn, with ten minutes between two tries of the same one,
  and `watch-relayer.mjs` warns. If a cut and the command behind it take longer than the time between two changes, no number of runs helps;
- the command keeps its journal, and the blocks of Taira that it has checked, beside its client file unless that file names a
  `journal_dir` on a line of its own under `[sccp]`. A service manager can hand the file over in a directory that nobody can write.
  The command takes no path with `..`, and no journal that others may open. The relayer checks this at its start and says what is wrong.
  It does not start with a section `[basic_auth]` in that file either, because private reads take no login of a web server. The key of the
  account stands in the file itself: the command opens a `private_key_file` only if it belongs to its own user, and a credential of systemd does not;
- a witness of a transfer is spent again if no proof can be built from it, first after ten minutes and then after pauses that double up to
  six hours. The witness of a validator set follows the stricter rule of §5.4;
- no wait lasts for ever: a transaction, a page of Taira and a run of the command each have a limit, and the log names what was given up;
- a saved time that lies in the future comes from a clock that was wrong and holds up nothing for longer than a day. A cut of Taira's state that a killed
  process left behind is deleted at the next start. A buffer on Solana is written over and closed by the next proof of the same length, and until then
  its deposit stays there;
- transfers of others may use at most a set number of paid steps a day, counted apart for mints, refunds and claims, and never the reserve, 0.65 SOL,
  which is more than the deposit of the largest possible set. A step that sends nothing does not count. Upkeep never waits for
  this limit. Somebody with enough small transfers can use up one of the three for a day, and then its users wait or relay for themselves;
- claims and refunds also cost XOR on Taira, by the bytes of their proofs. The account pays at most `xor_per_day` a day and keeps `low_xor`. Then
  both wait for the next day or for more XOR, before anything is paid on Solana for them, and nothing is lost: a proven burn stays claimable, also by its
  owner. Mints cost no XOR and go on. The handover of validators (§5.4) never waits either, but the same account pays it, so its XOR counts for the day.
  A transfer that Taira has refused waits for the next day once half of a limit is used, so it cannot take every day from new ones;
- a record goes on where a lost transaction interrupted it. It lists the accounts with stake first and looks for closed ones only
  if the program finds stake missing, so accounts without stake do not make it longer;
- the start waits for as long as the networks do not answer. Only a wrong setting ends the relayer;
- anybody can send money to an address before its account exists. Only an account that its program made counts;
- it registers no committee but that of the bridge, so a lying Taira node cannot spend its deposits.

Burns below a set amount are left to their owners. Its state can be read again from the two networks, except the noted keys.
`status.json` tells the operator what it waits for, and under `claims` what the account on Taira has paid today, what it holds and why claims wait.

`scripts/pack-relayer.sh <directory>` packs it into one JavaScript file that needs only Node.js 22 or later, with a
systemd service and an example of the settings (`service/`). The service runs as a user of its own, reads its settings and its
two keys as systemd credentials, because the address of an RPC can hold a key, and keeps its state in `/var/lib/sccp-solana-relayer`. Its account on Taira needs `CanReadCertifiedOriginals`,
which the genesis key can grant at any time.

**Keeper.** The light-client keeper of a node (main §4.13.4) advances the light client at least every
three hours and hands over as soon as the next set is recorded and its witness spent. It looks for the witness of
whoever recorded the set. If no proof can be built from it, the builder tries up to eight other spent witnesses of the
same event, the newest first, and passes over those that were spent when no set that Taira holds signed. Strangers can still hide a good one behind eight others: `Locate` does not check that a spend took place, so a note alone looks like one in time and proves nothing. A witness can also be named, as the relayer does with its own: `iroha sccp light-client advance --solana-locator <address>`. Its watch reads the
transactions of each registered bridge and reports a committee signature that Taira never made (main §4.10).
Anyone can name the bridge in a transaction, so a flood of them slows the watch down. It passes over a transaction
of an unknown version with a warning. The command `iroha sccp monitor` does not read Solana.

## 6. Taira

The route follows main §4.14 with these additions: the network and domain of §1; the light client of §5;
and a `solana` deployment, tag 3:

| Field | Meaning |
|---|---|
| `program` | address of the program |
| `program_hash` | SHA-256 of the program's code without trailing zeros, as `solana-verify` prints it. Reviewed off-chain (main §4.14.4). `scripts/build.sh` prints it. The build is the same in every folder, because `program/Cargo.lock` is in Git, and it stops if the program differs from `program.sha256` |
| `bridge` | address of the bridge account and destination word. Taira recomputes it at registration from the program and the arguments of `Initialize` |

Light-client parameters: `ws_bound_ms` 72 hours, `set_retention_ms` 7 days, no checkpoint stride, at most 32
ancestry links. A bootstrap is refused once its block is older than `ws_bound_ms`, so a Parliament round that takes
longer cannot initialize this light client. An advance can carry 524,288 bytes, because a handover lists
every staked vote account.

Route escrows exist from genesis, so an existing network cannot add the route: **a network must be founded
with it**. Six founding recipes contain it (`live_runtime_upgrades.md` §3.4): `runtime_sccp_testnets_foundation_v1`,
with citizen referenda `runtime_sccp_testnets_citizen_referenda_foundation_v1`, with private payments
`runtime_sccp_testnets_private_payments_foundation_v1`, with both private payments and polls
`runtime_sccp_testnets_private_payments_polls_foundation_v1`, with the token registration too
`runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1`, and with polls that demand
ML-DSA-65 keys `runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1`. `iroha taira seat-parliament
--sccp-testnets` signs them. They own the verifier definition `iroha.sccp.light_client.solana-testnet.v1`. Core
refuses the light client on a network that has not selected it.

A release with this route changes nothing on other networks. The older recipes keep their selection ids and
their escrows. The confidential feature digest, the pruning shares, the exempt quotas and the texts of refusals are those of
the four baseline chains until a network has the Solana route. The frozen formats of installed networks know neither the network
nor the deployment. A node of an older release cannot decode the new tag, so all validators of a network must run the
release before anyone submits a transaction that names Solana. That is the same rule as for every earlier new tag.

## 7. Tests

| Test | Covers |
|---|---|
| `program/tests/bls_vectors.rs` | hash-to-G2 and 13 certificates against the shared vectors; wrong hints |
| `program/tests/vectors.rs` | 55 shared certificates, payloads, trees, history proofs, control leaves |
| `program/tests/transitions.rs` | the 32 shared EVM scenarios and 10 control scenarios, state after each step |
| `tests/validator.mjs` | every instruction and the refused transactions on a local validator, with certificates signed by the Python reference; also locators after a spend without a note and after closing, and the unattended relayer in both directions with a handover. With the metadata program (`SCCP_METADATA_PROGRAM`) and the packed relayer (`SCCP_PACKED`), which is killed after its first transaction and started again: 167 checks |
| `tests/validator.mjs --alpenglow` | the same under certificate finality, then §5.1–§5.2 on a block read through the repair port; 172 checks |
| `tests/relayer.mjs` | the decisions of the unattended relayer with stand-ins for both networks: limits, pauses, repeated and foreign claims, restarts, damaged state, noted keys and proofs, accounts that closed, handovers over the end of an epoch, clocks that jump, interrupted records; the vote instructions and the replay of blocks against a stand-in for the RPC; both looks of §5.3 and §5.4 and the alarm. 50 tests |
| `operator/*.json` | a test of `iroha_sccp_rpc` reads the four files and compares each with the action it is named after |
| `tests/epochs.mjs [sets \| closed]` | validator sets recorded in four consecutive epochs, each readable through its own; then two new validators whose accounts close as soon as their stake counts, one of which no reading saw |
| `iroha_sccp`, `light_client::solana` | the light client on blocks of that validator (`fixtures/sccp/solana_blocks_v1.json`) and on a synthetic cluster |
| `light_client::solana::testnet_tests` | the light client on recorded blocks and validator sets of public testnet around the change from epoch 1129 to 1130, a spent durable nonce and a transaction of version 1 (`fixtures/sccp/solana_testnet`) |
| `iroha_sccp_rpc`, `tests/live_solana.rs` | ignored by default: reads consecutive blocks from public testnet validators and compares ids and certificates |
| `iroha_sccp_rpc`, `solana` and `builders::solana` | JSON-RPC, repair protocol and proof building against local fakes |
| `integration_tests/tests/sccp_solana.rs`, `tests/end_to_end.mjs` | four Taira validators and a local cluster of the built program: saved validator set, bridge, registration, light client, a transfer above the limit that is refused, exactly 1,000 XOR to Solana, 10 back after a silence of Taira that its keepers end; three minutes in which no validator reaches Solana while Taira makes blocks, after which the same validators follow it again; an hour later, in Taira's next validator generation, a mint that the bridge refuses until `sync`, the same mint after it, and 5 XOR back; then token supply, liability and escrow agree |

## 8. Open before use

1. An installed relayer. `scripts/relayer.mjs` records the validators of every epoch and finishes transfers in
   both directions, and its package is ready, but nobody runs it yet. Several participants can run it at the same time. Somebody has to
   receive the alarm of the two looks (§5.3, §5.4). Their units ran on Debian 12 (systemd 252) with a stand-in for Node, but not on a server yet.
2. Four independent reviews found no way to steal or to mint twice, and cheap ways to stop returns to Taira. The third
   one found the signer rule of §5.4 sound. The causes that the code can remove are removed. What is left stands in §5.4 and §5.6.
3. An event of this program has not been proven from public testnet yet. Blocks, certificates, validator
   sets and a durable nonce that somebody else spent have been.
4. A proof of events that outlives SIMD-0723 (§5.3). Without one, neither a permanent testnet route nor a
   mainnet decision is possible.
