import Amx.Coordinator

/-! Safety at different times and conditional settlement of a finite group of Yes escrows.
Delivery is an attempt to execute Settle. Its certificate checks and the resource and
policy checks on the custody transfer are explicit inputs to progress. -/

-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn prepare<E: AmxEscrow>(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn settle<E: AmxEscrow>(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn settle_prepared<E: AmxEscrow>(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn fits_after_pruning<T>(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn hold(
-- Rust: crates/iroha_core/src/sumeragi/amx/native.rs::fn execute_settle_original(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_amx_movement(

namespace Amx
open Iroha Iroha.Isi.Amx

/-- The prospective size test is equivalent to the native short circuit. A full table
needs one reclaimable row. Even a reclaimable row cannot excuse a pre-existing overflow. -/
theorem fits_after_pruning {α : Type} (rows : List α) (keep : α → Bool) :
    (rows.length ≤ maxPending ∧ (rows.filter keep).length < maxPending) ↔
      rows.length < maxPending ∨
        (rows.length = maxPending ∧ ∃ row ∈ rows, keep row = false) := by
  have le := List.length_filter_le keep rows
  have same : (rows.filter keep).length = rows.length ↔
      ¬ ∃ row ∈ rows, keep row = false := by
    rw [List.length_filter_eq_length_iff]
    simp
  have drops : (∃ row ∈ rows, keep row = false) ↔ (rows.filter keep).length ≠ rows.length := by
    rw [Ne, same, Classical.not_not]
  rw [drops]
  omega

/-- A full Prepare table may admit a new vote exactly when the authenticated watermark
passes a deadline of an entry with no open Yes. Equality still retains the entry. -/
theorem prepare_space_iff (p : Participant) (height : Nat) :
    prepareSpace p height = true ↔ p.prepared.length < maxPending ∨
      (p.prepared.length = maxPending ∧ ∃ e ∈ p.prepared,
        e.deadline < max p.globalHeight height ∧ e.open = false) := by
  simpa [prepareSpace, Participant.observe, Nat.not_le] using
    fits_after_pruning p.prepared (fun e => decide (max p.globalHeight height ≤ e.deadline) || e.open)

/-- A held decision stays protected throughout the last possible Prepare height. -/
theorem hold_space_iff (p : Participant) (height : Nat) :
    holdSpace p height = true ↔ p.held.length < maxPending ∨
      (p.held.length = maxPending ∧ ∃ e ∈ p.held,
        e.height + maxWindow < max p.globalHeight height) := by
  simpa [holdSpace, Participant.observe, Nat.not_le] using
    fits_after_pruning p.held (fun e => decide (max p.globalHeight height ≤ e.height + maxWindow))

/-- The leg on this root has received its final custody disposition. -/
def Closed {A : Type} (S : Sys A) (root : Nat) (d : Decision) : Prop :=
  ∃ s ∈ escrowsOf (S.root root).fam, s.tx = d.tx ∧ s.settled = some d.outcome

variable {A : Type} {c : Crypto}

theorem Trace.consistent (r : Trace A c) (inj : ∀ a b, c.txId a = c.txId b → a = b)
    (initial : Consistent c (r.atStep 0)) (i : Nat) : Consistent c (r.atStep i) :=
  reachable_consistent inj initial (r.reaches (Nat.zero_le i))

private theorem closed_written {S : Sys A} {d : Decision} {root : Nat}
    (cs : Consistent c S) (hn : Closed S root d) : Decided S.coordinator.fam d.tx d.outcome := by
  obtain ⟨s, hs, hx, ho⟩ := hn
  exact hx ▸ cs.settled _ s hs _ ho

/-- Two roots settling the same transaction at any two times agree, even if a coordinator
row is pruned or the authorizing committee changes between observations. -/
theorem Trace.settlement_agreement (r : Trace A c) (inj : ∀ a b, c.txId a = c.txId b → a = b)
    (initial : Consistent c (r.atStep 0)) {i j p q tx o₁ o₂}
    (h₁ : Closed (r.atStep i) p ⟨tx, o₁⟩) (h₂ : Closed (r.atStep j) q ⟨tx, o₂⟩) : o₁ = o₂ := by
  have d₁ := r.decided_later (Nat.le_max_left i j) (closed_written (r.consistent inj initial i) h₁)
  have d₂ := r.decided_later (Nat.le_max_right i j) (closed_written (r.consistent inj initial j) h₂)
  exact (r.consistent inj initial _).coord.unique tx o₁ o₂ d₁ d₂

/-- The leg's settled outcome is stable across all future successful instructions and retries. -/
theorem Trace.closed_later (r : Trace A c) (inj : ∀ a b, c.txId a = c.txId b → a = b)
    (initial : Consistent c (r.atStep 0)) {i j p d} (h : i ≤ j)
    (done : Closed (r.atStep i) p d) : Closed (r.atStep j) p d := by
  obtain ⟨s, hs, hx, ho⟩ := done
  obtain ⟨t, ht, continues, outcome⟩ :=
    settled_once inj (r.consistent inj initial i) (r.reaches h) hs ho
  exact ⟨t, ht, continues.tx.trans hx, outcome⟩

/-- The fee transfers can be paid, the movement passes the current asset policy and
transcript checks, and the custody debit and destination credit can be posted. -/
def MovementReady (ctx : PCtx A) (w : World (PState A)) (move : Move) : Prop :=
  let fees := ctx.kernel.charges w.fam.asset w.ledger move
  ∃ charged posted, replay (fees.1.map moveEvent) w.ledger = .ok charged ∧ move.2.2 ≠ 0 ∧
    ctx.kernel.admit false fees.2 charged move = true ∧ ctx.kernel.transcript false fees.2 move = true ∧
    charged.move move.1 move.2.1 move.2.2 = .ok posted

/-- Applied result of a submitted settlement attempt. Rejected transactions leave the
private root's ledger and escrow at the state preceding this instruction. -/
def attempt (ctx : PCtx A) (args : SettleArgs) (w : World (PState A)) : World (PState A) :=
  match (settle ctx args).run w with
  | .ok (_, v) => v
  | .error _ => w

/-- The inputs needed by one delivery of a certified decision to the right Yes escrow.
The Settles premises include certificate, interval, capture and participant-graph admission.
No successful execution or closed escrow appears among the inputs. -/
structure Ready (ctx : PCtx A) (args : SettleArgs) (w : World (PState A)) (d : Decision)
    (p : Participant) (s : Escrow) : Prop where
  checks : Settles ctx args w p d
  escrow : p.escrow d.tx = some s
  matched : escrowMatches ctx p d.tx s = true
  movement : MovementReady ctx w (releaseMove s d.outcome)

/-- Executing a ready attempt closes this particular escrow in the original handler model. -/
theorem ready_closes {ctx : PCtx A} {args : SettleArgs} {w : World (PState A)} {d p s}
    (h : Ready ctx args w d p s) :
    ∃ t ∈ escrowsOf (attempt ctx args w).fam, t.tx = d.tx ∧ t.settled = some d.outcome := by
  obtain ⟨checks, es, matched, funds⟩ := h
  have member : s ∈ p.escrows := List.mem_of_find?_eq_some es
  have tx : s.tx = d.tx := by simpa using List.find?_some es
  obtain ⟨entry, he, hv⟩ : ∃ e, p.entry d.tx = some e ∧ e.vote = some s.effects := by
    simpa [escrowMatches, Bool.and_eq_true, Option.any_eq_true] using
      (show (p.entry d.tx).any (fun e => e.vote == some s.effects) = true from
        (Bool.and_eq_true_iff.mp matched).2)
  have yes : closes p d.tx = true := by simp [closes, he, hv]
  obtain ⟨charged, posted, fees, nonzero, admit, transcript, movement⟩ := funds
  have released : ∃ m, Released ctx p d w m :=
    ⟨_, .inr ⟨yes, s, es, matched, charged, posted, fees, nonzero, admit, transcript, movement, rfl⟩⟩
  obtain ⟨m, released⟩ := released
  have ok := (settle_ok (u := ())).2 ⟨p, d, m, checks, released, rfl⟩
  simp only [attempt, ok, escrowsOf, settledState, Option.elim_some, settledNext,
    Participant.observe, settledRaw, he, yes, if_true]
  exact ⟨{ s with settled := some d.outcome }, List.mem_map.mpr ⟨s, member, if_pos tx⟩, tx, rfl⟩

/-- At step k a relay includes a matching settlement attempt with an available certificate,
capture context and admissible transfer on this funded participant. -/
def Serviced (r : Trace A c) (k root : Nat) (d : Decision) : Prop :=
  ∃ ctx args p s, ctx.crypto = c ∧ args.dataspace = root ∧ Ready ctx args ((r.atStep k).root root) d p s ∧
    (r.atStep (k+1)).root root = attempt ctx args ((r.atStep k).root root)

/-- A finite set of roots whose individual actions have persistent effects has a common
completion time. No bound on relay latency or ordering is required. -/
private theorem finite_completion {P : Nat → Nat → Prop} (roots : List Nat) (i : Nat)
    (stable : ∀ root k j, k ≤ j → P root k → P root j)
    (each : ∀ root ∈ roots, ∃ k ≥ i, P root k) :
    ∃ k ≥ i, ∀ j ≥ k, ∀ root ∈ roots, P root j := by
  induction roots with
  | nil => exact ⟨i, Nat.le_refl _, by simp⟩
  | cons a tail ih =>
    obtain ⟨ka, hia, ha⟩ := each a (by simp)
    obtain ⟨kt, _, ht⟩ := ih fun d hd => each d (List.mem_cons_of_mem _ hd)
    refine ⟨max ka kt, Nat.le_trans hia (Nat.le_max_left _ _), ?_⟩
    intro j hj root hroot
    rcases List.mem_cons.mp hroot with rfl | hm
    · exact stable _ ka j (Nat.le_trans (Nat.le_max_left _ _) hj) ha
    · exact ht j (Nat.le_trans (Nat.le_max_right _ _) hj) root hm

/-- All specified Yes escrows eventually and permanently close in the global direction.
Every unsettled leg must eventually receive an admissible certified attempt. This is a
service, funding and policy assumption, which can fail even on a live root. -/
theorem Trace.all_serviced_settle (r : Trace A c) (inj : ∀ a b, c.txId a = c.txId b → a = b)
    (initial : Consistent c (r.atStep 0)) (roots : List Nat) {i d}
    (decided : Decided (r.atStep i).coordinator.fam d.tx d.outcome)
    (service : ∀ root ∈ roots, Closed (r.atStep i) root d ∨ ∃ k ≥ i, Serviced r k root d) :
    ∃ k ≥ i, ∀ j ≥ k, Decided (r.atStep j).coordinator.fam d.tx d.outcome ∧
      ∀ root ∈ roots, Closed (r.atStep j) root d := by
  have each : ∀ root ∈ roots, ∃ k ≥ i, Closed (r.atStep k) root d := by
    intro root hr
    rcases service root hr with h | ⟨k, hik, ctx, a, p, s, _, _, ready, acted⟩
    · exact ⟨i, Nat.le_refl _, h⟩
    · exact ⟨k+1, by omega, by simpa [Closed, acted] using ready_closes ready⟩
  obtain ⟨k, hik, all⟩ := finite_completion (P := fun root k => Closed (r.atStep k) root d) roots i
    (fun _ _ _ h => r.closed_later inj initial h) each
  exact ⟨k, hik, fun j hj => ⟨r.decided_later (Nat.le_trans hik hj) decided, all j hj⟩⟩

/-- Starting at a pending Begin, eventual execution of a due global block and
service of the funded legs suffice for a single permanent global and local outcome.
The caller need not know which outcome the interleaved votes will select. -/
theorem Trace.eventual_atomic_resolution (r : Trace A c)
    (inj : ∀ a b, c.txId a = c.txId b → a = b) (initial : Consistent c (r.atStep 0))
    {i b} (pending : Pending (r.atStep i).coordinator.fam b) (roots : List Nat)
    (deadline : ∃ k ≥ i, b.due (r.atStep k).height (r.atStep k).time = true ∧
      (r.atStep (k+1)).coordinator.fam =
        closeBlock (r.atStep k).coordinator.fam (r.atStep k).height (r.atStep k).time)
    (service : ∀ t o, Decided (r.atStep t).coordinator.fam b.tx o →
      ∀ root ∈ roots, Closed (r.atStep t) root ⟨b.tx, o⟩ ∨
        ∃ k ≥ t, Serviced r k root ⟨b.tx, o⟩) :
    ∃ o k, i ≤ k ∧ ∀ j ≥ k, Decided (r.atStep j).coordinator.fam b.tx o ∧
      ∀ root ∈ roots, Closed (r.atStep j) root ⟨b.tx, o⟩ := by
  obtain ⟨k, hik, due, closed⟩ := deadline
  obtain ⟨o, stable⟩ := r.decision_by_due_block hik pending due closed
  have known := stable (k+1) (Nat.le_refl _)
  obtain ⟨done, hd, all⟩ := r.all_serviced_settle inj initial roots
    (d := ⟨b.tx, o⟩) known (service _ o known)
  exact ⟨o, done, by omega, all⟩

end Amx
