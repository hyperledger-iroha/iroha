import Iroha.Isi.Custody.EscrowNativeEffects
import Iroha.Isi.Custody.EscrowAccounting

/-! Terminal-state finality and per-row payout accounting across the joined numeric programs.
The row invariant permits arbitrary maintenance receipts, additional numeric controls and scope
capture updates admitted by the joined program. -/
namespace Iroha.Isi.Custody.EscrowNative
open Escrow

abbrev rows (w : W) := w.fam.escrow.tables.rows

theorem numeric_rows {m a src dst q i w v} (h : NumericRun m a src dst q i w v) : rows v = rows w := by
  obtain ⟨_,_,rfl⟩ := h
  rfl

theorem paid_rows {r a q w v} (h : Paid r a q w v) : rows v = rows w := by
  obtain ⟨_,_,h⟩ := h
  exact numeric_rows h

theorem legs_rows {r ls w v} (h : PaidAll r ls w v) : rows v = rows w := by
  induction ls generalizing w with
  | nil => exact congrArg rows h
  | cons x xs ih =>
    cases x
    obtain ⟨mid,first,rest⟩ := h
    exact (ih rest).trans (paid_rows first)

theorem published_rows {r pr w v} (h : Published r pr w v) :
    rows v = put (rows w) r.id (some r) := by
  obtain ⟨s,hs,rfl⟩ := h
  have hr := written_rows hs
  exact hr

def exec : Command → Prog NativeWorld.State Unit
  | .fresh m t a => fresh m t a
  | .progress p id a => NativeWorld.el (Escrow.progress p id a)
  | .exit x id a => exitExec x id a
  | .attest id e a => attest id e a

inductive Step (w v : W) : Prop where
  | run (c : Command) (success : (exec c).run w = .ok ((),v)) : Step w v

/-- Time is the shared block clock of the numeric adapter. -/
inductive Reaches (w : W) : W → Prop where
  | refl : Reaches w w
  | next {m n} : Reaches w m → Step m n → Reaches w n
  | clock {m} (t : UInt64) : Reaches w m → m.fam.numeric.retail.nowMs ≤ t →
      Reaches w {m with fam := {m.fam with numeric := {m.fam.numeric with
        retail := {m.fam.numeric.retail with nowMs := t}}}}

theorem step_write {w v} (hs : Step w v) (hi : coherent (rows w)) :
    ∃ n, rows v = put (rows w) n.id (some n) ∧ fundedRow n ∧
      ((rows w) n.id).all (fun r => r.status.live) = true := by
  obtain ⟨c,hc⟩ := hs
  cases c with
  | fresh m t a =>
    obtain ⟨p,hp,b,⟨_,rfl⟩,mid,⟨_,_,hm⟩,_,hout⟩ := fresh_ok.mp hc
    obtain ⟨ho,hid,_,hf,_⟩ := prepare_shape hp
    have eqn0 := numeric_rows hm
    have eqn : rows mid = rows w := eqn0
    have empty : rows w t.id = none := ho
    exact ⟨p.row,(published_rows hout).trans (by rw [eqn]),hf,by simp [hid,empty]⟩
  | progress p id a =>
    obtain ⟨_,h,rfl⟩ := NativeWorld.liftSync_ok.mp hc
    obtain ⟨_,_,r,hr,hs,_,s,hw,rfl⟩ := Escrow.progress_ok.mp h
    obtain ⟨hid,hf⟩ := hi _ _ hr
    obtain ⟨hl,hn,hh⟩ := progress_shape (a := a) (now := (localView w).fam.context.now) hs hf
    have found : rows w id = some r := hr
    have er := written_rows hw
    exact ⟨p.update a (localView w).fam.context.now r,er,hh,by simp [hn,hid,found,hl]⟩
  | exit x id a =>
    obtain ⟨_,_,r,hr,⟨n,ls⟩,hp,m,hm,hn⟩ := exit_ok.mp hc
    obtain ⟨hid,_⟩ := hi _ _ hr
    obtain ⟨hl,hnid,hf,_⟩ := exit_shape hp
    have eqn0 := legs_rows hm
    have eqn : rows m = rows w := eqn0
    have found : rows w id = some r := hr
    exact ⟨n,(published_rows hn).trans (by rw [eqn]),hf,by simp [hnid,hid,found,hl]⟩
  | attest id e a =>
    obtain ⟨_,r,hr,o,ho,n,hn,⟨out,ls⟩,hp,m,hm,hw⟩ := attest_ok.mp hc
    obtain ⟨hid,hf⟩ := hi _ _ hr
    obtain ⟨hl,hnid,hf'⟩ := attest_shape ho hn hp hf
    have eqn0 := legs_rows hm
    have eqn : rows m = rows w := eqn0
    have found : rows w id = some r := hr
    exact ⟨out,(published_rows hw).trans (by rw [eqn]),hf',by simp [hnid,hid,found,hl]⟩

