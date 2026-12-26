# Typed Kaigi calls

This specification covers the governed addition `iroha.kaigi.sessions.v1`. It
stores a call in four typed tables, gives each member its own media key, lets
members read their own call, and pays a host for service that members acknowledge.

A root that has not selected the addition runs the baseline call record in
[kaigi_privacy_design.md](kaigi_privacy_design.md). The proof circuits, the
identities they bind and the governed proof keys are the same for both. Encrypted
media and its route are specified in
[kaigi_over_soranet.md](soranet/kaigi_over_soranet.md).

## What the addition changes

| Problem of the baseline record | Typed call |
| --- | --- |
| The whole call is one JSON value of up to 1 MiB in domain metadata. Each change rewrites it, and nothing ever removes it. | One bounded header and pages of 256 seats. A join or leave writes one header, one page and one seat row. A closed call is removed after seven days. |
| A public room with a private roster fills up for good after 4,096 past members or 8,194 nullifiers. | No nullifier list. Up to 65,536 retained seat rows, and a join after a departure reuses the member's row. |
| Host end and usage proofs bind the current roster root. Members who come and go can keep a host from ending its call. | They bind the constant call instance. |
| A member needs a read grant for the whole domain row and for each member's account row. | The ledger opens a call's own rows to its host, members, invited accounts and payers. |
| One member's account-ID rekey stops certified media for the room, and a multisig account can never take part. | A member's media key is separate from the account and is part of the roster. No account row is read. |
| A transparent room has no membership counter. | Every room has an epoch in its header. |
| Only the host reports usage, and no payment exists. | A member pays a deposit and signs vouchers. The host claims against them. |
| Sending something to an account ID that was given up in a rekey registers it again. That locks the rekeyed account out of its calls, and whoever holds the old key gets an account. | A transfer, mint or other receipt refuses to register such an ID, as `Register` always did. An ID that came back earlier has no part in the call of its successor, and cannot be rekeyed. |

A call runs to its end under the rules that created it. The seven rebound
instructions look the call up in `world.kaigi_calls` first and otherwise run the
baseline handler. `CreateKaigi` refuses a name that either store holds. This is
dispatch by where the committed State keeps the call, not a guess about its encoding.

## Tables

Keys and values use canonical Norito. `iroha_data_model::kaigi::session` owns the
types and their bounds, and `iroha_core::smartcontracts::isi::kaigi::session` owns
every write.

| Table | Key | Value |
| --- | --- | --- |
| `world.kaigi_calls` | `KaigiId` | `KaigiCallV1`: host, instance, policy, epoch, seats on each page, route, tariff and counters |
| `world.kaigi_roster_pages` | call, page number | `KaigiRosterPageV1`: at most 256 live seats in strictly increasing owner order |
| `world.kaigi_seats` | call, owner | `KaigiSeatV1`: next participation sequence, page of the live seat, host's decision |
| `world.kaigi_deposits` | call, payer | `KaigiDepositV1`: voucher key, money in and out, metered time |

The header lists the number of seats on every page. A reader that verified the
header therefore knows exactly which pages exist, and a missing or shortened page
is an error. An empty page has no row, and empty pages at the end leave the list.
A header and its at most 16 pages fit one certified State read.

A seat row is removed once it says nothing that a missing row would not say. In a
private call an advanced sequence is kept, because an old proof depends on it.

| Bound | Value |
| --- | --- |
| Members at one time, without the host | 4,096 |
| Retained seat rows of one call | 65,536 |
| Title, description and metadata together | 8 KiB |
| Lifetime of a call | 24 hours |
| Open deposits of one call | 65,536 |
| Seat rows that one instruction removes from a closed call | 256 |
| Time a closed call stays readable | 7 days |
| Claim window | 10 minutes to 24 hours |

Restore checks each row against its own bounds and against the other tables: page
counts, live seats, the retained count and open deposits. It rebuilds the account dependency
index from the same rows. It also requires that custody holds at least what all open deposits
account for. That sum is exact even where it is no quantity itself.

