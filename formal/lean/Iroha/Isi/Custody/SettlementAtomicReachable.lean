import Iroha.Isi.Custody.SettlementAtomicExecution
import Iroha.Isi.Custody.SettlementAtomicBudget
import Iroha.Isi.Custody.EscrowNativeLifecycle

/-! Histories that mix atomic settlements, DvP, PvP and every native escrow instruction over one
receipt table and one escrow table. Receipts are permanent. Every escrow row opened by an
atomic settlement satisfies the native row invariant, and a closed escrow stays closed. -/
namespace Iroha.Isi.Custody.Settlement.Atomic
open Iroha.Isi.Asset.Batch (ListSteps)
open EscrowNative (rows)
open Escrow (coherent fundedRow)

abbrev escrows (w : World Full) := w.fam.native.escrow.tables.rows

def bilateralLens : Lens Full (Combined Bilateral.Receipts) where
  get f := ⟨f.receipts,f.native.numeric⟩
  put f c := {f with receipts := c.localState, native := {f.native with numeric := c.numeric}}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

theorem accounts_rows {ps : List Escrow.Prepared} {w v ys} (h : ListSteps account ps w ys v) :
    rows v = rows w := by
  induction ps generalizing w ys with
  | nil => rw [h.2]
  | cons p ps ih =>
    obtain ⟨_,m,_,hp,rest,_⟩ := h
    obtain ⟨_,rfl⟩ := EscrowNative.ensured_ok.1 hp
    exact (ih rest).trans rfl

theorem retain_rows {p w v} {u : Unit} (h : (retain p).run w = .ok (u,v)) :
    rows v = Escrow.put (rows w) p.row.id (some p.row) := by
  cases u
  have h' := h
  simp only [retain,bind_ok_iff,view_ok_iff,require_ok_iff] at h'
  obtain ⟨_,_,⟨rfl,rfl⟩,_,_,⟨_,rfl⟩,hw⟩ := h'
  exact EscrowNative.published_rows (EscrowNative.publish_ok.1 hw)

def opened (ps : List Escrow.Prepared) (t : Escrow.Id → Option Escrow.Row) :=
  ps.foldl (fun t p => Escrow.put t p.row.id (some p.row)) t

theorem retained_rows {ps : List Escrow.Prepared} {w v ys} (h : ListSteps retain ps w ys v) :
    rows v = opened ps (rows w) := by
  induction ps generalizing w ys with
  | nil => rw [h.2]; rfl
  | cons p ps ih =>
    obtain ⟨_,m,_,hp,rest,_⟩ := h
    rw [ih rest,retain_rows hp]
    rfl

theorem mapM_mem {f : α → Option β} {xs : List α} {ys : List β} (h : xs.mapM f = some ys)
    {y : β} (hy : y ∈ ys) : ∃ x ∈ xs, f x = some y := by
  induction xs generalizing ys with
  | nil => simp at h; subst h; cases hy
  | cons x xs ih =>
    simp only [List.mapM_cons,Option.bind_eq_bind,Option.bind_eq_some_iff,Option.pure_def,
      Option.some.injEq] at h
    obtain ⟨b,hb,bs,hbs,rfl⟩ := h
    rcases List.mem_cons.1 hy with rfl | hy
    · exact ⟨x,List.mem_cons_self,hb⟩
    · obtain ⟨z,hz,e⟩ := ih hbs hy
      exact ⟨z,List.mem_cons_of_mem _ hz,e⟩

/-- Each opening uses an identifier absent before the settlement and a fully funded row. -/
theorem openings_shape {w : World NativeWorld.State} {i ps} (h : openings w i = some ps) :
    ∀ p ∈ ps, rows w p.row.id = none ∧ fundedRow p.row ∧ p.row.remaining = p.row.amount ∧
      ∃ e ∈ i.escrows, p.row.id = e.id ∧ p.row.seller = e.source.account := by
  simp only [openings,Escrow.guard_some,Option.bind_eq_bind,Option.bind_eq_some_iff,Option.pure_def,
    Option.some.injEq,exists_const] at h
  obtain ⟨_,qs,hq,_,rfl⟩ := h
  intro p hp
  obtain ⟨e,he,hf⟩ := mapM_mem hq hp
  simp only [Option.bind_eq_some_iff] at hf
  obtain ⟨_,_,hf⟩ := hf
  obtain ⟨a,b,c,d,_,f⟩ := Escrow.prepare_shape hf
  exact ⟨b ▸ a,d,f,e,he,b,c⟩

theorem funded_rows {ec a i w v} (h : Funded ec a i w v) :
    ∃ ps, (∀ p ∈ ps, rows w p.row.id = none ∧ fundedRow p.row) ∧ rows v = opened ps (rows w) := by
  obtain ⟨ps,ho,_,n,hn,k,_,_,hk⟩ := h
  refine ⟨ps,fun p hp => ?_,?_⟩
  · obtain ⟨x,y,_⟩ := openings_shape ho p hp
    exact ⟨x,y⟩
  · rw [retained_rows hk]
    have same : rows n = rows w := accounts_rows hn
    exact congrArg (opened ps) same

