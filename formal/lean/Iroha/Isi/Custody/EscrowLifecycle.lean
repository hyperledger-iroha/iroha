import Iroha.Isi.Custody.EscrowOpening
import Iroha.Isi.Custody.ConditionalAttest
import Iroha.Isi.Custody.EscrowProgress

/-! Reachability across every marketplace and conditional instruction, from empty escrow
tables. Terminal rows remain byte-for-byte equal in every subsequent reachable state.
This is a row and payout lifecycle theorem for the projected movement model. -/
namespace Iroha.Isi.Custody.Escrow

def fundedRow (r : Row) : Prop := r.remaining = if r.status.live then r.amount else 0

def coherent (rows : Id → Option Row) : Prop :=
  ∀ id r, rows id = some r → r.id = id ∧ fundedRow r

inductive Command where
  | fresh (m : Mode) (t : Terms) (a : AccountId)
  | progress (p : Progress) (id : Id) (a : AccountId)
  | exit (x : Exit) (id : Id) (a : AccountId)
  | attest (id : Id) (e : Evidence) (a : AccountId)

def Command.exec : Command → Prog State Unit
  | .fresh m t a => Escrow.fresh m t a
  | .progress p id a => Escrow.progress p id a
  | .exit x id a => exitExec x id a
  | .attest id e a => Escrow.attest id e a

