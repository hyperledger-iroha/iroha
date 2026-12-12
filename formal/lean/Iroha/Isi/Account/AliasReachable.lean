import Iroha.Isi.Account.AliasPrimary

/-! Across any interleaving of primary changes and rebinding, a primary label has one
bound account. The initial state may contain additional labels and multiple accounts. -/
namespace Iroha.Isi.Account.Alias

def PrimariesBound (s : Bindings) : Prop :=
  ∀ a k, s.primaryLabel a = some k → s.owner k = some a

theorem Rebind.primary_frame (a t old next) (w v : World Bindings)
    (h : (Rebind.exec a t old next).run w = .ok ((),v)) :
    v.fam.primaryLabel = w.fam.primaryLabel := by
  obtain ⟨_,_,_,_,_,s,hf,rfl⟩ := (Rebind.exec_ok ..).mp h
  by_cases e : old = next
  · simp [Rebind.finish,e] at hf; cases hf; rfl
  · simp only [Rebind.finish,if_neg e] at hf
    cases hr : reassigned (bindLabel w.ledger w.fam t.label next) t.label next with
    | error err => simp [hr] at hf
    | ok r =>
      simp [hr] at hf; subst s
      cases he : w.fam.owner t.label <;> simp [replaceHistory,bindLabel,refresh,he]

theorem Rebind.preserves_primaries (a t old next) (w v : World Bindings)
    (h : (Rebind.exec a t old next).run w = .ok ((),v)) (inv : PrimariesBound w.fam) :
    PrimariesBound v.fam := by
  obtain ⟨_,hown,_,_,hp,_⟩ := (Rebind.exec_ok ..).mp h
  intro who k prim
  rw [Rebind.primary_frame _ _ _ _ _ _ h] at prim
  have bound := inv _ _ prim
  rw [Rebind.owner_after _ _ _ _ _ _ h]
  by_cases eq : k = t.label
  · subst k; rw [hown] at bound; cases bound; exact False.elim (hp prim)
  · simpa [eq] using bound

theorem Primary.preserves_primaries (a id expected next) (w v : World Bindings)
    (h : (Primary.exec a id expected next).run w = .ok ((),v)) (inv : PrimariesBound w.fam) :
    PrimariesBound v.fam := by
  obtain ⟨_,_,_,_,_,hb,_,s,hf,rfl⟩ := (Primary.exec_ok ..).mp h
  obtain ⟨ho,hp⟩ := Primary.finish_frame hf
  intro who k prim
  change s.primaryLabel who = some k at prim
  change s.owner k = some who
  rw [ho]
  by_cases eq : who = id
  · subst who
    rw [hp] at prim
    unfold put at prim
    rw [if_pos (Eq.refl id)] at prim
    cases next with
    | none => simp at prim
    | some n =>
      simp only [Option.map_some,Option.some.injEq] at prim
      subst k; simpa [Primary.bindingCheck] using hb
  · exact inv _ _ (by simpa [hp,put,eq] using prim)

inductive Step : World Bindings → World Bindings → Prop
  | rebind : (Rebind.exec a t old next).run w = .ok ((),v) → Step w v
  | primary {a subject old next w v} : (Primary.exec a subject old next).run w = .ok ((),v) → Step w v

inductive Reach (initial : World Bindings) : World Bindings → Prop
  | start : Reach initial initial
  | step : Reach initial w → Step w v → Reach initial v

theorem reachable_primaries {w v : World Bindings} (initial : PrimariesBound w.fam)
    (h : Reach w v) : PrimariesBound v.fam := by
  induction h with
  | start => exact initial
  | step _ step ih =>
    cases step with
    | rebind h => exact Rebind.preserves_primaries _ _ _ _ _ _ h ih
    | primary h => exact Primary.preserves_primaries _ _ _ _ _ _ h ih

theorem unique_primary {w v : World Bindings} (initial : PrimariesBound w.fam) (h : Reach w v)
    {a b k} (ha : v.fam.primaryLabel a = some k) (hb : v.fam.primaryLabel b = some k) : a = b :=
  Option.some.inj ((reachable_primaries initial h a k ha).symm.trans (reachable_primaries initial h b k hb))

end Iroha.Isi.Account.Alias
