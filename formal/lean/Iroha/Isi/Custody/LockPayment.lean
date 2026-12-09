import Iroha.Isi.Custody.LockAuthority

/-! Native controlled waterfall calculation and the ordered balance deltas of a prepared payment.
The surrounding asset batch aggregate (retail, transfer controls, UID usage and reserve policies)
is a separate state transition. Its omission here limits the scope of these balance results. -/

namespace Iroha.Isi.Custody.Locks

deriving instance DecidableEq for Escrow.Attestation
deriving instance DecidableEq for Escrow.ConditionState
deriving instance DecidableEq for Escrow.Resolution
deriving instance DecidableEq for Escrow.Row

structure Leg where
  src : AccountId
  dst : AccountId
  amount : Nat
  policy : String

structure Split where
  sweep : Nat
  custodyFi : Nat
  custodyParty : Nat

private def holdingTotal (holdings draw : Nat) (same : Bool) :=
  if same then some holdings else checkedAdd holdings draw

private def excessOver (total : Nat) (cap : Option Nat) : Option Nat :=
  match cap with
  | some limit => if total > limit then checkedSub total limit else some 0
  | none => some 0

/-- A refund / same-UID transfer is already counted in holdings. -/
def splitAmount (holdings draw : Nat) (same : Bool) (cap : Option Nat) : Option Split := do
  let total ← holdingTotal holdings draw same
  let excess ← excessOver total cap
  let fi := min excess draw
  let sweep ← checkedSub excess fi
  let party ← checkedSub draw fi
  return ⟨sweep,fi,party⟩

theorem split_custody {holdings draw same cap out} (h : splitAmount holdings draw same cap = some out) :
    out.custodyFi + out.custodyParty = draw := by
  simp only [splitAmount,Option.bind_eq_bind,Option.bind_eq_some_iff,Option.pure_def,
    Option.some.injEq] at h
  obtain ⟨_,_,ex,_,sw,_,p,hp,rfl⟩ := h
  obtain ⟨hle,_,rfl⟩ := checkedSub_eq_some.mp hp
  simp only
  omega

def positiveLegs (xs : List Leg) := xs.filter (fun leg => leg.amount != 0)

abbrev BatchEncoding (α : Type) :=
  Escrow.Row → AccountId → Nat → Escrow.UidPolicy → Link → Terms → Nat → Nat → Nat → Option α

def waterfallWith (encode : BatchEncoding α) (s : State) (l : Ledger) (r : Escrow.Row) (beneficiary : AccountId) (draw : Nat)
    (f : Frame) (pins : Pins) : Option (List Leg × α) := do
  let e := s.escrow
  let old := e.tables.rows r.id
  guard (Capture.guard e.context.runtime (old.map (Escrow.captureRow e.context.openingHash)) (e.captures r.id))
  guard (draw != 0)
  guard (draw ≤ r.remaining && r.status == .locked)
  let t ← existing s r.id
  let _ ← authenticate s.contract l f.subject t
  let policy ← (← Escrow.memberPolicy e.uid r.definition beneficiary)
  guard (policy.revision == pins.policyRevision)
  let link ← activeLink s.fi r.definition beneficiary pins.linkRevision
  guard (link.waterfall && link.controller == some f.address)
  guard (beneficiary == r.seller || r.buyer == some beneficiary)
  let owner ← Escrow.memberPolicy e.uid r.definition r.seller
  let holdings ← Escrow.holdings e.tables l policy
  let v ← splitAmount holdings draw (owner.any (·.uid == policy.uid)) policy.limit
  let binding ← encode r beneficiary draw policy link t v.sweep v.custodyFi v.custodyParty
  guard (old == some r)
  guard (r.releaseAuthority == some f.subject && draw ≤ r.remaining && draw != 0)
  let sum ← checkedAdd v.custodyFi v.custodyParty
  guard (sum == draw)
  if v.sweep != 0 then
    let _ ← checkedSub (l.amount (Escrow.sourceKey r beneficiary)) v.sweep
  let _ ← checkedSub (l.amount (Escrow.sourceKey r r.custody)) draw
  return (positiveLegs [
    ⟨beneficiary,link.fi,v.sweep,"LinkedFi"⟩,
    ⟨r.custody,link.fi,v.custodyFi,"NativeEscrowCustody"⟩,
    ⟨r.custody,beneficiary,v.custodyParty,
      if beneficiary == r.seller then "NativeEscrowReturn" else "NativeEscrowCustody"⟩],binding)

def waterfall (s : State) (l : Ledger) (r : Escrow.Row) (beneficiary : AccountId) (draw : Nat)
    (f : Frame) (pins : Pins) : Option (List Leg) :=
  let encode : BatchEncoding Unit := fun row a q p link t sweep fi party =>
    guard (s.encodeBatch row a q p link t sweep fi party)
  (waterfallWith encode s l r beneficiary draw f pins).map Prod.fst

def payout (s : State) (l : Ledger) (r : Escrow.Row) (dest : AccountId) (q : Nat)
    (w : Option (Frame × Pins)) : Option (List Leg) := do
  if let some (f,pins) := w then return ← waterfall s l r dest q f pins
  guard (Escrow.retainedOK s.escrow r dest q)
  return [⟨r.custody,dest,q,Escrow.retainedClass s.escrow r dest⟩]

def movements (k : Kernel) (d : AssetDefId) : List Leg → Prog State Unit
  | [] => pure ()
  | x :: rest => do
    kernelMove k x.policy d x.src x.dst x.amount
    movements k d rest

def Moved (k : Kernel) (d : AssetDefId) : List Leg → Ledger → Ledger → Prop
  | [], l, final => final = l
  | x :: rest, l, final => ∃ mid,
    Escrow.Moved k x.policy d x.src x.dst x.amount l mid ∧ Moved k d rest mid final

theorem movements_ok {k d xs} {w w' : World State} {u : Unit} :
    (movements k d xs).run w = .ok (u,w') ↔
      ∃ l, Moved k d xs w.ledger l ∧ w' = {w with ledger := l} := by
  induction xs generalizing w with
  | nil => simp [movements,Moved,eq_comm]
  | cons x xs ih =>
    simp only [movements,bind_ok_iff,kernelMove_ok_iff,ih,Moved,Escrow.Moved]
    constructor
    · rintro ⟨_,_,⟨hq,ss,ds,hr,ha,mid,hm,rfl⟩,l,hl,rfl⟩
      exact ⟨l,⟨mid,⟨hq,ss,ds,hr,ha,hm⟩,hl⟩,rfl⟩
    · rintro ⟨l,⟨mid,⟨hq,ss,ds,hr,ha,hm⟩,hl⟩,rfl⟩
      exact ⟨(),_,⟨hq,ss,ds,hr,ha,mid,hm,rfl⟩,l,hl,rfl⟩

theorem movements_within {c : Effects} (hc : c.moves = true) (k d xs) :
    (movements k d xs).Within c := by
  induction xs with
  | nil => exact Prog.Within.pure _
  | cons x xs ih => exact Prog.Within.bind (kernelMove_within hc ..) (fun _ => ih)

end Iroha.Isi.Custody.Locks
