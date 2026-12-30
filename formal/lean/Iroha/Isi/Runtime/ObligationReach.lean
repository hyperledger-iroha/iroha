import Iroha.Isi.Runtime.ObligationContract

/-! Histories of the obligation registry: registration by account or contract, performance of a
committed effect, completion and block boundaries. -/

namespace Iroha.Isi.Runtime.Obligation

def mark (env : Nat) (l : List Effect) : List Effect :=
  l.map fun x => if x.envelope = env then { x with performed := true } else x

/-- `performing`: the owner issued a committed, still pending instruction of its live obligation, it
executed successfully and the record was not replaced meanwhile. -/
def Pending (env : Nat) (r : Record) : Prop := ∃ x ∈ r.effects, x.envelope = env ∧ x.performed = false

inductive Step (e : Env) : World State → World State → Prop
  | register {w w' a q} : (register e a q).run w = .ok ((), w') → Step e w w'
  | contract {w w' a f q} : (registerContract e a f q).run w = .ok ((), w') → Step e w w'
  | complete {w w' a o} : (complete a o).run w = .ok ((), w') → Step e w w'
  | perform {w : World State} {o r env} : w.fam.records o = some r → live r w.fam.nowMs = true →
      Pending env r → Step e w { w with fam := { w.fam with
        records := put w.fam.records o (some { r with effects := mark env r.effects }) } }
  /-- Later blocks and other families: anything but the registry itself. -/
  | block {w : World State} {t} : t.records = w.fam.records → w.fam.nowMs ≤ t.nowMs →
      Step e w { w with fam := t }

/-- Strictly sorted by envelope: every committed instruction occurs once. -/
def Sorted : List Effect → Prop
  | [] => True
  | x :: l => (∀ y ∈ l, x.envelope < y.envelope) ∧ Sorted l

theorem sorted_filter {p : Effect → Bool} {l : List Effect} (h : Sorted l) : Sorted (l.filter p) := by
  induction l with
  | nil => exact trivial
  | cons a l ih =>
    simp only [List.filter_cons]
    split
    · exact ⟨fun b hb => h.1 b (List.mem_filter.1 hb).1, ih h.2⟩
    · exact ih h.2

theorem sorted_append {l m : List Effect} (hl : Sorted l) (hm : Sorted m)
    (lt : ∀ x ∈ l, ∀ y ∈ m, x.envelope < y.envelope) : Sorted (l ++ m) := by
  induction l with
  | nil => exact hm
  | cons a l ih =>
    refine ⟨?_, ih hl.2 (fun x hx => lt x (List.mem_cons_of_mem _ hx))⟩
    intro b hb
    rcases List.mem_append.1 hb with hb | hb
    · exact hl.1 b hb
    · exact lt a List.mem_cons_self b hb

theorem insertEffect_sorted {x : Effect} {l : List Effect} (h : Sorted l) : Sorted (insertEffect x l) := by
  refine sorted_append (sorted_filter h) ⟨?_, sorted_filter h⟩ ?_
  · intro b hb; simpa using (List.mem_filter.1 hb).2
  · intro a ha y hy
    have ha' : a.envelope < x.envelope := by simpa using (List.mem_filter.1 ha).2
    rcases List.mem_cons.1 hy with rfl | hy
    · exact ha'
    · have : x.envelope < y.envelope := by simpa using (List.mem_filter.1 hy).2
      omega

theorem committed_sorted (is : List Instr) : Sorted (committed is) := by
  have : ∀ (is : List Instr) (acc : List Effect), Sorted acc →
      Sorted (is.foldl (fun acc i => insertEffect ⟨i.envelope, i.wire.getD 0, false⟩ acc) acc) := by
    intro is
    induction is with
    | nil => intro acc h; exact h
    | cons i is ih => intro acc h; exact ih _ (insertEffect_sorted h)
  exact this is [] trivial

theorem mark_sorted {env : Nat} {l : List Effect} (h : Sorted l) : Sorted (mark env l) := by
  induction l with
  | nil => exact trivial
  | cons a l ih =>
    refine ⟨?_, ih h.2⟩
    intro b hb
    obtain ⟨b0, hb0, rfl⟩ := List.mem_map.1 hb
    have := h.1 b0 hb0
    have ea : (if a.envelope = env then { a with performed := true } else a).envelope = a.envelope := by
      split <;> rfl
    have eb : (if b0.envelope = env then { b0 with performed := true } else b0).envelope = b0.envelope := by
      split <;> rfl
    show _ < _
    rw [ea, eb]; exact this

