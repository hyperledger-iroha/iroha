import Iroha.Isi.Custody.EscrowState

/-! Controller binding, debit grant, and owner-consented FI policy reads used by the
native lock handlers. Hash-derived contract addresses and canonical decoding are inputs. -/
namespace Iroha.Isi.Custody.Locks

structure Address where
  literal : Nat
  deriving DecidableEq

structure Terms where
  controller : Address
  releaseUntil : Option Nat
  cancelFrom : Option Nat

structure Frame where
  address : Address
  subject : AccountId

structure Hold where
  incident : Nat
  proposal : Nat
  attempt : Nat
  reason : String
  imposed : Nat
  expires : Nat

structure Binding where
  subject : AccountId
  version : Nat
  revision : Nat
  active : Option Nat
  retained : Option Nat
  owner : Option AccountId -- none is Parliament
  pendingOwner : Option (Option AccountId)
  delegated : Bool
  parliamentOrigin : Option (Nat × Nat)
  hold : Option Hold

/-- Unicode White_Space used by Rust str::trim. -/
private def whiteSpace (x : Char) : Bool :=
  let n := x.toNat
  (9 ≤ n && n ≤ 13) || [32,133,160,5760,8232,8233,8239,8287,12288].contains n ||
    (8192 ≤ n && n ≤ 8202)

def Binding.valid (b : Binding) : Bool :=
  b.version == 1 && b.revision != 0 && (b.active.isNone || b.active == b.retained) &&
    b.pendingOwner != some b.owner && !(b.owner.isNone && b.delegated) &&
    b.parliamentOrigin.all (fun (p,a) => p != 0 && a != 0) &&
    b.hold.all (fun h => h.incident != 0 && h.proposal != 0 && h.attempt != 0 &&
      h.reason.toList.any (fun c => !whiteSpace c) && h.imposed != 0 && h.imposed < h.expires &&
      h.expires - h.imposed ≤ 3600)

structure ContractTables where
  frame : Option Frame
  subject : Address → AccountId
  artifactDataSpace : Address → Nat → Option DataSpaceId
  root : Option Scope
  instances : Address → Option Nat
  bindings : Address → Option Binding
  addresses : AccountId → Option Address
  deriveId : Address → List UInt8 → Escrow.Id
  encodeControl : Terms → Option Nat
  decodeControl : Nat → Option Terms

def authenticate (s : ContractTables) (l : Ledger) (a : AccountId) (t : Terms) : Option Frame := do
  let f ← s.frame
  guard (f.address == t.controller)
  let code ← s.instances f.address
  let space ← s.artifactDataSpace f.address code
  let scope ← s.root
  guard (scope == .global || scope == .dataspace space)
  let b ← s.bindings f.address
  guard (b.subject == s.subject f.address && b.valid && b.active == some code && l.account b.subject)
  guard (f.subject == a && s.subject f.address == f.subject && b.subject == a && s.addresses a == some f.address)
  return f

theorem authenticate_subject {s l a t f} (h : authenticate s l a t = some f) :
    s.frame = some f ∧ f.address = t.controller ∧ f.subject = a ∧ s.subject f.address = a ∧
      s.addresses a = some f.address := by
  unfold authenticate at h
  repeat first | split at h | simp_all [guard, pure, failure, bind, Option.bind]
  all_goals grind

/-- Exact named permissions for an unscoped input AssetId, before ambient route resolution. -/
def canDebit (l : Ledger) (z : Authz) (a src : AccountId) (d : AssetDefId) : Bool :=
  let exact : Perm := ⟨"CanTransferAsset",[src.id,d.id]⟩
  let definition : Perm := ⟨"CanTransferAssetWithDefinition",[d.id]⟩
  let has := fun (ps : List Perm) => ps.contains exact || ps.contains definition
  a == src || (l.account a && has (z.direct a)) ||
    (z.roles a).any (fun r => (z.rolePerms r).any has)

structure Link where
  definition : AssetDefId
  account : AccountId
  fi : AccountId
  reference : Nat
  revision : Nat
  fiRevision : Nat
  attestationRevision : Nat
  enabled : Bool
  waterfall : Bool
  reverseWaterfall : Bool
  controller : Option Address

