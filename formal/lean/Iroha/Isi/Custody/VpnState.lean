import Iroha.Isi.Custody.VpnEvidence

/-! VPN row insertion, active indexes and the bounded client receipt-history index. -/
namespace Iroha.Isi.Custody.Vpn

abbrev HistoryKey := UInt64 × Nat

structure State where
  leases : Nat → Option Record
  byClient : AccountId → Option Nat
  bySlot : UInt32 → Option Nat
  settled : AccountId → Option (List HistoryKey)

def historyKey (r : Record) : Option HistoryKey :=
  if r.status = .settled then r.settledAt.map (·,r.lease) else none

def unclaim [DecidableEq κ] (table : κ → Option Nat) (key : κ) (lease : Nat) :=
  if table key = some lease then put table key none else table

def untrack (s : State) (old : Record) : State := Id.run do
  let s := if old.status = .active then {s with byClient := unclaim s.byClient old.client old.lease, bySlot := unclaim s.bySlot old.slot old.lease} else s
  let some k := historyKey old | return s
  let some xs := s.settled old.client | return s
  let rest := xs.erase k
  return {s with settled := put s.settled old.client (if rest.isEmpty then none else some rest)}

def track (s : State) (r : Record) : State := Id.run do
  let s := if r.status = .active then {s with byClient := put s.byClient r.client (some r.lease), bySlot := put s.bySlot r.slot (some r.lease)} else s
  let some k := historyKey r | return s
  let xs := (s.settled r.client).getD []
  let sorted := (k :: xs.erase k).mergeSort fun a b => a.1 < b.1 || (a.1 == b.1 && a.2 ≤ b.2)
  return {s with settled := put s.settled r.client (some (sorted.drop (sorted.length - 24)))}

def write (s : State) (r : Record) : State :=
  let old := s.leases r.lease
  let new := {s with leases := put s.leases r.lease (some r)}
  track (old.elim new (untrack new)) r

theorem write_leases (s : State) (r : Record) : (write s r).leases = put s.leases r.lease (some r) := by
  unfold write
  cases s.leases r.lease <;> simp [track, untrack, Option.elim, Id.run, pure] <;>
    repeat' (first | split | rfl)

def claimsFree (s : State) (r : Record) : Bool :=
  r.status != .active || ((s.byClient r.client).all (· == r.lease) && (s.bySlot r.slot).all (· == r.lease))

def store (c : Crypto) (r : Record) : Prog State Unit := do
  let w ← view
  require (quoteProjection c r) .policy
  require (statusProjection c r) .policy
  require (claimsFree w.fam r) .policy
  require ((w.fam.leases r.lease).all (transition · r)) .policy
  setFam (write w.fam r)

theorem store_ok {c r w w'} {u : Unit} : (store c r).run w = .ok (u,w') ↔
    quoteProjection c r = true ∧ statusProjection c r = true ∧ claimsFree w.fam r = true ∧
    (w.fam.leases r.lease).all (transition · r) = true ∧ w' = {w with fam := write w.fam r} := by
  isi_ok [store]

theorem store_within {c r e} (h : e.fam = true) : (store c r).Within e := by
  unfold store; effects [Prog.Within.setFam h]

def Accounted (r : Record) : Prop :=
  if r.status = .active then r.earned = 0 ∧ r.refunded = 0 else r.earned + r.refunded = r.fee

theorem projection_accounts {c r} (h : statusProjection c r = true) : Accounted r := by
  cases hs : r.status with
  | active => simp [statusProjection, hs, Accounted] at h ⊢; grind
  | refunded => simp [statusProjection, hs, Accounted] at h ⊢; grind
  | settled =>
    simp [Accounted, hs]; simp [statusProjection, hs, Id.run] at h
    split at h <;> try contradiction
    split at h <;> try contradiction
    split at h <;> try contradiction
    split at h <;> try contradiction
    exact (checkedAdd_eq_some.1 (beq_iff_eq.1 ((Bool.and_eq_true _ _).mp h).2)).2.symm

def WellAccounted (s : State) : Prop := ∀ id r, s.leases id = some r → Accounted r

theorem store_accounts {c r w w'} (h : (store c r).run w = .ok ((),w')) (hw : WellAccounted w.fam) :
    WellAccounted w'.fam := by
  obtain ⟨_,hp,_,_,rfl⟩ := store_ok.1 h
  intro id row hr
  rw [write_leases, put] at hr
  split at hr
  · cases hr; exact projection_accounts hp
  · exact hw id row hr

theorem store_keeps_terminal {c r w w' id old}
    (h : (store c r).run w = .ok ((),w')) (hr : w.fam.leases id = some old) (ht : old.status ≠ .active) :
    w'.fam.leases id = some old := by
  obtain ⟨_,_,_,htr,rfl⟩ := store_ok.1 h
  rw [write_leases, put]
  split
  · rename_i he; rw [← he, hr] at htr
    exact congrArg some (terminal_transition htr ht).symm
  · exact hr

end Iroha.Isi.Custody.Vpn
