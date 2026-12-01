import Iroha.Isi.Custody.Joined
import Iroha.Isi.Custody.EscrowState
import Iroha.Isi.Custody.EscrowNumericIdentity

/-! Escrow and numeric programs share one ledger, authority store and native custody map.
The numeric enrollment and beneficial-holdings readers see every escrow write, including
closed records and orphaned members of the seller index. UID policies and bindings are
decoded from one canonical table in the numeric state. -/
namespace Iroha.Isi.Custody.NativeWorld

open Iroha.Isi.Asset.Uid (Cell)

structure State where
  escrow : Escrow.State
  numeric : Asset.Numeric.State
  codec : EscrowNumeric.Codec

def uidRow (r : Escrow.Row) : Asset.Uid.Escrow := ⟨r.definition,r.custody,r.seller,r.remaining⟩

def cell (f : α → β) : Cell α → Option (Option β)
  | .absent => none
  | .malformed => some none
  | .stored a => some (some (f a))

def uidTables (u : Asset.Uid.State) : Escrow.UidTables where
  bindings d a := cell (fun b => ⟨b.definition,b.account,b.uid⟩) (u.bindings (d,a))
  policies d k := cell (fun p => ⟨p.definition,p.uid,p.revision.toNat,p.members,p.holding⟩) (u.policies (d,k))

/-- Both the custody classifier and the beneficial-owner locator iterate the same ordered map.
The UID seller traversal preserves a missing indexed row as a failed lookup. -/
def numericView (s : State) : Asset.Numeric.State :=
  let n := s.numeric
  let t := s.escrow.tables
  let rows := t.rowKeys.eraseDups.mergeSort.filterMap t.rows
  let bySeller := fun a => (t.sellerIndex a).map (fun k => (t.rows k).map uidRow)
  {n with uid := {n.uid with escrows := rows.map uidRow},
          custody := {n.custody with escrows := rows.map (fun r => (r.definition,r.custody))},
          activity := {n.activity with indexedEscrows := bySeller}}

/-- The block timestamp in the retained record and the narrower escrow view of UID rows
are read from the same state as transfer preparation. -/
def escrowView (s : State) : Escrow.State :=
  {s.escrow with
    uid := uidTables s.numeric.uid
    context := {s.escrow.context with
      now := s.numeric.retail.nowMs.toNat
      fundingEncoding := fun id src dst q => (s.codec.encFunding id src dst q).isSome
      retainedEncoding := fun id src dst q remaining status =>
        (s.codec.encRetained id src dst q remaining status).isSome}}

def sync (s : State) : State := {s with numeric := numericView s, escrow := escrowView s}

theorem sync_idempotent (s : State) : sync (sync s) = sync s := rfl

def numericLens : Lens State Asset.Numeric.State where
  get := State.numeric
  put s n := {s with numeric := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def escrowLens : Lens State Escrow.State where
  get := State.escrow
  put s e := {s with escrow := e}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

/-- Synchronizing both sides also covers a program that writes a row in its last instruction. -/
def liftSync (l : Lens State σ) (p : Prog σ α) : Prog State α := do
  modifyFam sync
  let a ← p.lift l
  modifyFam sync
  pure a

def nl (p : Prog Asset.Numeric.State α) : Prog State α := liftSync numericLens p
def el (p : Prog Escrow.State α) : Prog State α := liftSync escrowLens p
def synced (w : World State) := {w with fam := sync w.fam}

theorem liftSync_ok {l : Lens State σ} {p : Prog σ α} {w v : World State} {a} :
    (liftSync l p).run w = .ok (a,v) ↔
    ∃ m, p.run (Joined.sub l (synced w)) = .ok (a,m) ∧
      v = synced (Joined.merge l (synced w) m) := by
  isi_ok [liftSync,Joined.lift_ok,synced]
  grind

theorem liftSync_within {c : Effects} (hc : c.fam = true) (l : Lens State σ)
    {p : Prog σ α} (hp : p.Within c) : (liftSync l p).Within c := by
  unfold liftSync
  exact Prog.Within.bind (Prog.Within.modifyFam hc sync) (fun _ =>
    Prog.Within.bind (Prog.Within.lift l hp) (fun a =>
      Prog.Within.bind (Prog.Within.modifyFam hc sync) (fun _ => Prog.Within.pure a)))

/-- The set of custody addresses used by the transfer kernel includes terminal rows. -/
theorem custody_mem {s : State} {d a} :
    (d,a) ∈ (numericView s).custody.escrows ↔
      ∃ k ∈ s.escrow.tables.rowKeys, ∃ r, s.escrow.tables.rows k = some r ∧
        r.definition = d ∧ r.custody = a := by
  simp [numericView]
  grind

/-- A representable Rust table enumerates every occupied key. This hypothesis relates the
function-valued Core view to its finite iterator. Every insertion or overwrite preserves it. -/
def CompleteKeys (t : Escrow.Tables) : Prop :=
  ∀ id r, t.rows id = some r → id ∈ t.rowKeys

theorem complete_after_store {t t' : Escrow.Tables} {r : Escrow.Row} (ht : CompleteKeys t)
    (hs : Escrow.store t r = some t') : CompleteKeys t' := by
  obtain ⟨sc,_,rfl⟩ := Option.map_eq_some_iff.mp hs
  intro id old ho
  change Escrow.put t.rows r.id (some r) id = some old at ho
  change id ∈ (if t.rowKeys.contains r.id then t.rowKeys else r.id :: t.rowKeys)
  by_cases eq : id = r.id
  · subst id
    split <;> simp_all
  · have hold := ht id old (by simpa [Escrow.put,eq] using ho)
    split <;> simp_all

theorem custody_of_row {s : State} {id r} (allKeys : CompleteKeys s.escrow.tables)
    (row : s.escrow.tables.rows id = some r) :
    (r.definition,r.custody) ∈ (numericView s).custody.escrows :=
  custody_mem.mpr ⟨id,allKeys id r row,r,row,rfl,rfl⟩

/-- A missing seller-index target reaches the numeric UID activity reader as an error sentinel. -/
theorem dangling_visible {s : State} {a k} (h : k ∈ s.escrow.tables.sellerIndex a)
    (missing : s.escrow.tables.rows k = none) :
    none ∈ (numericView s).activity.indexedEscrows a := by
  exact List.mem_map.mpr ⟨k,h,by simp [missing]⟩

end Iroha.Isi.Custody.NativeWorld