theorem opened_coherent {ps : List Escrow.Prepared} {t} (good : ∀ p ∈ ps, fundedRow p.row)
    (ht : coherent t) : coherent (opened ps t) := by
  induction ps generalizing t with
  | nil => exact ht
  | cons p ps ih =>
    refine ih (fun q hq => good q (List.mem_cons_of_mem _ hq)) ?_
    intro k r hr
    by_cases e : k = p.row.id
    · simp [Escrow.put,e] at hr
      subst hr
      exact ⟨e.symm,good p List.mem_cons_self⟩
    · exact ht k r (by simpa [Escrow.put,e] using hr)

theorem opened_kept {ps : List Escrow.Prepared} {t} {k : Escrow.Id}
    (fresh : ∀ p ∈ ps, k ≠ p.row.id) : opened ps t k = t k := by
  induction ps generalizing t with
  | nil => rfl
  | cons p ps ih =>
    have ne := fresh p List.mem_cons_self
    refine (ih (fun q hq => fresh q (List.mem_cons_of_mem _ hq))).trans ?_
    simp [Escrow.put,ne]

inductive Step : World Full → World Full → Prop where
  | atomic (h : (exec c a i).run w = .ok ((),v)) : Step w v
  | bilateral (h : ((Bilateral.exec k c a p).lift bilateralLens).run w = .ok ((),v)) : Step w v
  | escrow (c) (h : ((EscrowNative.exec c).lift nativeLens).run w = .ok ((),v)) : Step w v
  | clock (t : UInt64) (later : w.fam.native.numeric.retail.nowMs ≤ t) :
      Step w {w with fam := {w.fam with native := {w.fam.native with numeric :=
        {w.fam.native.numeric with retail := {w.fam.native.numeric.retail with nowMs := t}}}}}

inductive Reach (w : World Full) : World Full → Prop where
  | refl : Reach w w
  | next : Reach w m → Step m v → Reach w v

theorem step_receipt {w v} (h : Step w v) {k r} (row : w.fam.receipts k = some r) :
    v.fam.receipts k = some r := by
  cases h with
  | atomic h =>
    obtain ⟨fresh,_,other⟩ := committed h
    rw [other k (by rintro rfl; rw [row] at fresh; cases fresh),row]
  | bilateral h =>
    obtain ⟨m,hm,rfl⟩ := Joined.lift_ok.1 h
    obtain ⟨fresh,_,_,other⟩ := Bilateral.committed hm
    have row' : (Joined.sub bilateralLens w).fam.localState k = some r := row
    have := other k (by rintro rfl; rw [row'] at fresh; cases fresh)
    exact this.trans row'
  | escrow c h =>
    obtain ⟨m,_,rfl⟩ := Joined.lift_ok.1 h
    exact row
  | clock => exact row

theorem reach_receipt {w v} (h : Reach w v) {k r} (row : w.fam.receipts k = some r) :
    v.fam.receipts k = some r := by
  induction h with
  | refl => exact row
  | next _ s ih => exact step_receipt s ih

theorem step_coherent {w v} (h : Step w v) (hi : coherent (escrows w)) : coherent (escrows v) := by
  cases h with
  | atomic h =>
    obtain ⟨_,_,_,n,hn,rfl⟩ := (ok ..).1 h
    obtain ⟨ps,good,eq⟩ := funded_rows hn
    have eq' : rows n = opened ps (escrows w) := eq
    have : coherent (rows n) := eq' ▸ opened_coherent (fun p hp => (good p hp).2) hi
    exact this
  | bilateral h =>
    obtain ⟨m,_,rfl⟩ := Joined.lift_ok.1 h
    exact hi
  | escrow c h =>
    obtain ⟨m,hm,rfl⟩ := Joined.lift_ok.1 h
    exact EscrowNative.step_coherent (.run c hm) hi
  | clock => exact hi

theorem reach_coherent {w v} (hi : coherent (escrows w)) (h : Reach w v) : coherent (escrows v) := by
  induction h with
  | refl => exact hi
  | next _ s ih => exact step_coherent s ih

theorem step_final {w v} (h : Step w v) (hi : coherent (escrows w)) {k r}
    (row : escrows w k = some r) (closed : r.status.live = false) : escrows v k = some r := by
  cases h with
  | atomic h =>
    obtain ⟨_,_,_,n,hn,rfl⟩ := (ok ..).1 h
    obtain ⟨ps,good,eq⟩ := funded_rows hn
    have kept : opened ps (escrows w) k = escrows w k := opened_kept (fun p hp e => by
      have := (good p hp).1
      have row' : rows (Joined.sub nativeLens w) k = some r := row
      rw [e] at row'; rw [row'] at this; cases this)
    have : rows n k = opened ps (escrows w) k := congrFun eq k
    exact this.trans (kept.trans row)
  | bilateral h =>
    obtain ⟨m,_,rfl⟩ := Joined.lift_ok.1 h
    exact row
  | escrow c h =>
    obtain ⟨m,hm,rfl⟩ := Joined.lift_ok.1 h
    exact EscrowNative.terminal_final hi row closed (.next .refl (.run c hm))
  | clock => exact row

/-- A closed escrow is final in every mixed history, including one that atomic settlement opened. -/
theorem reach_final {w v} (hi : coherent (escrows w)) (h : Reach w v) {k r}
    (row : escrows w k = some r) (closed : r.status.live = false) : escrows v k = some r := by
  induction h with
  | refl => exact row
  | next pre s ih => exact step_final s (reach_coherent hi pre) ih closed

end Iroha.Isi.Custody.Settlement.Atomic
