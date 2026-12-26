import Sumeragi.CompiledViewInvariant
import Sumeragi.CompiledResendProgram

/-!
# Current-view resends release exactly the copy in `Core.mine`

`CompiledSigningTrace.Seg.resendPrepare`, `Seg.resendCommit` and `Seg.rebroadcast` assume
`held`: the released message is the round's own copy in `Core.mine`. The generated
`CompiledResendProgram` gives the messages that `raise_stage`, `retransmit_tick` and
`rebroadcast` release, as functions of the `Core.mine` fields they read. The theorems
below discharge `held` for each of them and build the resend stretches.

What the translator (`scripts/formal/sumeragi_resend_mir.py`) checks, and this module
assumes:

* `route(&vote)` releases `WireMessage::Vote(vote.clone())`, and `rebroadcast` broadcasts the
  cloned timeout. A separate `replay_prepare` call follows this timeout
  check. It cannot reach a signer or lock writer. `PrepareReplay` covers
  the two historical collectors, their exact local votes and either
  recovered quorum separately.
* `route`, `members_except_me` and `has_pqc_of_view` reach no signer-state writer and no
  `sign_timeout`, `on_qc`, `on_verified_tc` or `commit_height`. So `Core.mine` at the
  release equals `Core.mine` at the read. In `raise_stage` the array is built before the
  loop, so this matters there.

Outside the model, because `Signer.Event` has no proposal event:

* `repush_proposal` sends `ProposalMessage { proposal: mine.proposal, availability }` to
  members whose latest `Status` lacks it, and pushes `Action::DisseminatePayload` with the
  held body. It reaches no signer writer.
* `resend_recorded_proposal` calls `send_proposal` with the record's proposal of the
  current view, after a restart, once the body is loaded. That call re-signs it and
  writes the proposal fields (`Seg.proposal`).
-/

namespace Sumeragi.CompiledResend

open CompiledSigningProgram CompiledSigningTrace CompiledViewInvariant CompiledResendProgram
open SigningRefinement (View)

/-- The own vote of a retransmit slot. -/
def slotVote (m : MineImage) : Slot → Option OwnVote
  | .prepare => m.prepare
  | .commit => m.commit

/-- **`raise_stage` routes only `Core.mine`'s votes.** -/
theorem raise_held (m : MineImage) (hasPqc : Bool) :
    ∀ sv ∈ raiseResends m.prepare m.commit hasPqc, slotVote m sv.1 = some sv.2 := by
  intro sv mem
  simp only [raiseResends, List.filterMap_cons, List.filterMap_nil] at mem
  cases hp : m.prepare <;> cases hc : m.commit <;> cases hasPqc <;>
    simp [hp, hc, Option.filter] at mem <;>
    first
    | (rcases mem with rfl | rfl <;> simp [slotVote, hp, hc])
    | (subst mem; simp [slotVote, hp, hc])

/-- **`retransmit_tick` routes only `Core.mine`'s votes.** -/
theorem retransmit_held (due : Slot → Bool) (m : MineImage) (hasPqc : Bool) :
    ∀ sv ∈ retransmitResends due m.prepare m.commit hasPqc, slotVote m sv.1 = some sv.2 := by
  intro sv mem
  simp only [retransmitResends, List.filterMap_cons, List.filterMap_nil] at mem
  cases d0 : due .prepare <;> cases d1 : due .commit <;>
    cases hp : m.prepare <;> cases hc : m.commit <;> cases hasPqc <;>
    simp [d0, d1, hp, hc, Option.filter] at mem <;>
    first
    | (rcases mem with rfl | rfl <;> simp [slotVote, hp, hc])
    | (subst mem; simp [slotVote, hp, hc])

/-- **The timeout branch of `rebroadcast` uses `Core.mine`'s timeout.** -/
theorem rebroadcast_held {T : Type} (timeout : Option T) (sameView : T → Bool)
    (timeoutView : Option View) (view : View) (p : T)
    (sent : rebroadcastSend timeout sameView timeoutView view = some p) : timeout = some p := by
  unfold rebroadcastSend at sent
  split at sent
  · cases timeout with
    | none => simp [Option.filter] at sent
    | some t =>
      simp only [Option.filter] at sent
      split at sent
      · exact sent
      · cases sent
  · cases sent

