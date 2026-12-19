import Iroha.Isi.Custody.SettlementAtomicPlans

/-! The independent pre-debit budget of the atomic batch. Every source bucket already holds the
exact sum of all legs that debit it, whatever the leg order, so an incoming leg of the same
intent can never fund an outgoing one. -/
namespace Iroha.Isi.Custody.Settlement.Atomic
open Iroha.Isi.Asset
open Numeric (W)

private theorem bind_ok {x : Except Err α} {f : α → Except Err β} {b : β}
    (h : (x >>= f) = .ok b) : ∃ a, x = .ok a ∧ f a = .ok b := by
  cases x with
  | error e => cases h
  | ok a => exact ⟨a,rfl,h⟩

private theorem lookup_ok {o : Option α} {e : Err} {a : α} (h : lookup o e = .ok a) : o = some a := by
  cases o <;> simp [lookup] at h ⊢
  exact h

theorem sums_exact {w : W} {ls : List Leg} {t b : Budget} (h : sums w ls t = .ok b) (k : AssetKey) :
    b k = t k + outbound k ls := by
  induction ls generalizing t with
  | nil => cases h; simp [outbound]
  | cons l ls ih =>
    simp only [sums] at h
    obtain ⟨_,_,h⟩ := bind_ok h
    obtain ⟨_,_,h⟩ := bind_ok h
    obtain ⟨n,hn,h⟩ := bind_ok h
    have := ih h
    obtain ⟨_,rfl⟩ := checkedAdd_eq_some.1 (lookup_ok hn)
    by_cases eq : k = l.source
    · subst eq; simp [replace,outbound] at this ⊢; omega
    · simp [replace,outbound,eq] at this ⊢; omega

theorem covered_each {w : W} {t : Budget} {ks : List AssetKey} (h : covered w t ks = .ok ())
    {k : AssetKey} (hk : k ∈ ks) : ∃ before, w.ledger.bal k = some before ∧ t k ≤ before := by
  induction ks with
  | nil => cases hk
  | cons s ks ih =>
    simp only [covered] at h
    obtain ⟨n,hn,h⟩ := bind_ok h
    obtain ⟨_,hs,h⟩ := bind_ok h
    obtain ⟨_,_,h⟩ := bind_ok h
    obtain ⟨_,_,h⟩ := bind_ok h
    rcases List.mem_cons.1 hk with rfl | hk
    · exact ⟨n,lookup_ok hn,(checkedSub_eq_some.1 (lookup_ok hs)).1⟩
    · exact ih h hk

theorem budget_covers {w : W} {ls : List Leg} {b : Budget} (h : checkedBudget w ls = .ok b)
    {l : Leg} (hl : l ∈ ls) :
    ∃ before, w.ledger.bal l.source = some before ∧ outbound l.source ls ≤ before := by
  simp only [checkedBudget] at h
  obtain ⟨t,ht,h⟩ := bind_ok h
  obtain ⟨⟨⟩,hc,_⟩ := bind_ok h
  have mem : l.source ∈ sourceKeys ls := by
    simp only [sourceKeys,List.mem_mergeSort,List.mem_eraseDups]
    exact List.mem_map_of_mem hl
  obtain ⟨n,hn,le⟩ := covered_each hc mem
  have := sums_exact ht l.source
  exact ⟨n,hn,by simp at this; omega⟩

end Iroha.Isi.Custody.Settlement.Atomic