theorem step_coherent {w v} (h : Step w v) (hi : coherent (rows w)) : coherent (rows v) := by
  obtain ⟨n,he,hf,_⟩ := step_write h hi
  intro j r hr
  rw [he] at hr
  by_cases same : j = n.id
  · simp [put,same] at hr
    subst r
    exact ⟨same.symm,hf⟩
  · exact hi j r (by simpa [put,same] using hr)

theorem reachable_coherent {w v} (hi : coherent (rows w)) (h : Reaches w v) : coherent (rows v) := by
  induction h with
  | refl => exact hi
  | next _ hs ih => exact step_coherent hs ih
  | clock _ _ _ ih => exact ih

theorem reachable_from_empty {w v} (empty : ∀ k, rows w k = none) (h : Reaches w v) : coherent (rows v) :=
  reachable_coherent (fun k _ hk => by simp [empty k] at hk) h

theorem terminal_final {w v k r} (hi : coherent (rows w)) (present : rows w k = some r)
    (closed : r.status.live = false) (h : Reaches w v) : rows v k = some r := by
  induction h with
  | refl => exact present
  | clock _ _ _ ih => exact ih
  | next pre hs ih =>
    obtain ⟨n,he,_,hl⟩ := step_write hs (reachable_coherent hi pre)
    have ne : k ≠ n.id := by rintro rfl; simp [ih,closed] at hl
    simp [he,put,ne,ih]

theorem exit_payout {w v : W} {x id a} (hi : coherent (rows w))
    (h : (exitExec x id a).run w = .ok ((),v)) :
    ∃ r n ls m, rows w id = some r ∧ rows v id = some n ∧
      PaidAll r ls (NativeWorld.synced w) m ∧ accounted r n ls := by
  obtain ⟨_,_,r,hr,⟨n,ls⟩,hp,m,hm,hw⟩ := exit_ok.mp h
  obtain ⟨hid,hf⟩ := hi _ _ hr
  have ha := exit_accounted hf hp
  have eqn := legs_rows hm
  have eqn' : rows m = rows w := eqn
  refine ⟨r,n,ls,m,hr,?_,hm,ha⟩
  rw [published_rows hw,eqn']
  simp [put,ha.1,hid]

theorem attest_payout {w v : W} {id e a} (hi : coherent (rows w))
    (h : (attest id e a).run w = .ok ((),v)) :
    ∃ r n ls m, rows w id = some r ∧ rows v id = some n ∧
      PaidAll r ls (NativeWorld.synced w) m ∧ accounted r n ls := by
  obtain ⟨_,r,hr,o,_,n,hn,⟨out,ls⟩,hp,m,hm,hw⟩ := attest_ok.mp h
  have ha := attest_accounted hn hp
  have eqn := legs_rows hm
  have eqn' : rows m = rows w := eqn
  refine ⟨r,out,ls,m,hr,?_,hm,ha⟩
  rw [published_rows hw,eqn']
  simp [put,ha.1,(hi _ _ hr).1]

end Iroha.Isi.Custody.EscrowNative
