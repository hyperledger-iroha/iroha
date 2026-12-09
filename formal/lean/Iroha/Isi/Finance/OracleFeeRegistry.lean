import Iroha.Isi.Finance.OracleFeeTypes

/-! Contiguous price/payout chains, immutable custody, enacted proposal bindings, and the
effective-at-height lookup. The inputs to `governed` are structurally restored Parliament
attempt records. TODO: compose the separate Parliament reducer restoration validator to cover
malformed internal election, ballot, roster, and beacon state at that boundary. -/
namespace Iroha.Isi.Finance.Oracle.Fee
open Iroha.Isi.Asset

def authShape (c : Codec) (a : Authorization) : Bool :=
  a.fingerprint != 0 && a.certificate.valid c.certHashes && a.certificateId != 0 &&
  a.certificateId == c.certificateHash a.certificate && a.certificate.proposal == a.fingerprint &&
  a.enacted == a.certificate.height

def validPayout (c : Codec) (p : Payout) : Bool :=
  let k := p.custody
  ([k.treasury,p.vault,k.reward] ++ p.providers).all (fun a => (c.identityLength a).any (· ≤ 256)) &&
  p.codeHash != 0 && p.poolHash != 0 && p.entrypoint == "autonomous_validation_fee_tick" &&
  k.treasury != p.vault && k.reward != p.vault && k.treasury != k.reward &&
  k.wrapper.subject == k.treasury && p.poolContract.subject == p.vault && k.asset != k.xor &&
  p.version != 0 && p.providers.length == 5 &&
  (p.providers.mapM c.singleKey).any (fun ks => decide ks.Nodup) &&
  p.maxAttempt != 0 && p.maxAttempt ≤ p.maxDaily && p.minInterval != 0 && p.maxAge != 0 &&
  p.maxSlip < 10000 && p.minClaim != 0

def validPricing (p : Pricing) : Bool :=
  p.schema == 1 && p.network != 0 && p.revision != 0 &&
  (p.previous.isNone == (p.revision == 1)) && p.scale == 2 &&
  p.fee != 0 && p.fee % (10^26) == 0 &&
  Maintenance.validSchedule ⟨p.effective.toNat,p.revision.toNat,p.asset,p.treasury,p.included.toNat,
    p.overage.toNat,p.tiers.map (fun (a,b) => (a.toNat,b.toNat)),0⟩ &&
  p.notice.toNat + 30*86400000 ≤ p.effective.toNat &&
  (match Maintenance.bounds p.effective.toNat with | .ok (lo,_) => lo == p.effective.toNat | _ => false) &&
  p.exemptions == ["TREASURY_PAYOUT"] && p.custody.wrapper.subject == p.custody.treasury &&
  p.custody.treasury != p.custody.reward && p.custody.asset != p.custody.xor &&
  p.custody.treasury == p.treasury && p.custody.asset == p.asset

def validConversion (c : Codec) (x : Conversion) : Bool :=
  x.revision != 0 && validPayout c x.binding && authShape c x.auth &&
    c.lifecycleSeal x.binding == some x.lifecycleSeal && x.id == c.fingerprint (.payout x.auth.operator x.binding) &&
    x.auth.fingerprint == x.id

def conversionChain (c : Codec) (custody : Custody) :
    Nat → UInt64 → List Digest → List Conversion → Bool
  | _, _, _, [] => true
  | expected, prevH, seen, x::xs =>
    x.revision.toNat == expected && validConversion c x && x.binding.custody == custody &&
    prevH ≤ x.auth.enacted && !seen.contains x.id &&
    conversionChain c custody (expected+1) x.auth.enacted (x.id::seen) xs

def tariffAuth (c : Codec) (t : Tariff) : Bool :=
  authShape c t.auth && t.auth.fingerprint == c.fingerprint (.pricing t.auth.operator t.policy)

def priceChain (c : Codec) (first : Tariff) :
    Nat → Tariff → List Digest → List Tariff → Bool
  | _, _, _, [] => true
  | ver, prev, seen, x::xs =>
    x.policy.revision.toNat == ver && validPricing x.policy && !seen.contains x.hash &&
    x.policy.previous == some prev.hash && x.policy.asset == first.policy.asset &&
    x.policy.treasury == first.policy.treasury && x.policy.custody == first.policy.custody &&
    x.policy.network == first.policy.network && tariffAuth c x && c.policyHash x.policy == some x.hash &&
    prev.auth.enacted ≤ x.auth.enacted && prev.policy.effective < x.policy.effective &&
    ver+1 < 2^64 && priceChain c first (ver+1) x (x.hash::seen) xs