## Three identities

- The **owner** is the account that first took the seat. It never changes. Proofs,
  seat rows, deposits and the media protocol name the owner.
- The **signing authority** is the owner's current account ID. The ledger resolves
  the rekey history when it executes an instruction and refuses an earlier ID, also one
  that is registered again. Two
  rows for one history count as one member: a live seat decides first, then a ban,
  then an invitation. A join cancels every other invitation of that history.
- The **media key** signs media handshakes off the ledger. `SetKaigiMediaKeyV1`
  stores the hash of a member's public key in its seat, or in the header for the host.
  It can be replaced or cleared while the member is in the call. Leaving removes it.

A media key belongs to one call. Clients create a new one for each call and after a
rekey, since a former key holder could have named its own. An account key never has to
be online for media.

## Admission

An authenticated room, the default, needs an invitation: a `JoinKaigi` that names
the participant and that the host signs. It admits once. A public room needs
only the participant's own signature.

A host removes a member or cancels an invitation with `LeaveKaigi`. In a public room
this bans the account until the host invites it again. The ban does not depend on
whether the account is in the call at that moment, so nobody escapes it by leaving
first. Removal needs no proof and works even if the member's account was unregistered. A departure never
needs new storage, so no storage limit can keep a member in a call.

Private calls keep the proof rules of the baseline. The participation sequence
starts at one and advances at each departure. A nullifier is a function of the
network, call, host, owner, sequence and action, so a proof fits exactly one state of one
seat and no list of used nullifiers is needed. Usage proofs bind the segment counter in
the same way. The proof input that the baseline calls the roster root is
`KaigiCallV1::authorization_root`, which equals the instance.

The **instance** hashes the network, name, host and creation time. A name can serve
again after its closed call was removed. Vouchers, deposits, media sessions and the
host's end proof bind the instance and are worth nothing in the next call.

A private join or leave proof binds the name, host, member and sequence, but not the
instance. If the same host uses the name again after removal, an old proof can fit again. It
still needs the member's signature, and whoever can sign for the member can also prove a join
with a secret of its own. An old leave proof fits only if the member used the same secret
again, so take a new one for every join. A separate name for each call avoids the question.

The **epoch** advances at each join, departure and change of a media key, and when the
call ends. Within one instance an epoch names one exact roster.

## Who may read a call