inductive Step (w w' : World State) : Prop
  | exec (c : Command) (success : c.exec.run w = .ok ((),w')) : Step w w'

inductive Reaches (w : World State) : World State → Prop
  | refl : Reaches w w
  | next {m n} : Reaches w m → Step m n → Reaches w n
  /-- Ledger time may change between instructions. No escrow row is written by a clock step. -/
  | clock {m} (t : Nat) : Reaches w m → m.fam.context.now ≤ t →
      Reaches w {m with fam := {m.fam with context := {m.fam.context with now := t}}}

theorem guard_some {p : Prop} [Decidable p] {u : Unit} :
    (guard p : Option Unit) = some u ↔ p := by
  cases u; by_cases hp : p <;> simp [guard,hp,failure,pure]

theorem prepare_shape {w m t a p} (h : prepareFresh w m t a = some p) :
    w.fam.tables.rows t.id = none ∧ p.row.id = t.id ∧ p.row.seller = a ∧
    fundedRow p.row ∧ w.ledger.account a = true ∧ p.row.remaining = p.row.amount := by
  cases m <;>
    simp only [prepareFresh, guard_some,exists_const, Option.bind_eq_bind, Option.bind_eq_some_iff,
      Option.pure_def, Option.some.injEq, Option.isNone_iff_eq_none] at h
  all_goals
    repeat
      first | rcases h with ⟨hpre, h⟩
    subst_vars
    simp_all [fundedRow,initial,Status.live]

theorem opening_authority {m t a} {w w' : World State} (h : (fresh m t a).run w = .ok ((),w')) :
    w.ledger.account a = true ∧ ∃ p, prepareFresh w m t a = some p ∧ p.row.seller = a := by
  obtain ⟨p,hp,_⟩ := fresh_ok.mp h
  obtain ⟨_,_,hs,_,ha,_⟩ := prepare_shape hp
  exact ⟨ha,p,hp,hs⟩

theorem progress_shape {p : Progress} {r : Row} {a now}
    (h : p.statusOK r.status = true) (hf : fundedRow r) :
    r.status.live = true ∧ (p.update a now r).id = r.id ∧ fundedRow (p.update a now r) := by
  cases p <;> cases hs : r.status <;>
    simp_all [Progress.statusOK,Progress.update,Status.live,fundedRow]

theorem exit_shape {x : Exit} {r n : Row} {ls a now} (h : x.plan now a r = some (n,ls)) :
    r.status.live = true ∧ n.id = r.id ∧ fundedRow n ∧ n.status.live = false := by
  cases x <;>
    simp only [Exit.plan,guard_some,exists_const,Option.bind_eq_bind,Option.bind_eq_some_iff,
      Option.pure_def,Option.some.injEq,Prod.mk.injEq] at h
  all_goals
    repeat
      first | rcases h with ⟨hpre, h⟩
    subst_vars
    cases hs : r.status <;> simp_all [fundedRow,Status.live,closed]

theorem attest_shape {r n out : Row} {ls : Legs} {o now e a}
    (ha : evidenceAdmitted r now e = some o) (hb : attested r now e a o = some n)
    (hc : attestPlan n now = some (out,ls)) (hf : fundedRow r) :
    r.status.live = true ∧ out.id = r.id ∧ fundedRow out := by
  have locked : r.status = .locked := by
    by_cases eq : r.status = .locked
    · exact eq
    · cases k : r.kind <;> cases b : r.conditions.isEmpty <;>
        simp [evidenceAdmitted,k,b,eq,guard,pure,failure] at ha
  simp only [attested,guard_some,exists_const, Option.bind_eq_bind,Option.bind_eq_some_iff,
    Option.pure_def, Option.some.injEq] at hb
  obtain ⟨_,_,seqNo,_,_,_,rfl⟩ := hb
  simp only [attestPlan] at hc
  split at hc
  · simp only [Option.bind_eq_bind,Option.bind_eq_some_iff,Option.pure_def,Option.some.injEq,
      Prod.mk.injEq] at hc
    obtain ⟨_,_,he,_⟩ := hc
    subst out
    simp [locked,Status.live,closed,evidenceAfter,fundedRow]
  · cases hc
    simpa [locked,Status.live,evidenceAfter,fundedRow] using hf

/-- The actual lookup and canonical write, and the precondition that excludes any terminal row. -/
private theorem step_write {w w' : World State} (hs : Step w w') (hi : coherent w.fam.tables.rows) :
    ∃ id n, w'.fam.tables.rows = put w.fam.tables.rows id (some n) ∧ n.id = id ∧ fundedRow n ∧
      (w.fam.tables.rows id).all (fun r => r.status.live) = true := by
  obtain ⟨c,hc⟩ := hs
  cases c with
  | fresh m t a =>
    obtain ⟨p,hp,_,l,_,_,s,hw,rfl⟩ := fresh_ok.mp hc
    obtain ⟨ho,hid,_,hf,_⟩ := prepare_shape hp
    exact ⟨p.row.id,p.row,written_rows hw,rfl,hf,by simp [hid,ho]⟩
  | progress p id a =>
    obtain ⟨_,_,r,hr,hst,_,s,hw,rfl⟩ := progress_ok.mp hc
    obtain ⟨hid,hf⟩ := hi _ _ hr
    obtain ⟨hl,hn,hh⟩ := progress_shape (a := a) (now := w.fam.context.now) hst hf
    exact ⟨_,_,written_rows hw,rfl,hh,by simp [hn,hid,hr,hl]⟩
  | exit x id a =>
    obtain ⟨_,_,r,hr,⟨n,ls⟩,hp,l,_,s,hw,rfl⟩ := exit_ok.mp hc
    obtain ⟨hid,_⟩ := hi _ _ hr
    obtain ⟨hl,hn,hf,_⟩ := exit_shape hp
    exact ⟨n.id,n,written_rows hw,rfl,hf,by simp [hn,hid,hr,hl]⟩
  | attest id e a =>
    obtain ⟨_,r,hr,o,ho,n,hn,⟨out,ls⟩,hp,l,_,s,hw,rfl⟩ := attest_ok.mp hc
    obtain ⟨hid,hf⟩ := hi _ _ hr
    obtain ⟨hl,hid',hf'⟩ := attest_shape ho hn hp hf
    exact ⟨out.id,out,written_rows hw,rfl,hf',by simp [hid',hid,hr,hl]⟩

theorem step_coherent {w w' : World State} (hs : Step w w') (hi : coherent w.fam.tables.rows) :
    coherent w'.fam.tables.rows := by
  obtain ⟨id,n,he,hid,hf,_⟩ := step_write hs hi
  intro j r hr
  rw [he] at hr
  by_cases eq : j = id
  · simp [put,eq] at hr
    subst r
    exact ⟨hid.trans eq.symm,hf⟩
  · exact hi j r (by simpa [put,eq] using hr)

theorem reachable_coherent {start w : World State} (hi : coherent start.fam.tables.rows)
    (hr : Reaches start w) : coherent w.fam.tables.rows := by
  induction hr with
  | refl => exact hi
  | next _ hs ih => exact step_coherent hs ih
  | clock _ _ _ ih => exact ih

theorem reachable_from_empty {start w : World State} (empty : ∀ id, start.fam.tables.rows id = none)
    (hr : Reaches start w) : coherent w.fam.tables.rows :=
  reachable_coherent (fun id _ h => by simp [empty id] at h) hr

theorem terminal_final {start w : World State} {id r} (hi : coherent start.fam.tables.rows)
    (atStart : start.fam.tables.rows id = some r) (terminal : r.status.live = false)
    (hr : Reaches start w) : w.fam.tables.rows id = some r := by
  induction hr with
  | refl => exact atStart
  | clock _ _ _ ih => exact ih
  | next pre hs ih =>
    obtain ⟨j,n,he,_,_,hl⟩ := step_write hs (reachable_coherent hi pre)
    have ne : id ≠ j := by rintro rfl; simp [ih,terminal] at hl
    simp [he,put,ne,ih]

end Iroha.Isi.Custody.Escrow
