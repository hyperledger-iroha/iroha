import Iroha.Isi.Amx.Reachable

/-! Tracking a single Begin through all interleavings of the existing native AMX instruction
model. A due, successfully finalized global block resolves the transaction even if no vote
was relayed. A stopped global root does not satisfy that progress hypothesis.
The transition assumes successful allocation and publication. The native coordinator
plans the edit against an immutable predecessor and funds both generations and the
recording batch before publication. Resource refusal cannot advance the modeled cut.
The model does not derive allocation bounds or prove allocator availability. -/

-- Rust: crates/iroha_core/src/sumeragi/amx/mod.rs::fn advance_sumeragi_amx(
-- Rust: crates/iroha_core/src/sumeragi/amx/native/retained/global.rs::fn project(
-- Rust: crates/iroha_core/src/sumeragi/amx/native/retained/global/snapshot.rs::pub(crate) fn decode_snapshot(
-- Rust: crates/iroha_core/src/sumeragi/amx/native/retained/global/snapshot/fixed.rs::pub(super) fn decision(
-- Rust: crates/iroha_core/src/sumeragi/amx/native/retained/global/snapshot/fixed.rs::pub(super) fn authorization(
-- Rust: crates/iroha_core/src/sumeragi/amx/captured.rs::fn begin_with(
-- Rust: crates/iroha_core/src/sumeragi/amx/captured.rs::fn expire_with(
-- Rust: crates/iroha_core/src/sumeragi/amx/captured.rs::fn relay_with(
-- Rust: crates/iroha_core/src/exec_witness/amx.rs::fn record(
-- Rust: crates/iroha_data_model/src/sumeragi_amx.rs::fn is_due(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/state.rs::fn begin(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/state.rs::fn relay_prepared(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/state.rs::fn expire_one(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/state.rs::fn expire<E>(
-- Rust: crates/iroha_core/src/sumeragi/amx/mod.rs::fn advance_sumeragi_amx_with(
-- Rust: crates/iroha_core/src/sumeragi/amx/mod.rs::fn execute_relay_prepared_original(

namespace Amx
open Iroha Iroha.Isi.Amx

/-- An open row identified by the original participants and both signed deadlines. -/
def Pending (f : GState) (b : Begin) : Prop :=
  ∃ e ∈ f.entries, e.begun = b ∧ e.decided = none

/-- A finalized global decision in the logical history, including after table pruning. -/
def Decided (f : GState) (tx : Nat) (o : Outcome) : Prop :=
  Record.decision ⟨tx, o⟩ ∈ f.written

private structure Maintains (f g : GState) : Prop where
  records : ∀ r ∈ f.written, r ∈ g.written
  pending : ∀ b, Pending f b → Pending g b ∨ ∃ o, Decided g b.tx o

private theorem maintains_frame {f g : GState} (he : g.entries = f.entries)
    (hw : g.written = f.written) : Maintains f g := by
  exact ⟨fun _ hr => hw ▸ hr, fun b hp => .inl (by simpa [Pending, he] using hp)⟩

private theorem maintains_decide (f : GState) (tx : Nat) (o : Outcome) (h t : Nat)
    (votes : List (Nat × Nat)) : Maintains f (decide' f tx o h t votes) := by
  refine ⟨fun _ => List.mem_append_left _, ?_⟩
  rintro b ⟨e, he, rfl, hn⟩
  by_cases hx : e.begun.tx = tx
  · exact .inr ⟨o, by simp [Decided, decide', hx]⟩
  · exact .inl ⟨e, List.mem_map.mpr ⟨e, he, if_neg hx⟩, rfl, hn⟩

private theorem maintains_vote (f : GState) (tx : Nat) (votes : List (Nat × Nat)) :
    Maintains f (recordYes f tx votes) := by
  refine ⟨fun _ h => h, ?_⟩
  rintro b ⟨e, he, rfl, hn⟩
  refine .inl ⟨_, List.mem_map_of_mem he, ?_, ?_⟩ <;> dsimp only <;> split <;> first | rfl | exact hn

/-- A pending transaction at the end of its first due block has an Abort write. -/
theorem due_close_aborts {f : GState} {b : Begin} {h t : Nat}
    (hp : Pending f b) (hd : b.due h t = true) : Decided (closeBlock f h t) b.tx .abort := by
  obtain ⟨e, he, rfl, hn⟩ := hp
  apply List.mem_append_right
  exact List.mem_map.mpr ⟨e, List.mem_filter.mpr ⟨he, by simp [hd, hn]⟩, rfl⟩

private theorem maintains_close (f : GState) (h t : Nat) : Maintains f (closeBlock f h t) := by
  refine ⟨fun _ => List.mem_append_left _, fun b hp => ?_⟩
  cases hd : b.due h t with
  | true => exact .inr ⟨.abort, due_close_aborts hp hd⟩
  | false =>
    obtain ⟨e, he, rfl, hn⟩ := hp
    exact .inl ⟨e, List.mem_filter.mpr ⟨he, by simp [hd]⟩, rfl, hn⟩

private theorem maintains_step {A : Type} {c : Crypto} {S T : Sys A} (st : SysStep c S T) :
    Maintains S.coordinator.fam T.coordinator.fam := by
  cases st with
  | tick | root => exact maintains_frame rfl rfl
  | close => exact maintains_close ..
  | begin ctx tx v _ _ _ h =>
    obtain ⟨_, rfl⟩ := begin_ok.1 h
    exact ⟨fun _ => List.mem_append_left _, fun _ ⟨e, he, hb, hn⟩ =>
      .inl ⟨e, List.mem_append_left _ he, hb, hn⟩⟩
  | expire ctx tx v _ _ h =>
    obtain ⟨_, _, _, rfl⟩ := expire_ok.1 h
    exact maintains_decide ..
  | relay ctx x v _ _ _ _ hr =>
    rcases relay_authority hr with rfl | ⟨e, p, _, _, _, _, _, _, rfl⟩
    · exact maintains_frame rfl rfl
    · dsimp only
      unfold counted
      split
      · exact maintains_decide ..
      · split
        · exact maintains_vote ..
        · exact maintains_decide ..
  | register ctx who d inst anchor v h =>
    obtain ⟨_, _, _, rfl⟩ := registerDataspace_ok.1 h
    exact maintains_frame rfl rfl
  | handoff ctx d b v h =>
    rcases handoff_contiguous h with rfl | ⟨_, _, _, _, _, _, _, he, hw⟩
    · exact maintains_frame rfl rfl
    · exact maintains_frame he hw

/-- A trace allows arbitrary interleaving, retries and stuttering (a tick can keep both clocks). -/
structure Trace (A : Type) (c : Crypto) where
  atStep : Nat → Sys A
  next : ∀ i, SysStep c (atStep i) (atStep (i+1))

variable {A : Type} {c : Crypto}

theorem Trace.reaches (r : Trace A c) {i j : Nat} (h : i ≤ j) :
    SysReachable c (r.atStep i) (r.atStep j) := by
  induction h with
  | refl => exact .refl
  | @step j _ ih => exact .next ih (r.next j)

/-- Any later state still records a decision, including after it prunes the global row. -/
theorem Trace.decided_later (r : Trace A c) {i j tx o} (h : i ≤ j)
    (hd : Decided (r.atStep i).coordinator.fam tx o) : Decided (r.atStep j).coordinator.fam tx o := by
  induction h with
  | refl => exact hd
  | @step j _ ih => exact (maintains_step (r.next j)).records _ ih

/-- No global or participant transition can lose a pending obligation without writing its decision. -/
theorem Trace.pending_or_decided (r : Trace A c) {i j b} (h : i ≤ j)
    (hp : Pending (r.atStep i).coordinator.fam b) :
    Pending (r.atStep j).coordinator.fam b ∨ ∃ o, Decided (r.atStep j).coordinator.fam b.tx o := by
  induction h with
  | refl => exact .inl hp
  | @step j _ ih =>
    rcases ih with hp | ⟨o, hd⟩
    · exact (maintains_step (r.next j)).pending b hp
    · exact .inr ⟨o, (maintains_step (r.next j)).records _ hd⟩

/-- If a block actually finalizes at/after the time cutoff or beyond the height deadline, a
previously pending transaction has a permanent decision by that block. No fresh vote is needed. -/
theorem Trace.decision_by_due_block (r : Trace A c) {i k b} (hik : i ≤ k)
    (hp : Pending (r.atStep i).coordinator.fam b)
    (due : b.due (r.atStep k).height (r.atStep k).time = true)
    (closed : (r.atStep (k+1)).coordinator.fam =
      closeBlock (r.atStep k).coordinator.fam (r.atStep k).height (r.atStep k).time) :
    ∃ o, ∀ j ≥ k+1, Decided (r.atStep j).coordinator.fam b.tx o := by
  rcases r.pending_or_decided hik hp with pending | ⟨o, decided⟩
  · exact ⟨.abort, fun _ hj => r.decided_later hj (closed ▸ due_close_aborts pending due)⟩
  · exact ⟨o, fun _ hj => r.decided_later (by omega) decided⟩

/-- A fresh, admitted certificate for the last outstanding Yes before either cutoff completes
the vote. The model executes the actual relay, including its capture and proof guards. -/
theorem last_yes_commits {ctx : GCtx} {w : World GState} {x : RecordProof} {e : Entry}
    {p : Prepared} {eff : Nat} (hr : x.record = .prepared p)
    (he : openEntry w.fam x.record.tx = some e) (guards : Passed (voteGuards ctx w.fam e x p))
    (fresh : e.yes.any (fun y => y.1 == p.participant) = false) (yes : p.vote = some eff)
    (lastVote : e.yes.length + 1 = e.begun.participants.length)
    (timely : e.begun.due ctx.height ctx.time = false) :
    ∃ v, (relay ctx x).run w = .ok ((), v) ∧ Decided v.fam p.tx .commit := by
  refine ⟨_, relay_ok.2 (.inr ⟨e, p, he, hr, guards, .inr ⟨fresh, rfl⟩⟩), ?_⟩
  simp [Decided, counted, yes, withVote, timely, lastVote, decide']

/-- A fresh admitted No aborts immediately without waiting for the remaining votes. -/
theorem no_vote_aborts {ctx : GCtx} {w : World GState} {x : RecordProof} {e : Entry}
    {p : Prepared} (hr : x.record = .prepared p) (he : openEntry w.fam x.record.tx = some e)
    (guards : Passed (voteGuards ctx w.fam e x p))
    (fresh : e.yes.any (fun y => y.1 == p.participant) = false) (no : p.vote = none) :
    ∃ v, (relay ctx x).run w = .ok ((), v) ∧ Decided v.fam p.tx .abort := by
  refine ⟨_, relay_ok.2 (.inr ⟨e, p, he, hr, guards, .inr ⟨fresh, rfl⟩⟩), ?_⟩
  simp [Decided, counted, no, decide']

end Amx