/-- A resend of a slot's held vote is a neutral stretch. -/
def resendNeutral (σ : Sig) (sv : Slot × OwnVote) (held : slotVote σ.mine sv.1 = some sv.2) :
    Neutral σ .idle [voteEvent sv.2] σ :=
  match sv, held with
  | (.prepare, v), held => .resendPrepare σ v held
  | (.commit, v), held => .resendCommit σ v held

/-- The stretches of a list of held resends. -/
def resendSegs (l : List (Slot × OwnVote)) : List (Event × List Event) :=
  l.map fun sv => (.idle, [voteEvent sv.2])

/-- A list of held resends extends a `VTrace` by one neutral step each. -/
theorem vtrace_resends {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat}
    {s : VState} {rel : List (Event × Nat)} (l : List (Slot × OwnVote))
    (held : ∀ sv ∈ l, slotVote s.sig.mine sv.1 = some sv.2) (vt : VTrace base cut s₀ h n s rel) :
    VTrace base cut s₀ (extend h n rel (resendSegs l)).1 (extend h n rel (resendSegs l)).2.1 s
      (extend h n rel (resendSegs l)).2.2 := by
  induction l generalizing h n rel with
  | nil => exact vt
  | cons sv rest ih =>
    have step := VTrace.step vt (VStep.neutral (resendNeutral s.sig sv (held sv (List.mem_cons_self ..))))
    exact ih (fun x mem => held x (List.mem_cons_of_mem _ mem)) step

/-- **`raise_stage`'s resends** are neutral `VTrace` steps; `held` is discharged. -/
theorem raise_vtrace {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat}
    {s : VState} {rel : List (Event × Nat)} (hasPqc : Bool) (vt : VTrace base cut s₀ h n s rel) :
    let l := resendSegs (raiseResends s.sig.mine.prepare s.sig.mine.commit hasPqc)
    VTrace base cut s₀ (extend h n rel l).1 (extend h n rel l).2.1 s (extend h n rel l).2.2 :=
  vtrace_resends _ (raise_held s.sig.mine hasPqc) vt

/-- **`retransmit_tick`'s resends** are neutral `VTrace` steps; `held` is discharged. -/
theorem retransmit_vtrace {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event}
    {n : Nat} {s : VState} {rel : List (Event × Nat)} (due : Slot → Bool) (hasPqc : Bool)
    (vt : VTrace base cut s₀ h n s rel) :
    let l := resendSegs (retransmitResends due s.sig.mine.prepare s.sig.mine.commit hasPqc)
    VTrace base cut s₀ (extend h n rel l).1 (extend h n rel l).2.1 s (extend h n rel l).2.2 :=
  vtrace_resends _ (retransmit_held due s.sig.mine hasPqc) vt

/-- **`rebroadcast`'s resend** is a neutral stretch; `held` is discharged. The image of a
timeout is its view and the view of the QC it carries. -/
def rebroadcastNeutral (σ : Sig) (view : View) (p : Nat × Option Nat)
    (sent : rebroadcastSend σ.mine.timeout (fun q => q.1 == view.val) σ.timeoutView view = some p) :
    Neutral σ .idle [.timeout p.1 p.2] σ :=
  .rebroadcast σ p (rebroadcast_held _ _ _ _ _ sent)

/-- A concrete instance: an own Prepare and Commit, no phase QC yet, both slots due. -/
example (v w : OwnVote) :
    raiseResends (some v) (some w) false = [(.prepare, v), (.commit, w)] ∧
      retransmitResends (fun _ => true) (some v) (some w) true = [(.commit, w)] ∧
      rebroadcastSend (some (1, some 0)) (fun q : Nat × Option Nat => q.1 == 1) (some 1) 1 =
        some (1, some 0) := by
  refine ⟨rfl, rfl, ?_⟩
  decide

end Sumeragi.CompiledResend