structure Fi where
  definition : AssetDefId
  account : AccountId
  revision : Nat
  enabled : Bool

structure Attestation extends Fi where
  fi : AccountId
  reference : Nat

structure FiTables where
  links : AssetDefId → AccountId → Option (Option Link)
  fis : AssetDefId → AccountId → Option (Option Fi)
  attestations : AssetDefId → AccountId → AccountId → Nat → Option (Option Attestation)

def activeLink (s : FiTables) (d : AssetDefId) (a : AccountId) (rev : Nat) : Option Link := do
  let v ← (s.links d a).join
  guard (v.revision != 0 && v.fiRevision != 0 && v.attestationRevision != 0 && v.reference != 0 &&
    v.account != v.fi && (!(v.waterfall || v.reverseWaterfall) || (v.enabled && v.controller.isSome)))
  guard (v.definition == d && v.account == a)
  guard (v.enabled && v.revision == rev)
  let fi ← (s.fis d v.fi).join
  guard (fi.definition == d && fi.account == v.fi && fi.revision != 0)
  let att ← (s.attestations d a v.fi v.reference).join
  guard (att.definition == d && att.account == a && att.fi == v.fi && att.reference == v.reference &&
    att.reference != 0 && att.revision != 0 && att.account != att.fi)
  guard (fi.enabled && fi.revision == v.fiRevision && att.enabled && att.revision == v.attestationRevision)
  return v

structure Pins where
  policyRevision : Nat
  linkRevision : Nat

structure State where
  escrow : Escrow.State
  contract : ContractTables
  fi : FiTables
  /-- Both canonical and malformed markers block a generic lock mutation. -/
  orderMarker : Escrow.Id → Option (List UInt8)
  channelMarker : Escrow.Id → Option (List UInt8)
  /-- `reject_pinned_lock`: a registered private-settlement bundle pins this funding lock (its
  staged `AccountLock` row). A generic lock mutation refuses it; only that bundle's Finalize
  moves it, and Abort or the bundle's expiry releases it. -/
  pinned : Escrow.Id → Bool
  encodeBatch : Escrow.Row → AccountId → Nat → Escrow.UidPolicy → Link → Terms → Nat → Nat → Nat → Bool

def readControl (s : State) (id : Escrow.Id) : Option (Option Terms) := do
  let some encoded := s.escrow.controls id | return none
  let n ← encoded
  return some (← s.contract.decodeControl n)

def existing (s : State) (id : Escrow.Id) : Option Terms := do
  let t ← (← readControl s id)
  let r ← s.escrow.tables.rows id
  guard (r.kind == .lock && r.releaseAuthority == some (s.contract.subject t.controller))
  return t

inductive Mode where
  | draw (amount expected : Nat)
  | cancel (expected : Nat)
  | expire
  deriving DecidableEq

inductive Corridor where
  | ordinary | controlled (waterfall : Option Pins)

def controller (c : Corridor) (s : State) (l : Ledger) (a : AccountId) (id : Escrow.Id)
    (m : Mode) : Option (Option (Frame × Pins)) := do
  match c with
  | .ordinary =>
    guard (← readControl s id).isNone
    return none
  | .controlled pins =>
    let t ← existing s id
    let _ ← authenticate s.contract l a t
    let now := s.escrow.context.now
    let inWindow : Bool := match m with
      | .draw .. => t.releaseUntil.all (now ≤ ·)
      | _ => t.cancelFrom.all (· ≤ now)
    guard inWindow
    let f ← authenticate s.contract l a t
    return pins.map (f,·)

/-- Entering any controlled draw, cancellation or expiry requires the retained controller's
active frame. This also covers requests that omit waterfall terms. -/
theorem controller_authority {s l a id m pins out}
    (h : controller (.controlled pins) s l a id m = some out) :
    ∃ t f, existing s id = some t ∧ authenticate s.contract l a t = some f ∧
      f.subject = a ∧ f.address = t.controller := by
  cases he : existing s id with
  | none => simp [controller,he] at h
  | some t =>
    cases hf : authenticate s.contract l a t with
    | none => simp [controller,he,hf] at h
    | some f => exact ⟨t,f,rfl,hf,(authenticate_subject hf).2.2.1,(authenticate_subject hf).2.1⟩

end Iroha.Isi.Custody.Locks
