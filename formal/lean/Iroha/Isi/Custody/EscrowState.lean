import Iroha.Isi.Custody.ConditionalUid
import Iroha.Isi.Custody.EscrowCapture
import Iroha.Isi.Custody.Movement

/-! State and common effects of native marketplace and conditional custody. The state
contains the immutable transaction/block read context. The same canonical encoding
inputs are supplied for mutable steps that preserve the opening. Consensus-visible
EscrowEvent notifications are omitted from state, as are diagnostics. -/
namespace Iroha.Isi.Custody.Escrow

structure Context where
  now : Nat
  kernel : Kernel
  custodyFor : Id → AssetDefId → AccountId
  openingHash : Opening → Option Nat
  fundingEncoding : Id → AssetKey → AssetKey → Nat → Bool
  retainedEncoding : Id → AssetKey → AssetKey → Nat → Nat → Status → Bool
  runtime : Capture.Runtime
  /-- Committed admissible public-key algorithms; custody is always a single Ed25519 key. -/
  allowedAlgorithms : Option (List String)

structure State where
  tables : Tables
  context : Context
  uid : UidTables
  captures : Id → Option Capture.Retained
  /-- Presence includes malformed encoded control rows: both malformed and valid rows refuse. -/
  controls : Id → Option (Option Nat)

def prepareCapture (s : State) (r : Row) (k : Capture.Kind) :=
  Capture.prepare s.context.runtime ((s.tables.rows r.id).map (captureRow s.context.openingHash))
    (s.captures r.id) (captureRow s.context.openingHash r) k

def written (s : State) (r : Row) (prep : Option (Option Capture.Retained)) : Option State := do
  let cap ← Capture.write s.context.runtime ((s.tables.rows r.id).map (captureRow s.context.openingHash))
    (s.captures r.id) (captureRow s.context.openingHash r) prep
  let t ← store s.tables r
  return { s with tables := t, captures := put s.captures r.id cap }

