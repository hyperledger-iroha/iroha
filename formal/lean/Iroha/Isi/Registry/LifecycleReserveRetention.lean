import Iroha.Isi.Registry.MetadataCommon
import Iroha.Isi.Privacy.Protocol

/-! SoraFS, KAGEMUSHA and governed privacy reserve preflights in asset-definition retirement.
Decoders retain row absence, length refusal and malformed canonical bytes. Every subsequent
policy, journal and cross-table identity check is expressed on the decoded data. -/
namespace Iroha.Isi.Registry.LifecycleReserveRetention
open Metadata (Guards checks checks_ok checks_within)
open Iroha.Isi.Privacy (Protocol NamespaceScope)

structure Raw (α : Type) where
  bytes : Nat
  decoded : Option α

inductive Tier where | a | b | c deriving DecidableEq
inductive Class where | hot | warm | cold deriving DecidableEq

structure Policy where
  version : UInt8
  revision : UInt64
  predecessor : Option Nat
  economicsVersion : UInt8
  topUp : Nat
  rates : List (Class × Nat)
  tiers : List (Tier × Nat × Option Nat)
  monthly : Nat
  quarterly : Nat
  annual : Nat
  currency : AssetDefId
  custody : AccountId
  treasury : AccountId
  grace : Nat
  defaultAfter : Nat
  maxDebt : Nat
  maxPending : Nat
  maxAppeals : Nat
  /-- Remaining canonical policy fields, included in the policy digest. -/
  other : String

def ratio (n : Nat) : Bool := 0 < n && n ≤ 1000000

def Policy.valid (p : Policy) : Bool :=
  p.version == 1 && p.revision != 0 &&
    (if p.revision == 1 then p.predecessor.isNone else p.predecessor.any (· != 0)) &&
    p.economicsVersion == 1 && ratio p.topUp && p.rates.length == 3 && p.tiers.length == 3 &&
    (p.rates.map Prod.fst).Nodup && p.rates.all (·.2 != 0) &&
    (p.tiers.map Prod.fst).Nodup && p.tiers.all (fun (_,rate,cap) => ratio rate && cap.all ratio) &&
    [p.monthly,p.quarterly,p.annual].all ratio && p.custody != p.treasury &&
    p.grace < p.defaultAfter && p.maxDebt != 0 && 0 < p.maxPending && p.maxPending ≤ 256 &&
    0 < p.maxAppeals && p.maxAppeals ≤ 16

inductive EventKind where
  | policyActivated | providerRegistered | movementRequested | movementApproved | movementRejected
  | appealSubmitted | appealAccepted | appealRejected | rentCharged | lifecycleAdvanced | creditDrawn | creditRepaid

structure Event where
  sequence : UInt64
  height : UInt64
  index : UInt32
  occurred : UInt64
  policyDigest : Nat
  provider : Option Nat
  operation : Option Nat
  revision : Nat
  resultingStage : Option Nat
  kind : EventKind

def Event.valid (r : Event) (seq : Nat) : Bool :=
  r.sequence.toNat == seq && seq != 0 && r.height != 0 && r.occurred != 0 && r.policyDigest != 0 &&
    r.provider != some 0 && r.operation != some 0 &&
    match r.kind with
    | .policyActivated => r.provider.isNone && r.operation.isNone && r.revision == 0 && r.resultingStage.isNone
    | .providerRegistered => r.provider.isSome && r.operation.isNone && r.revision == 1 && r.resultingStage.isSome
    | .movementRequested | .movementApproved | .movementRejected | .appealSubmitted | .appealAccepted
    | .appealRejected => r.provider.isSome && r.operation.isSome && r.revision != 0 && r.resultingStage.isSome
    | _ => r.provider.isSome && r.operation.isNone && r.revision != 0 && r.resultingStage.isSome

structure Record where
  p : Policy
  digest : Nat
  activated : UInt64
  sequence : UInt64
  height : UInt64
  index : UInt32

structure SoraFs where
  singleton : Option (Raw Record)
  policyDigest : Policy → Option Nat
  event : Nat → Option (Raw Event)

def storedEvent (s : SoraFs) (seq : Nat) : Option Event := do
  let raw ← s.event seq
  if seq == 0 || raw.bytes > 16384 then none else
    let row ← raw.decoded
    if row.valid seq then some row else none

def terminal (s : SoraFs) (r : Record) : Bool := Id.run do
  let seq := r.sequence.toNat
  let some cur := storedEvent s seq | return false
  if cur.height != r.height || cur.index != r.index then return false
  if seq == 1 then return cur.index == 0
  let some prev := storedEvent s (seq-1) | return false
  return prev.sequence.toNat + 1 == cur.sequence.toNat &&
    ((prev.height < cur.height && cur.index == 0) ||
     (prev.height == cur.height && prev.index.toNat + 1 == cur.index.toNat))