structure Sound (s : State) : Prop where
  own : ∀ o r, s.records o = some r → r.owner = o
  once : ∀ o r, s.records o = some r → Sorted r.effects

theorem sound_put {s t : State} {o : AccountId} {x : Record} (sd : Sound s) (ho : x.owner = o)
    (hs : Sorted x.effects) (e : t.records = put s.records o (some x)) : Sound t := by
  refine ⟨fun i r h => ?_, fun i r h => ?_⟩ <;> rw [e] at h <;> by_cases q : i = o
  · subst q; rw [put_self] at h; cases h; exact ho
  · rw [put_ne q] at h; exact sd.own _ _ h
  · subst q; rw [put_self] at h; cases h; exact hs
  · rw [put_ne q] at h; exact sd.once _ _ h

theorem step_sound {e : Env} {w w' : World State} (sd : Sound w.fam) (st : Step e w w') : Sound w'.fam := by
  cases st with
  | @register w' a q h =>
    obtain ⟨_, rfl⟩ := (register_ok ..).1 h
    exact sound_put (x := recordOf e (ownerOf a w q.contract) q w.fam) sd rfl (committed_sorted _) rfl
  | @contract w' a f q h =>
    obtain ⟨x, _, _, rfl⟩ := (registerContract_ok ..).1 h
    exact sound_put (x := contractRecord e a x q w.fam) sd rfl (committed_sorted _) rfl
  | @complete w' a o h =>
    obtain ⟨_, _, _, rfl⟩ := (complete_ok ..).1 h
    have look : ∀ i r, put w.fam.records o none i = some r → w.fam.records i = some r := by
      intro i r hr
      by_cases q : i = o
      · subst q; rw [put_self] at hr; cases hr
      · rwa [put_ne q] at hr
    exact ⟨fun i r hr => sd.own _ _ (look i r hr), fun i r hr => sd.once _ _ (look i r hr)⟩
  | @perform o r env hr _ _ =>
    exact sound_put (x := { r with effects := mark env r.effects }) sd (sd.own o r hr) (mark_sorted (sd.once o r hr)) rfl
  | block hr _ => exact ⟨fun o r h => sd.own o r (by rw [← hr]; exact h), fun o r h => sd.once o r (by rw [← hr]; exact h)⟩

theorem reach_sound {e : Env} {w w' : World State} (h : Reach (Step e) w w') (sd : Sound w.fam) :
    Sound w'.fam := h.invariant (P := fun w => Sound w.fam) step_sound sd

theorem register_sound {e a q} {w w' : World State} (sd : Sound w.fam)
    (h : (register e a q).run w = .ok ((), w')) : Sound w'.fam := step_sound sd (.register h)
theorem registerContract_sound {e a f q} {w w' : World State} (sd : Sound w.fam)
    (h : (registerContract e a f q).run w = .ok ((), w')) : Sound w'.fam := step_sound sd (.contract h)
theorem complete_sound {a o} {w w' : World State} (sd : Sound w.fam)
    (h : (complete a o).run w = .ok ((), w')) : Sound w'.fam :=
  step_sound (e := ⟨0, fun _ => true, 0, 0, fun _ => ⟨0⟩, 0, fun _ _ _ => true⟩) sd (.complete h)

/-- A performed effect lends no second capability: no pending effect of that envelope remains. -/
theorem perform_once {r : Record} (env : Nat) : ¬ Pending env { r with effects := mark env r.effects } := by
  rintro ⟨x, hx, he, hp⟩
  obtain ⟨y, _, rfl⟩ := List.mem_map.1 hx
  by_cases q : y.envelope = env
  · simp [q] at hp
  · simp [q] at he

/-- Performing the last pending effect ends liveness; performed effects stay performed. -/
theorem mark_keeps {env : Nat} {l : List Effect} {x : Effect} (hx : x ∈ l) (hp : x.performed = true) :
    ∃ y ∈ mark env l, y.envelope = x.envelope ∧ y.performed = true := by
  refine ⟨_, List.mem_map.2 ⟨x, hx, rfl⟩, ?_, ?_⟩ <;> split <;> simp_all

end Iroha.Isi.Runtime.Obligation