def validRegistry (c : Codec) (r : Registry) : Bool :=
  (c.registryLen r).any (· ≤ 1024*1024) &&
  r.history.all (fun h => h.archivedAt ≥ 2 && h.registryHash != 0 &&
    ((h.retired == 0) == h.previous.isNone) && (h.retired == 0 || h.genesis.isSome) &&
    (h.retired != 0 || h.retiredPayout != 0)) &&
  (r.payouts.head?.any fun first => conversionChain c first.binding.custody
    (((r.history.map Checkpoint.retiredPayout).getD 0).toNat+1) 0 [] r.payouts) &&
  let rev := ((r.history.map Checkpoint.retired).getD 0).toNat
  let anchor := r.history.bind Checkpoint.genesis
  match r.pricing with
  | [] => rev == 0 && anchor.isNone
  | first::xs =>
    (first.policy.revision != 1 || anchor.all (· == first.hash)) &&
    r.payouts.getLast?.any (fun e => e.binding.custody == first.policy.custody) &&
    first.policy.revision.toNat == rev+1 && validPricing first.policy &&
    first.policy.previous == r.history.bind Checkpoint.previous && tariffAuth c first &&
    c.policyHash first.policy == some first.hash && rev+2 < 2^64 &&
    priceChain c first (rev+2) first [first.hash] xs

def requiredPipeline : List (Body × Bool) :=
  [(.rules,false),(.agenda,false),(.interest,false),(.review,false),(.coordination,false),
   (.mpc,false),(.fma,false),(.oversight,false),(.policy,true)]

/-- Enacted projection of the immutable attempt, redraw budget, sealed certificate,
body-binding table and terminal lifecycle checks from ParliamentAttemptStateV1.validate.
The caller supplies the retained electorate/election and ballot state at the restoration boundary;
the independent rederivation of their contents from the beacon history is outside this model. -/
def enactedAttempt (c : Codec) (att : Attempt) (cert : Cert) : Bool :=
  let slots := (att.electionSlots ++ att.capacitySlots).eraseDups.length
  let baseline := if att.seq == 0 && slots != 0 then 1 else 0
  let ballots := (att.ballotSequences.filter (· > 0)).length
  let complete := att.pipeline.map Prod.fst
  att.frameSize.any (· ≤ 16*1024*1024) && att.id != 0 && att.proposal != 0 && att.effect != 0 &&
  headValid att.subject att.head && att.id == c.certHashes.attemptId att.proposal att.seq &&
  att.version == 1 && att.seq ≤ 16 && att.before.toNat + (slots-baseline) + ballots ≤ 16 &&
  att.pulseDelay != 0 && 3 ≤ att.pulseEpoch &&
  att.pipeline.all (fun (b,hidden) => hidden == (b == .policy || b == .confirmation)) &&
  att.bindings.length == complete.length && complete.all (fun b => (att.bindings.map Prod.fst).contains b) &&
  att.riskLocked == ((att.electionRoles ++ att.failedSortitions).contains .policy) &&
  decide att.candidateSnapshots.Nodup && att.candidateSnapshots.all (fun snap =>
    !snap.isEmpty && snap.length ≤ 65536 && (c.snapshotBytes snap).any (· ≤ 8*1024*1024) &&
    decide (snap.Pairwise (fun a b => a.id < b.id))) &&
  cert.proposal == att.proposal && cert.attempt == att.id && cert.seq == att.seq && cert.risk == att.risk &&
  cert.version == att.version && cert.effect == att.effect && cert.subject == att.subject &&
  cert.head == att.head && cert.bodies.map BodyBinding.role == complete &&
  cert.bodies.all (fun b => att.bindings.lookup b.role == some b) &&
  att.enactmentStage && att.enacted && att.terminal == some cert.height &&
  att.supersedingHead.isNone && att.executionFailure.isNone

def governed (c : Codec) (s : State) (kind : Kind) (a : Authorization) : Bool := Id.run do
  if !authShape c a || c.fingerprint kind != a.fingerprint then return false
  let cert := a.certificate
  let effect := c.effect kind
  let some subject := c.subject kind | return false
  if cert.effect != effect || cert.subject != subject then return false
  let some p := s.proposals a.fingerprint | return false
  if p.kind != kind || p.proposer != a.operator || !p.enacted then return false
  let some att := s.attempts cert.attempt | return false
  if !enactedAttempt c att cert then return false
  let base := if (att.pipeline.getLast?.map Prod.fst) == some .confirmation then att.pipeline.dropLast else att.pipeline
  if att.proposal != c.fingerprint kind || att.version != 1 || att.effect != effect ||
      att.subject != subject || !(att.risk == .constitutional || att.risk == .emergency) ||
      base != requiredPipeline then return false
  return att.proposal == cert.proposal && att.enacted && att.terminal == some a.enacted &&
    att.certificate == some cert

def active (c : Codec) (s : State) (l : Ledger) (restricted : AssetDefId → Bool) (height : UInt64) :
    Except Err (Option Payout) := do
  let key := "iroha:validation_fee_policy_registry_v1"
  let some (id,payload) := s.parameters key | return none
  check (id == key) .malformed
  let r ← lookup (c.decodeRegistry payload) .malformed
  check (validRegistry c r)
  for t in r.pricing do
    check (governed c s (.pricing t.auth.operator t.policy) t.auth)
  for x in r.payouts do
    let (name,bytes) ← lookup (s.parameters "sumeragi_npos_parameters")
    let d ← lookup (c.networkXor name bytes) .malformed
    check (x.binding.custody.xor == d)
    let spec ← lookup (l.spec d)
    check (spec.scale == some 9 && !restricted d)
    check (governed c s (.payout x.auth.operator x.binding) x.auth)
  return (r.payouts.reverse.find? (fun x => x.auth.enacted < height)).map Conversion.binding

end Iroha.Isi.Finance.Oracle.Fee
