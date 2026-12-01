import Iroha.Isi.Custody.LockNativeSafety
import Iroha.Isi.Custody.LockReachable

/-! Lifetime principal accounting for ordinary and waterfall releases over the typed numeric
model. Draws include any principal sent from custody to the beneficiary's consented FI. An
additional sweep from a previously held wallet balance is outside the lock principal. -/
namespace Iroha.Isi.Custody.Locks.Native

inductive History : World State → (Escrow.Id → Totals) → Prop
  | empty (w) (h : ∀ i, rows w i = none) : History w (fun _ => {})
  | opened {w v z a i o} : History w z → (openLock a i o).run w = .ok ((),v) →
      History v (Escrow.put z i.id {})
  | changed {w v z a c id m r} : History w z → rows w id = some r →
      (mutate a c id m).run w = .ok ((),v) → History v (Escrow.put z id ((z id).record m r))

theorem History.budget {w z} (h : History w z) :
    Indexed w ∧ ∀ id r, rows w id = some r → (z id).draws + (z id).refunds + r.remaining = r.amount := by
  induction h with
  | empty w e => exact ⟨fun i _ hr => by simp [e i] at hr,fun i _ hr => by simp [e i] at hr⟩
  | @opened w v z a i o _ run ih =>
    refine ⟨indexed_step ih.1 (.opening run),?_⟩
    obtain ⟨new,_,_,remaining,hr⟩ := open_rows run
    intro j r h
    rw [hr] at h
    by_cases he : j = i.id
    · simp [Escrow.put,he] at h ⊢
      subst r
      exact remaining
    · simp [Escrow.put,he] at h ⊢
      exact ih.2 _ _ h
  | @changed w v z a c id m r _ hrow run ih =>
    refine ⟨indexed_step ih.1 (.mutation run),?_⟩
    obtain ⟨r',n,hr,_,_,hn,ht,hb⟩ := mutate_rows run
    rw [hrow] at hr
    cases hr
    have hid := ih.1 _ _ hrow
    intro k v hv
    rw [ht] at hv
    by_cases he : k = id
    · subst k
      simp [Escrow.put,hid] at hv
      subst v
      simp [Escrow.put,Totals.added]
      have := ih.2 _ _ hrow
      omega
    · simp [Escrow.put,hid,he] at hv ⊢
      exact ih.2 _ _ hv

end Iroha.Isi.Custody.Locks.Native
