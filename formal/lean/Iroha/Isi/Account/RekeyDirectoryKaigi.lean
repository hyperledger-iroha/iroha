import Iroha.Isi.Account.AliasRelay

/-! Retained Kaigi dependencies of an aliasless controller. The first indexed dependency
for each identity is decoded and validated, including the call's roster and relay manifest.
The native helper traverses identities in ascending storage order. -/
namespace Iroha.Isi.Account.Rekey.Directory
open Iroha.Isi.Account.Alias

structure Participant where
  original : AccountId
  sequence : Nat
  commitment : Option Nat

structure Hop where
  relay : AccountId
  key : Nat
  weight : Nat

structure Call where
  domain : Domain
  name : String
  host : AccountId
  limit : Option Nat
  participants : List AccountId
  billing : Option AccountId
  roster : List Nat
  nullifiers : List Nat
  usage : List Nat
  root : Nat
  active : Bool
  ended : Option Nat
  created : Nat
  privateRoster : Bool
  hostCommitment : Option Nat
  privateEntries : List Participant
  participantMetadata : List AccountId
  segments : Nat
  relays : Option (List Hop)

structure Kaigi where
  /-- Raw metadata size and canonical decoding. -/
  calls : Domain → String → Option (Nat × Option Call)
  metadataKey : String → Option String
  /-- `session::rows::depends_on` of a stored typed call, by domain, name and account. -/
  typed : Domain → String → AccountId → Bool := fun _ _ _ => false
  rosterHash : List Nat → Nat

def validateCall (calls : Kaigi) (b : Bindings) (c : Call) : Check Unit := do
  let cap := c.limit.getD 4096
  check (cap > 0 && cap ≤ 4096)
  check (c.participants.length ≤ cap)
  check (c.participants.Pairwise (fun a b => a.id < b.id))
  check (!c.participants.contains c.host)
  check (c.billing.all (· == c.host))
  check (c.roster.length ≤ cap)
  check c.roster.Nodup
  check (c.nullifiers.length ≤ 8194)
  check c.nullifiers.Nodup
  check (c.usage.length ≤ 4096)
  check c.usage.Nodup
  check (calls.rosterHash c.roster == c.root)
  if c.active then check c.ended.isNone
  else check (c.ended.any (· ≥ c.created))
  if !c.privateRoster then
    check (c.hostCommitment.isNone && c.roster.isEmpty && c.nullifiers.isEmpty &&
      c.usage.isEmpty && c.privateEntries.isEmpty)
  else
    let host ← need c.hostCommitment .malformed
    check (!c.nullifiers.isEmpty)
    check (!c.roster.contains host && c.privateEntries.all (·.original != c.host))
    check (c.privateEntries.length ≤ 4096)
    check (c.privateEntries.all (fun x => x.sequence != 0 &&
      (x.sequence != 2^64-1 || x.commitment.isNone)))
    check (c.privateEntries.Pairwise (fun a b => a.original.id < b.original.id))
    let live := c.privateEntries.filterMap Participant.commitment
    check live.Nodup
    check (c.roster.mergeSort (· ≤ ·) == live.mergeSort (· ≤ ·))
    check (!c.active || c.nullifiers.length + c.roster.length + 1 ≤ 8194)
    check c.participants.isEmpty
  check (c.participantMetadata.length ≤ cap + 1)
  check (c.participantMetadata.all (fun a => a == c.host || c.participants.contains a))
  check (!c.privateRoster || c.segments == c.usage.length)
  if let some hops := c.relays then
    check (3 ≤ hops.length && hops.length ≤ 8)
    let mut seen : List AccountId := []
    for hop in hops do
      check (b.hpkeValid hop.key) .verification
      check (hop.weight != 0)
      check (!seen.contains hop.relay)
      seen := hop.relay :: seen

def indexed (w : World Bindings) (calls : Kaigi) (id : AccountId) (dep : Dependency) : Check Unit := do
  if dep.kind == 3 then return ← check (calls.typed dep.domain dep.key id)
  if dep.kind < 2 then return ← RelayHome.dependency w.fam id dep
  check (w.fam.domainExists dep.domain) .notFound
  let (size,data) ← need (calls.calls dep.domain dep.key)
  check (dep.kind == 2)
  check (size ≤ 1024*1024)
  let c ← need data .malformed
  let k ← need (calls.metadataKey c.name) .malformed
  check (c.domain == dep.domain && k == dep.key)
  validateCall calls w.fam c
  check (c.active && (c.host == id || c.participants.contains id ||
    c.privateEntries.any (·.original == id) || c.relays.any (fun hs => hs.any (·.relay == id))))

def beforeAliasless (w : World Bindings) (calls : Kaigi) (old : AccountId) : Check Unit := do
  let edges ← RelayHome.graph w.fam old
  for id in (RelayHome.component edges old).mergeSort (fun x y => x.id ≤ y.id) do
    if let some dep := (w.fam.kaigiDependencies id).head? then
      indexed w calls id dep
      let l ← RelayHome.successor w edges old
      let r ← RelayHome.successor w edges id
      check (!l.isSome || l != r)

end Iroha.Isi.Account.Rekey.Directory