def soraFsChecks (s : SoraFs) (d : AssetDefId) : Guards :=
  match s.singleton with
  | none => []
  | some raw =>
    ([(decide (raw.bytes ≤ 2097152),.malformed), (raw.decoded.isSome,.malformed)] : Guards) ++
    match raw.decoded with
    | none => []
    | some r => [(r.p.valid,.policy), (s.policyDigest r.p == some r.digest && r.activated != 0,.policy),
        (r.sequence != 0 && r.height != 0,.policy), (terminal s r,.policy), (r.p.currency != d,.policy)]

structure Kagemusha where
  /-- Key type is the exact RESERVE_ASSET tag, custody namespace, definition digest, zero entry. -/
  namespaceDigest : Nat
  definitionDigest : AssetDefId → Option Nat
  rows : Nat → Nat → Option (Raw UInt64)

def kagemushaChecks (s : Kagemusha) (d : AssetDefId) : Guards :=
  match s.definitionDigest d with
  | none => [(false,.malformed)]
  | some digest =>
    match s.rows s.namespaceDigest digest with
    | none => []
    | some raw =>
      [(s.namespaceDigest != 0 && digest != 0,.policy), (raw.bytes ≤ 128 && raw.decoded.isSome,.malformed),
       (raw.decoded.any (· != 0),.policy), (false,.policy)]

structure Owner where
  /-- The Rust enum's Orchard variant includes Ironwood, while PrivateIvm has a fixed protocol. -/
  orchard : Bool
  protocol : Protocol
  scope : NamespaceScope
  digest : Nat

def Owner.valid (o : Owner) (p : Protocol) : Bool :=
  o.protocol == p && o.digest != 0 &&
    match o.orchard, o.protocol, o.scope with
    | true, .orchard, .pool n | true, .ironwood, .pool n => n != 0
    | false, .ivm, .program n m => n != 0 && m != 0
    | _,_,_ => false

structure Custody where
  /-- Ordered physical custody-key subrange. None encodes a non-custody value in that range. -/
  rows : Protocol → List (Nat × Option (AssetKey × Owner))
  assetDigest : AssetKey → Option Nat

def privacyMany (c : Custody) (ds : List AssetDefId) : Guards := Id.run do
  let mut seen : List AssetKey := []
  let mut tests : Guards := []
  for p in [Protocol.ironwood,.orchard,.ivm] do
    for (digest,raw) in c.rows p do
      match raw with
      | none => tests := tests ++ [(false,.policy)]
      | some (k,owner) =>
        tests := tests ++ [(owner.valid p,.policy), (c.assetDigest k == some digest,.policy),
                           (!(seen.contains k),.policy)]
        seen := k :: seen
  return tests ++ [(!(seen.any (fun k => ds.contains k.definition)),.policy)]

def privacyChecks (c : Custody) (d : AssetDefId) := privacyMany c [d]

structure State where
  reserve : SoraFs
  permanent : Kagemusha
  privacy : Custody

def guards (s : State) (d : AssetDefId) :=
  soraFsChecks s.reserve d ++ kagemushaChecks s.permanent d ++ privacyChecks s.privacy d

def preflight (d : AssetDefId) : Prog State Unit := do
  let w ← view
  checks (guards w.fam d)

theorem preflight_ok (d) (w v : World State) : (preflight d).run w = .ok ((),v) ↔
    (∀ g ∈ guards w.fam d, g.1 = true) ∧ v = w := by isi_ok [preflight,checks_ok]

theorem preflight_within (d) : (preflight d).Within Effects.none := by unfold preflight; effects [checks_within]

theorem permanent_absent {d w v} (h : (preflight d).run w = .ok ((),v)) :
    ∃ dh, w.fam.permanent.definitionDigest d = some dh ∧
      w.fam.permanent.rows w.fam.permanent.namespaceDigest dh = none := by
  have gs := ((preflight_ok ..).mp h).1
  cases hd : w.fam.permanent.definitionDigest d with
  | none =>
    have bad := gs (false,.malformed) (by simp [guards,kagemushaChecks,hd])
    contradiction
  | some dh =>
    cases hr : w.fam.permanent.rows w.fam.permanent.namespaceDigest dh with
    | none => exact ⟨dh,rfl,hr⟩
    | some raw =>
      have bad := gs (false,.policy) (by simp [guards,kagemushaChecks,hd,hr])
      contradiction

end Iroha.Isi.Registry.LifecycleReserveRetention
