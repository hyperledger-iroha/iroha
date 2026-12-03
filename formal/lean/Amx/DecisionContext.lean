import Iroha.Isi.Amx.GlobalHandoff

/-! Historic global committee authority for a delayed decision. This uses the
participant tracker's actual ISI model, including its priority lookup and the
pruning pass after each observed height. -/
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn context(&self, epoch:
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn validate(&self)
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn covers_decision_intervals(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn needs_decision_context(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn requires_context(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn prune_decision_contexts(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn decision_context_filter(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn unresolved_yes(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn settle<E: AmxEscrow>(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn handoff(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn observe(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn verify_block_with_contexts(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn verify_record_with_contexts(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn apply_handoff_retaining_evicted(
-- Rust: crates/iroha_core/src/sumeragi/amx/native.rs::impl Execute for RelayGlobalAmxHandoffV1
-- Rust: crates/iroha_core/src/sumeragi/amx/native/retained.rs::fn copy(

namespace Amx.DecisionContext
open Iroha.Isi.Amx

/-- A context may reside in one of three locations in the participant. -/
def Available (p : Participant) (e : Epoch) : Prop :=
  e = p.tracker.current ∨ p.tracker.previous = some e ∨ e ∈ p.contexts

/-- An admitted historical context is unambiguous, and no newer than the live epoch.
Participant graph validation checks uniqueness and order on restore. -/
structure Known (p : Participant) (e : Epoch) : Prop where
  available : Available p e
  unambiguous : ∀ a, Available p a → a.number = e.number → a = e
  bounded : e.number ≤ p.tracker.current.number

private theorem preserveFind {α} {key keep : α → Bool} {x : α} (hx : keep x = true)
    (xs : List α) (h : xs.find? key = some x) : (xs.filter keep).find? key = some x := by
  induction xs with
  | nil => simp at h
  | cons a xs ih =>
    by_cases ha : key a = true
    · simp [ha] at h
      subst a
      simp [hx, ha]
    · simp [ha] at h
      by_cases hk : keep a = true <;> simp [hk, ha, ih h]

private theorem needs {p : Participant} {x : PEntry} {e : Epoch}
    (hm : x ∈ p.prepared) (ho : x.open = true)
    (left : x.begunAt ≤ e.last) (right : e.first ≤ x.deadline + 1) :
    p.needs e = true := by
  exact List.any_eq_true.mpr ⟨x, hm, by simp [ho, left, right]⟩

private theorem observe_entry {p : Participant} {x : PEntry} {tx height : Nat}
    (hx : p.entry tx = some x) (ho : x.open = true) :
    (p.observe height).entry tx = some x :=
  preserveFind (by simp [ho]) p.prepared hx

private theorem observe_known {p : Participant} {x : PEntry} {e : Epoch} (h : Nat)
    (he : Known p e) (hm : x ∈ p.prepared) (ho : x.open = true)
    (left : x.begunAt ≤ e.last) (right : e.first ≤ x.deadline + 1) :
    Known (p.observe h) e := by
  let g := max p.globalHeight h
  let q : Participant := { p with
    globalHeight := g
    prepared := p.prepared.filter fun x => decide (g ≤ x.deadline) || x.open
    held := p.held.filter fun x => decide (g ≤ x.height + maxWindow) }
  have hmq : x ∈ q.prepared := List.mem_filter.mpr ⟨hm, by simp [ho]⟩
  have hn := needs hmq ho left right
  refine ⟨?_, ?_, he.bounded⟩
  · rcases he.available with hc | hp | hk
    · exact .inl hc
    · exact .inr (.inl hp)
    · exact .inr (.inr (List.mem_filter.mpr ⟨hk, hn⟩))
  · intro a ha
    apply he.unambiguous
    rcases ha with hc | hp | hk
    · exact .inl hc
    · exact .inr (.inl hp)
    · exact .inr (.inr (List.mem_filter.mp hk).1)

private def rotate (p : Participant) (n : Epoch) : Participant :=
  { p with tracker := p.tracker.advance n, contexts := match p.tracker.previous with
    | some old => if p.needs old then p.contexts ++ [old] else p.contexts
    | none => p.contexts }

private theorem rotate_known {p : Participant} {e n : Epoch} (he : Known p e)
    (hn : n.number = p.tracker.current.number + 1) (need : p.needs e = true) :
    Known (rotate p n) e := by
  have older : e.number < n.number := by have := he.bounded; omega
  refine ⟨?_, ?_, Nat.le_of_lt older⟩
  · rcases he.available with hc | hp | hk
    · exact .inr (.inl (congrArg some hc.symm))
    · right; right; simp [rotate, hp, need]
    · right; right
      cases hp : p.tracker.previous with
      | none => simpa [rotate, hp] using hk
      | some old => by_cases h : p.needs old = true <;> simp [rotate, hp, h, hk]
  · intro a ha hnum
    apply he.unambiguous a _ hnum
    rcases ha with hc | hp | hk
    · change a = n at hc
      subst a
      omega
    · exact .inl (Option.some.inj hp).symm
    · cases hp : p.tracker.previous with
      | none => exact .inr (.inr (by simpa [rotate, hp] using hk))
      | some old =>
        by_cases h : p.needs old = true
        · simp [rotate, hp, h] at hk
          rcases hk with hm | rfl
          · exact .inr (.inr hm)
          · exact .inr (.inl hp)
        · exact .inr (.inr (by simpa [rotate, hp, h] using hk))

/-- Height observations and any number of consecutive epoch advances. Duplicate
handoffs leave the participant unchanged. The relation permits arbitrary heights. -/
inductive History (p : Participant) : Participant → Prop
  | start : History p p
  | observed {q} : History p q → (h : Nat) → History p (q.observe h)
  | advanced {q} : History p q → (n : Epoch) → n.number = q.tracker.current.number + 1 →
      (h : Nat) → History p (advancedParticipant q n h)

/-- The effective and replay branches of the native handoff instruction are both
in the history above. -/
theorem handler_in_history {ctx : PCtx A} {p : Participant} {f f' : PState A} {b : Block}
    (hp : f.participant = some p) (ok : handedOffGlobal ctx f p b = some f') :
    ∃ q, f'.participant = some q ∧ History p q := by
  rcases handedOffGlobal_cases ok with rfl | ⟨n, _, _, hn, rfl⟩
  · exact ⟨_, hp, .start⟩
  · exact ⟨_, rfl, .advanced .start n hn _⟩

/-- The original open Yes and its applicable committee survive the same history. -/
theorem entry_context_survives {p q : Participant} {e : Epoch} {x : PEntry} {tx : Nat}
    (hist : History p q) (he : Known p e) (hx : p.entry tx = some x) (ho : x.open = true)
    (left : x.begunAt ≤ e.last) (right : e.first ≤ x.deadline + 1) :
    Known q e ∧ q.entry tx = some x ∧ q.tracker.inst = p.tracker.inst ∧
      q.tracker.global = p.tracker.global := by
  induction hist with
  | start => exact ⟨he, hx, rfl, rfl⟩
  | observed _ h ih =>
    obtain ⟨k, found, inst, scope⟩ := ih
    exact ⟨observe_known h k (List.mem_of_find?_eq_some found) ho left right,
      observe_entry found ho, inst, scope⟩
  | advanced _ n hn h ih =>
    obtain ⟨k, found, inst, scope⟩ := ih
    have hm := List.mem_of_find?_eq_some found
    have kr := rotate_known k hn (needs hm ho left right)
    exact ⟨observe_known h kr hm ho left right, observe_entry (p := rotate _ n) found ho, inst, scope⟩

private theorem lookup {p : Participant} {e : Epoch} (he : Known p e) :
    p.tracker.context p.contexts e.number = some e := by
  have archive (hm : e ∈ p.contexts) : p.contexts.find? (fun a => a.number == e.number) = some e := by
    cases hf : p.contexts.find? (fun a => a.number == e.number) with
    | none => exact False.elim ((List.find?_eq_none.mp hf) e hm (by simp))
    | some a =>
      have hnum : a.number = e.number := by simpa using (List.find?_some (p := fun a : Epoch => a.number == e.number) hf)
      exact congrArg some (he.unambiguous a (.inr (.inr (List.mem_of_find?_eq_some hf))) hnum)
  unfold Tracker.context
  split
  next h => exact congrArg some (he.unambiguous _ (.inl rfl) h.symm)
  next hc =>
    cases hp : p.tracker.previous with
    | none =>
      apply archive
      rcases he.available with h | h | h
      · exact False.elim (hc (congrArg Epoch.number h))
      · simp [hp] at h
      · exact h
    | some prev =>
      dsimp only
      split
      next h => exact congrArg some (he.unambiguous _ (.inr (.inl hp)) h)
      next hn =>
        apply archive
        rcases he.available with h | h | h
        · exact False.elim (hc (congrArg Epoch.number h))
        · rw [hp, Option.some.injEq] at h
          exact False.elim (hn (congrArg Epoch.number h))
        · exact h

/-- A genuinely certified and included decision for an unresolved Yes still
passes the settlement proof check after arbitrarily many handoffs, including
after observation of heights beyond the decision deadline. -/
theorem delayed_decision_verifies {p q : Participant} {x : PEntry} {e : Epoch}
    {proof : RecordProof} {d : Decision} (c : Crypto) (hist : History p q)
    (he : Known p e) (hx : p.entry d.tx = some x) (ho : x.open = true)
    (decision : proof.record = .decision d) (epoch : proof.block.epoch = e.number)
    (covered : e.first ≤ proof.block.height ∧ proof.block.height ≤ e.last)
    (interval : inObligation x d.outcome proof.block = true)
    (cert : c.certified p.tracker.inst p.tracker.global e proof.block = true)
    (inc : c.included proof.block (.decision d) = true) :
    q.tracker.verifyRecord c (keptFor q d.tx) proof = true := by
  simp only [inObligation, Bool.and_eq_true, decide_eq_true_eq] at interval
  have left := Nat.le_trans interval.1.1.1 covered.2
  have bound : proof.block.height ≤ x.deadline + 1 := by
    have h := interval.1.1.2
    split at h <;> omega
  obtain ⟨k, found, inst, scope⟩ := entry_context_survives hist he hx ho left (Nat.le_trans covered.1 bound)
  simp [Tracker.verifyRecord, Tracker.verify, keptFor, found, ho, decision, inc, epoch,
    lookup k, covered, inst, scope, cert]

end Amx.DecisionContext