theorem written_rows {s s' : State} {r : Row} {pr}
    (h : written s r pr = some s') : s'.tables.rows = put s.tables.rows r.id (some r) := by
  simp only [written, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨cap,_,t,ht,he⟩ := h
  cases he
  exact store_rows ht

def write (r : Row) (prep : Option (Option Capture.Retained) := none) : Prog State Unit := do
  let w ← view
  let s ← expect (written w.fam r prep) .policy
  setFam s

theorem write_ok {w w' : World State} {r : Row} {pr} {u : Unit} :
    (write r pr).run w = .ok (u,w') ↔
      ∃ s, written w.fam r pr = some s ∧ w' = {w with fam := s} := by
  isi_ok [write]

theorem write_within {c : Effects} (hc : c.fam = true) (r : Row) (pr) :
    (write r pr).Within c := by unfold write; effects [Prog.Within.setFam hc]

/-- Read a generic handler's control row, distinguishing decode failure from a present controller. -/
def generic (s : State) (id : Id) : Prog State Unit := do
  match s.controls id with
  | none => pure ()
  | some none => fail .malformed
  | some (some _) => fail .policy

theorem generic_ok {w w' : World State} {s : State} {id} {u : Unit} :
    (generic s id).run w = .ok (u,w') ↔ s.controls id = none ∧ w' = w := by
  cases h : s.controls id with
  | none => simp [generic,h,eq_comm]
  | some b => cases b <;> simp [generic,h]

theorem generic_within {c : Effects} (s : State) (id) : (generic s id).Within c := by
  unfold generic; split <;> effects

def ensureAccount (a : AccountId) : Prog State Unit := do
  let w ← view
  let algos ← expect w.fam.context.allowedAlgorithms .policy
  require (algos.contains "Ed25519") .policy
  if !w.ledger.account a then ledger (.account a true)

def withAccount (l : Ledger) (a : AccountId) : Ledger :=
  if l.account a then l else {l with account := fun k => decide (k = a) || l.account k}

theorem ensure_ok {w w' : World State} {a} {u : Unit} :
    (ensureAccount a).run w = .ok (u,w') ↔
      (∃ algos, w.fam.context.allowedAlgorithms = some algos ∧ "Ed25519" ∈ algos) ∧
        w' = {w with ledger := withAccount w.ledger a} := by
  cases u
  cases h : w.ledger.account a <;> isi_ok [ensureAccount,h,withAccount,put]
  all_goals simp [LedgerEvent.apply]
  all_goals exact ⟨fun ⟨xs,hx,hm,he⟩ => ⟨⟨xs,hx,hm⟩,he.symm⟩,
    fun ⟨⟨xs,hx,hm⟩,he⟩ => ⟨xs,hx,hm,he.symm⟩⟩

theorem ensure_within {c : Effects} (hc : c.registers = true) (a) : (ensureAccount a).Within c := by
  unfold ensureAccount; effects [Prog.Within.ledger (.account _ true) hc]

def sourceKey (r : Row) (a : AccountId) : AssetKey := ⟨a,r.definition,.global⟩

def retainedOK (s : State) (r : Row) (dst : AccountId) (q : Nat) : Bool :=
  let old := s.tables.rows r.id
  Capture.guard s.context.runtime (old.map (captureRow s.context.openingHash)) (s.captures r.id) &&
    old.any (fun prior => r.definition == prior.definition && r.custody == prior.custody &&
      (dst == prior.seller || prior.buyer == some dst) && q ≤ prior.remaining &&
      s.context.retainedEncoding r.id (sourceKey r r.custody) (sourceKey r dst) q prior.remaining prior.status)

def retainedClass (s : State) (r : Row) (dst : AccountId) : String :=
  if (s.tables.rows r.id).any (fun prior => dst == prior.seller) then "NativeEscrowReturn" else "NativeEscrowCustody"

def retained (s : State) (r : Row) (dst : AccountId) (q : Nat) : Prog State Unit := do
  require (retainedOK s r dst q) .policy
  kernelMove s.context.kernel (retainedClass s r dst) r.definition r.custody dst q

/-- Exact ledger relation for the shared movement projection, including the two routed partitions. -/
def Moved (k : Kernel) (cls : String) (d : AssetDefId) (src dst : AccountId) (q : Nat)
    (l l' : Ledger) : Prop :=
  q ≠ 0 ∧ ∃ ss ds, k.route d src dst = some (ss,ds) ∧
    k.admits cls ⟨src,d,ss⟩ ⟨dst,d,ds⟩ q = true ∧
      l.move ⟨src,d,ss⟩ ⟨dst,d,ds⟩ q = .ok l'

theorem move_ok {k : Kernel} {cls d src dst q} {w w' : World State} {u : Unit} :
    (kernelMove k cls d src dst q).run w = .ok (u,w') ↔
    ∃ l, Moved k cls d src dst q w.ledger l ∧ w' = {w with ledger := l} := by
  rw [kernelMove_ok_iff]
  constructor
  · rintro ⟨hq,ss,ds,hr,ha,l,hl,rfl⟩
    exact ⟨l,⟨hq,ss,ds,hr,ha,hl⟩,rfl⟩
  · rintro ⟨l,⟨hq,ss,ds,hr,ha,hl⟩,rfl⟩
    exact ⟨hq,ss,ds,hr,ha,l,hl,rfl⟩

def Paid (s : State) (r : Row) (dst : AccountId) (q : Nat) (l l' : Ledger) : Prop :=
  retainedOK s r dst q = true ∧ Moved s.context.kernel (retainedClass s r dst)
    r.definition r.custody dst q l l'

theorem retained_ok {s : State} {r : Row} {dst q} {w w' : World State} {u : Unit} :
    (retained s r dst q).run w = .ok (u,w') ↔
      ∃ l, Paid s r dst q w.ledger l ∧ w' = {w with ledger := l} := by
  isi_ok [retained,move_ok,Paid]


theorem retained_within {c : Effects} (hc : c.moves = true) (s : State) (r : Row) (dst q) :
    (retained s r dst q).Within c := by unfold retained; effects [kernelMove_within hc]

end Iroha.Isi.Custody.Escrow
