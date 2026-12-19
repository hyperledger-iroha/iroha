import Iroha.Isi.Account.RecoveryPolicy
import Iroha.Isi.Account.RecoveryVotes
import Iroha.Isi.Account.RecoveryFinalize

/-! Persistent recovery history. The finalization step is a projection: it permits *any*
intermediate changes to non-request tables by the native invalidation and rekey helpers. The
proof therefore does not assume that a quorum and the timelock alone are sufficient to rekey. -/
namespace Iroha.Isi.Account.Recovery
open Iroha.Isi.Account.Alias (put)

inductive Step : World State → World State → Prop where
  | set (h : (Set.exec who a p).run w = .ok ((),z)) : Step w z
  | clear (h : (Clear.exec who a).run w = .ok ((),z)) : Step w z
  | propose (h : (Propose.exec who n c gen).run w = .ok ((),z)) : Step w z
  | approve (h : (Approve.exec who n gen).run w = .ok ((),z)) : Step w z
  | cancel (h : (Cancel.exec who n gen).run w = .ok ((),z)) : Step w z
  | finalize (ready : Finalize.Eligible w n gen v)
      (frame : m.fam.requests = w.fam.requests)
      (h : (Finalize.finish n v.request ids).run m = .ok ((),z)) : Step w z
  /-- A change outside the recovery family can change time and lease eligibility. -/
  | frame (h : z.fam.requests = w.fam.requests) : Step w z

inductive Reachable : World State → World State → Prop where
  | refl : Reachable w w
  | next : Reachable w m → Step m z → Reachable w z

def Exclusive (rows : Name → Option Request) : Prop :=
  ∀ n r, rows n = some r → ∀ a, r.approvals a = true → r.cancellations a = false

private theorem exclusive_put (h : Exclusive s.requests)
    (hr : ∀ a, r.approvals a = true → r.cancellations a = false) :
    Exclusive (setRequest s n r).requests := by
  intro key v hv who
  by_cases he : key = n
  · subst key; simp [setRequest,put] at hv; subst v; exact hr _
  · exact h key v (by simpa [setRequest,put,he] using hv) who

theorem Step.exclusive (h : Step w z) (ex : Exclusive w.fam.requests) : Exclusive z.fam.requests := by
  cases h with
  | set h => rw [Set.history h]; exact ex
  | clear h => rw [Clear.history h]; exact ex
  | frame h => rwa [h]
  | propose h =>
    obtain ⟨_,_,_,_,_,_,_,_,_,_,rfl⟩ := (Propose.ok_iff ..).1 h
    exact exclusive_put ex (fun _ _ => rfl)
  | approve h =>
    obtain ⟨_,_,_,_,_,r,hr,_,_,_,hv,rfl⟩ := (Approve.ok_iff ..).1 h
    apply exclusive_put ex
    intro a ha
    simp only [voted,put] at *
    split at ha
    · rename_i eq; exact eq ▸ hv
    · exact ex _ r hr a ha
  | cancel h =>
    obtain ⟨o,_,p,_,r,hr,_,_,_,_,rfl⟩ := (Cancel.ok_iff ..).1 h
    apply exclusive_put ex
    intro a
    simp only [cancelled]
    split
    · exact ex _ r hr a
    · simp only [put]; split
      · simp
      · exact ex _ r hr a
  | finalize eligible frame h =>
    obtain rfl := (Finalize.finish_ok ..).1 h
    apply exclusive_put (by rwa [frame])
    intro a ha
    exact ex _ _ eligible.2.2.1 a ha

theorem Reachable.exclusive (h : Reachable w z) (ex : Exclusive w.fam.requests) : Exclusive z.fam.requests := by
  induction h with
  | refl => exact ex
  | next _ s ih => exact s.exclusive ih

/-- A generation has become permanently unusable once terminal or overtaken by a newer request. -/
def Sealed (rows : Name → Option Request) (n : Name) (g : Nat) : Prop :=
  ∃ r, rows n = some r ∧ (g < r.generation ∨ (g = r.generation ∧ r.status ≠ .pending))

private theorem preserve_seal {s : State} {r : Request} {n key : Name}
    (h : Sealed s.requests key gen)
    (atKey : n = key → ∀ old, s.requests n = some old →
        (gen < old.generation ∨ gen = old.generation ∧ old.status ≠ .pending) →
        gen < r.generation ∨ gen = r.generation ∧ r.status ≠ .pending) :
    Sealed (setRequest s n r).requests key gen := by
  obtain ⟨old,ho,hs⟩ := h
  by_cases he : n = key
  · subst key
    exact ⟨r,by simp [setRequest,put],atKey rfl old ho hs⟩
  · exact ⟨old,by simpa [setRequest,put,Ne.symm he] using ho,hs⟩

theorem Step.sealed (step : Step w z) (h : Sealed w.fam.requests key gen) : Sealed z.fam.requests key gen := by
  cases step with
  | set ht => rwa [Set.history ht]
  | clear ht => rwa [Clear.history ht]
  | frame ht => rwa [ht]
  | propose ht =>
    obtain ⟨_,_,_,_,_,_,_,hg,_,_,rfl⟩ := (Propose.ok_iff ..).1 ht
    apply preserve_seal h
    intro _ old ho hs
    simp [nextGen,ho] at hg
    simp only [newRequest]
    exact Or.inl (by rcases hs with lt | ⟨eq',_⟩ <;> omega)
  | approve ht =>
    obtain ⟨_,_,_,_,_,r,hr,_,hp,_,_,rfl⟩ := (Approve.ok_iff ..).1 ht
    apply preserve_seal h
    intro _ old ho hs
    rw [hr] at ho
    cases ho
    exact Or.inl (hs.resolve_right (fun he => he.2 hp))
  | cancel ht =>
    obtain ⟨_,_,_,_,r,hr,_,hp,_,_,rfl⟩ := (Cancel.ok_iff ..).1 ht
    apply preserve_seal h
    intro _ old ho hs
    rw [hr] at ho
    cases ho
    have lt := hs.resolve_right (fun he => he.2 hp)
    left
    unfold cancelled
    split <;> exact lt
  | finalize eligible frame ht =>
    obtain rfl := (Finalize.finish_ok ..).1 ht
    apply preserve_seal (by rwa [frame])
    intro _ old ho hs
    rw [frame,eligible.2.2.1] at ho
    cases ho
    exact Or.inl (hs.resolve_right (fun he => he.2 eligible.2.2.2.2.1))

theorem Reachable.sealed (h : Reachable w z) (prior : Sealed w.fam.requests n gen) :
    Sealed z.fam.requests n gen := by
  induction h with
  | refl => exact prior
  | next _ step ih => exact step.sealed ih

theorem Reachable.no_stale_approval (h : Reachable w z) (prior : Sealed w.fam.requests n gen) :
    ∀ who z', (Approve.exec who n gen).run z ≠ .ok ((),z') := by
  intro who z' res
  obtain ⟨r,hr,hg,hs⟩ := Approve.same_generation res
  obtain ⟨r',hr',hx⟩ := h.sealed prior
  rw [hr] at hr'; cases hr'
  rcases hx with lt | ⟨_,ne⟩
  · omega
  · exact ne hs

end Iroha.Isi.Account.Recovery
