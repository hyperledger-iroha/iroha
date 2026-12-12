import Iroha.Isi.Custody.LockOpening
import Iroha.Isi.Custody.LockBatchApply
import Iroha.Isi.Custody.EscrowNativeOperations

/-! Ordinary and contract-controlled locks on the numeric/state overlay. Funding and retained
releases use the same native capability owner as marketplace escrows. The waterfall binding
uses the full UID policy and drives one aggregate transcript for every selected leg. -/
namespace Iroha.Isi.Custody.Locks.Native

structure State where
  native : NativeWorld.State
  contract : ContractTables
  orderMarker : Escrow.Id → Option (List UInt8)
  channelMarker : Escrow.Id → Option (List UInt8)
  /-- Funding locks pinned by registered private-settlement bundles (read-only here). -/
  pinned : Escrow.Id → Bool
  encode : Escrow.Row → AccountId → Nat → Asset.Uid.Policy → Link → Terms →
    Nat → Nat → Nat → Option EscrowNumeric.Bytes

def nativeLens : Lens State NativeWorld.State where
  get := State.native
  put s n := {s with native := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def bindings (s : State) : BatchEncoding EscrowNumeric.Bytes := fun r a q p l t x y z => do
  let .stored full := s.native.numeric.uid.policies (p.definition,p.uid) | none
  s.encode r a q full l t x y z

def fiTables (s : Asset.Fi.Observation) : FiTables where
  links d a := (s.links (d,a)).map fun v => v.decoded.map fun l =>
    ⟨l.asset,l.wallet,l.fi,l.ref,l.rev,l.fiRev,l.attRev,l.enabled,l.waterfall,l.reverseWaterfall,
      l.controller.map Address.mk⟩
  fis d a := (s.fi (d,a)).map fun v => v.decoded.map fun f => ⟨f.asset,f.fi,f.rev,f.enabled⟩
  attestations d a f r := (s.att (d,a,f,r)).map fun v => v.decoded.map fun att =>
    ⟨⟨att.asset,att.wallet,att.rev,att.enabled⟩,att.fi,att.ref⟩

def localTables (s : State) : Locks.State :=
  ⟨NativeWorld.escrowView s.native,s.contract,fiTables s.native.numeric.fi,s.orderMarker,s.channelMarker,
    s.pinned,fun r a q p l t x y z => (bindings s r a q p l t x y z).isSome⟩

def lw (w : World State) : World Locks.State := ⟨w.ledger,w.authz,localTables w.fam⟩
def nw (w : World State) := Joined.sub nativeLens w
def pack (w : World State) (v : World NativeWorld.State) := Joined.merge nativeLens w v
def onNative (p : Prog NativeWorld.State α) := p.lift nativeLens

def publishOpen (p : OpeningPlan) : Prog State Unit := do
  let w ← view
  let s ← expect (recordOpening (localTables w.fam) p) .policy
  setFam {w.fam with native := NativeWorld.sync {w.fam.native with escrow := s.escrow}}

def openLock (a : AccountId) (i : OpenArgs) (o : Option ControlledOpen) : Prog State Unit := do
  let w ← view
  let p ← expect (prepareOpen (lw w) a i o) .policy
  onNative (NativeWorld.el (Escrow.ensureAccount p.row.custody))
  onNative (EscrowNative.fund p.row)
  publishOpen p

structure Claim where
  row : Escrow.Row
  party : AccountId
  amount : Nat
  waterfall : Option (Frame × Pins)

def claim (s : Locks.State) (l : Ledger) (a : AccountId) (c : Corridor) (id : Escrow.Id) (m : Mode) :
    Option Claim := do
  let payment ← controller c s l a id m
  guard (positiveInput m)
  let r ← s.escrow.tables.rows id
  guard (r.kind == .lock)
  guard ((s.orderMarker id).isNone)
  guard ((s.channelMarker id).isNone)
  guard (!s.pinned id)
  guard (r.status == .locked)
  guard (mayMutate r c a m)
  let dst ← destination l s.escrow.context.now r m
  return ⟨r,dst,debit r m,payment⟩

def entry (d : AssetDefId) (x : Leg) : Option Batch.Entry := do
  let mode ← match x.policy with
    | "LinkedFi" => some Batch.Purpose.linkedFi
    | "NativeEscrowReturn" => some .payerReturn
    | "NativeEscrowCustody" => some .custody
    | _ => none
  return ⟨mode,⟨x.src,d,.global⟩,⟨x.dst,d,.global⟩,x.amount⟩

def waterfallPlan (w : World State) (p : Claim) (f : Frame) (pins : Pins) :
    Option (List Batch.Entry × EscrowNumeric.Identity) := do
  let (legs,bytes) ← waterfallWith (bindings w.fam) (localTables w.fam) w.ledger
    p.row p.party p.amount f pins
  return (← legs.mapM (entry p.row.definition),⟨w.fam.native.codec,bytes⟩)

def pay (p : Claim) : Prog State Unit := do
  match p.waterfall with
  | none => onNative (EscrowNative.pay p.row p.party p.amount)
  | some (f,pins) =>
    let w ← view
    let (entries,binding) ← expect (waterfallPlan w p f pins) .policy
    onNative (NativeWorld.nl (Batch.execute f.subject binding entries))

def mutate (a : AccountId) (c : Corridor) (id : Escrow.Id) (m : Mode) : Prog State Unit := do
  let w ← view
  let p ← expect (claim (localTables w.fam) w.ledger a c id m) .policy
  pay p
  let r ← expect (successor p.row (lw w).fam.escrow.context.now m) .arithmetic
  onNative (NativeWorld.el (Escrow.write r))

end Iroha.Isi.Custody.Locks.Native