The proof request in [ledger_state_finality.md](ledger_state_finality.md#selected-state-rows)
serves these rows without a separate grant. The present State decides, once before the
proof is built and again before it leaves the node.

| Row | Readers |
| --- | --- |
| Call | Host, live members, invited accounts, accounts with an open deposit. In a public room, any registered account that is not banned. |
| Roster page | Host and live members |
| Seat | Its owner and the host |
| Deposit | Its owner and the host |

An eviction ends the right at once. The refusal is the same whether or not a row
exists. Anyone else, such as an auditor, needs `CanReadStateRow` for the exact row.
A grant to read never makes an account a member.

`iroha::kaigi::certified::CertifiedKaigiMediaRoster` reads the header and its pages,
verifies them against one independently verified block and the selected schema, and
refuses an earlier block. It gives no view after a failed or cancelled read. The caller
supplies the block, normally from a `SumeragiFinalityVerifier` that starts at the signed
genesis.

For the host and for a live member it reads the header alone for as long as the header's
epoch stays the same, and keeps the pages that it has verified. That is safe for two reasons:
the epoch names one exact roster, and these readers lose the pages only with a change of the
roster or together with the header. A read grant for the pages can end alone. So a reader
without a seat of its own ID, such as an auditor or a member whose account got another ID,
asks for the pages every time. A read that needs pages asks for them together with the header.
If the header shows a roster that the reader did not expect, a second request at the same
block follows.

A read of the next block takes time, and Torii serves rows only at its own height, so a
read can miss. If the second request misses, the next read asks for everything at once. A
reader still falls behind if a block and the request that answers it together take longer
than the next block. The previous view stays in force while a read is under way, for at
most ten seconds from the first block that it does not cover. An answer that does not verify
and any refusal end it at once. `iroha::kaigi::live::KaigiLive` does these reads
beside the media of a running call. So a member hears someone who was evicted for at most ten
seconds after the first block with the eviction reached that member.

These rules limit what Torii serves. They do not hide a call from a validator,
which holds the complete State, or from anyone who can read the block history.

Torii also has two reads without a proof, for clients that prepare a transaction:

- `GET /v1/kaigi/calls/{call_id}` shows the call. `instance_hex` is present exactly for a
  typed call, and `tariff` once the host has set it.
- `GET /v1/kaigi/calls/{call_id}/participation` shows the signing account its own standing
  and, as `deposit`, its own open deposit. The host reads a deposit as a certified row instead.

A node that gives a wrong tariff, instance or deposit there gains nothing. The member signs
the tariff and the instance, and the ledger refuses a deposit if either differs from the
stored one. A voucher for a wrong serial number pays nobody. Media keys never come from these
reads.

## Payment

### What a member agrees to

The host sets one tariff with `SetKaigiTariffV1`: an asset, a price for one minute and a
claim window. It cannot change. The asset must have one balance across all data spaces.

A member agrees by signing `FundKaigiUsageV1` with its account. The instruction repeats
the instance and the complete tariff and names a separate Ed25519 voucher key. The first
deposit must pay for at least one minute. The money moves to a protocol account that has
no key. The deposit is the most the member can lose.

During the call the member signs vouchers with the voucher key. A voucher names the
network, the instance, the payer, the serial number of the deposit and the total
milliseconds of service received since the deposit. It acknowledges received service and
nothing else.

### What counts as service

The member's client counts time only between authenticated media frames that arrive at
most five seconds apart. Silence, an interrupted route and a completed handshake
count for nothing. `KaigiUsagePayer` keeps this count and signs at most what it saw,
and `KaigiUsagePayee` keeps the newest valid voucher.

The ledger applies its own limit. It meters the time in which the member had a seat
since the deposit, and credits the smaller of the acknowledged and the metered time.

```text
credited = min(acknowledged, metered)
earned   = min(floor(price_per_minute × credited / 60000), funded)
payment  = max(earned − already paid, 0)
```

The price always applies to the cumulative time, so rounding happens once and never
adds up over several claims. `SetKaigiTariffV1` refuses a price for which any charge
within 24 hours could leave the asset's numeric range, so no claim can fail for that reason.
`FundKaigiUsageV1` refuses a top-up after which the rest of the deposit would be no quantity. This
takes an asset without a limit on decimal places, a payment of a tiny fraction and a top-up of more
than 6.7 × 10^125 units.

### Cases

| Case | Result |
| --- | --- |
| Host reports usage with `RecordKaigiUsage` | A statistic. It moves no money. |
| Forged voucher, or one for another network, call, deposit or member | Rejected |
| Same voucher twice, or an older one | Accepted. It pays only what the earlier claim could not pay yet, because the member had been in the call for less than the acknowledged time or the deposit was too small. Otherwise it pays nothing. A rejection would let a member spoil the host's batch of claims by submitting a voucher first. |
| Interrupted call or partial delivery | The member stops signing. The host can claim what was acknowledged. |
| Member stops signing but keeps receiving | The host sees unacknowledged time and stops sending. It risks the service since the last voucher. |
| Host disappears | After the claim window, anyone can send the rest back to the member. |
| Member leaves or is evicted | The claim window starts. The host can return the rest earlier. |
| Member rejoins during the window | The deposit continues and the window ends, also when the member has a new account ID by then. |
| Host or member rekeyed | Payment goes to the current account ID. |
| Member's own receiving limits | They do not stop a refund, which returns what the member owned. |
| Host's own receiving limits | They stop a claim. The host has to make room before the claim window ends. |
| Member's account ID has gone and its history is too long to follow (more than 4,096 entries) | The refund waits until the closed call is due for removal. Then it closes the deposit and the money stays in custody. No other rule could end such a deposit. |
| Stolen voucher key | The thief can acknowledge at most the metered time, within the deposit. |

There is no dispute instruction. The ledger cannot judge whether media arrived, so the
design limits what can be in dispute: the member risks one unacknowledged deposit window
and the host risks the service since the last voucher. An application that needs
arbitration must provide it outside this protocol.

Anyone can submit a voucher or a due refund. The money always goes to the call's host or
to the payer, whoever submits.

## Closing and removal

`EndKaigi` closes a call for its host. After 24 hours any registered account can close it
with only the call ID. Closing removes the roster pages and the route in the same
instruction and releases the members' accounts. The header and the seat rows stay for seven
days, so everyone who was in the call can still learn from certified State that it closed.
After that `PruneKaigiV1` removes seat rows, 256 at a time, and finally the header once no
deposit is open. Anyone can submit it.

A call, its host and its payers are account dependencies while they have a duty or a claim.
The domain of a call cannot be unregistered before the header is gone.

## Rejections

An application can tell these cases apart by the variant and the message.
`Kaigi expired; finalize with EndKaigi`, `participant limit reached`,
`Kaigi admission requires a fresh host invitation`, `Kaigi host revoked admission`,
`participant already joined` and
`Kaigi authorization digest differs from authenticated participant standing` keep the
meaning they have in the baseline.

## Activation

Parliament selects the addition for the Global root as
[live_runtime_upgrades.md](live_runtime_upgrades.md) describes. It depends only on the
baseline and on keyed State being installed, which certified reads need. The two governed
proof keys and `zk_validity_policy_v1` must be in the signed genesis. The default executor
refuses to register them later.

A network has no shorter way. A founding key that could schedule release additions would
be a new authority beside Parliament.

## Remaining limits

- The issuer of the tariff's asset stays in charge of it. While the issuer makes the asset
  private only, or bars the custody account or the recipient from using it, claims and refunds
  are refused and the deposits stay open. Native escrow has the same limit. Choose an asset
  whose issuer the members trust.
- Custody is one balance for each asset. While it holds more than 6.7 × 10^125 units of an asset,
  claims and refunds of fine fractions of it can be refused. The same goes for an account that gets
  the money and holds as much. Only an issuer who creates such a supply makes this possible.
- An account's history can get longer than one instruction follows. Its own aliases and rekeys
  count, and so do the later holders of an alias that it once had. An ID that came back and was
  rekeyed again, both before activation, has two successors. Accounts with such a history can no
  longer act in a call. The host can remove them, the ledger still pays an owner whose account
  exists, and a node restores such State without complaint. A host with such a history has to
  leave the call to its time limit, after which anybody can end it.
- Accounts, seats, media-key hashes, deposits and all times are visible to validators and in
  the block history. The private mode hides the link between a proof and the member's
  secret, not the member. Unlinkable participation needs another credential design.
- A call blocks removal of its domain until it is closed and settled and seven days passed.
- Certified reads take a direct single-key signer. A multisig account can join, name a media
  key and pay, but an account that can sign alone has to read the roster for it.
- Each change of the epoch makes every speaker send one small key package to each listener. A
  member who changes its media key in every block can make this costly in a room of thousands. It
  pays a fee each time, and the host can remove it.
- A client learns of an eviction from the blocks it verifies. A node that withholds blocks delays
  that. Take finality from more than one node where it matters.

## Tests

| Claim | Test |
| --- | --- |
| Handlers, bounds, lineage, removal, restore | `cargo test -p iroha_core --lib kaigi::session` |
| Tariff, deposits, vouchers, refunds, conservation | `cargo test -p iroha_core --lib kaigi::settlement` |
| Read rules through the HTTP route | `cargo test -p iroha_torii --lib kaigi` and `ledger_state_rows` |
| Certified reader, media, rooms, running calls, usage clients | `cargo test -p iroha --lib kaigi` |
| Parliament's vote, four validators, restarts and strict replay | `integration_tests/tests/taira_keyed_state_campaign/parliament/kaigi.rs` |
