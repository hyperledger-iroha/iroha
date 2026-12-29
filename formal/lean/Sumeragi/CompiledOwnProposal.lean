import Sumeragi.CompiledOwnProposalProgram
import Sumeragi.CompiledJustify

/-! # The leader's own proposal obeys the view-change rule

Theorems over `CompiledOwnProposalProgram`, the projection of the reviewed MIR of
`leader_eligible`, `propose`, `try_repropose`, `request_authoring`,
`on_payload_authored`, `propose_block`, `send_proposal` and
`resend_recorded_proposal`.

A leader votes Prepare for its own proposal without `on_proposal`: one of four
callers supplies `send_proposal` with a block and its signed attachments, and
`send_proposal` ends with `accept_proposal(None, proposal, bh, ad)`
(`CompiledJustifyProgram.accept`) when no proposal is held. `Rule P view justify bh`
describes the ordinary branch. At view zero there is no TC. Later views use a TC for
`view − 1` with property `P` whose PrepareQC, when present, names `bh`.

* `rule_propose`, `rule_repropose`: `propose` and `try_repropose` take the TC from
  `Core.high_tc`, require `tc.view + 1 == view`, and re-propose the body stored under
  the PrepareQC's block hash. With bodies stored under their hash (`Keyed`), the
  block hash is the PrepareQC's.
* `propose_build`: `propose` requests a fresh build only when `Core.high_tc` is the
  TC of `view − 1` and carries no PrepareQC.
* `rule_authored`: the fresh block of `request_authoring` and `on_payload_authored`
  is justified by `Core.high_tc` read at `request_authoring`, which tests the TC's
  view. At reservation a high requires exclusion evidence. The plain rule holds under
  `gate` when that TC carries no PrepareQC. `authored_gate` derives the condition
  from the plain reservation. The separate `OverrideSent` branch handles a high
  with its authenticated exclusion witness.
* `rule_resend`: the resend path re-sends the recorded proposal of the view; the rule
  holds when the record satisfies it. `recorded_rule` shows the record `propose_block`
  writes satisfies it whenever its call does.
* `own_rule`: the stronger rule for each no-exclusion call, by source.
* `own_view_zero`: at view zero an own proposal carries no TC, and the held proposal
  expects no result (`accept_zero`).

What `accept_proposal(None, ..)` skips relative to `on_proposal`: the proposal
signature check, `check_held`, `check_justify` (the TC's height, view, instance and
`verify_tc_cached`), `check_parent` and `check_header` (instance, height, epoch,
parent, payload size, the TC rule, origin view, proposer, skipped leaders). The TC's
view and the TC rule are re-established above from the leader's own decision; its
soundness comes from the `Core.high_tc` writer table (`OwnProposalJustified`). -/
namespace Sumeragi.CompiledOwnProposal

open CompiledOwnProposalProgram CompiledJustifyProgram
open VotePool (QC)

/-! ## Program facts -/

theorem checkedAdd_one {a v : UInt64} (h : (checkedAdd a 1 == some v) = true) :
    a.toNat + 1 = v.toNat := by
  unfold checkedAdd at h
  split at h
  · rename_i lt
    have e : a + 1 = v := by simpa using h
    subst e
    have one : (1 : UInt64).toNat = 1 := rfl
    rw [one] at lt
    rw [UInt64.toNat_add, one]
    exact (Nat.mod_eq_of_lt lt).symm
  · simp at h

theorem checkedAdd_ne_zero {a : UInt64} : (checkedAdd a 1 == some 0) = false := by
  cases h : (checkedAdd a 1 == some 0)
  · rfl
  · have := checkedAdd_one h
    simp at this

theorem propose_block {i : ProposeIn} {body : Nat} {justify : Option TcHead}
    (h : propose i = .block body justify) :
    ∃ tc q, justify = some tc ∧ i.highTc = some tc ∧ tc.view.toNat + 1 = i.view.toNat ∧
      tc.high = some q ∧ i.blocks q.fields.value.blockHash = some body := by
  unfold propose at h
  cases he : i.eligible with
  | none => simp [he] at h
  | some me =>
    simp only [he] at h
    by_cases hz : (i.view == 0) = true
    · simp [hz] at h
    · simp only [hz, Bool.false_eq_true, ite_false] at h
      cases hf : i.highTc.filter (fun tc => proposeNext tc i.view) with
      | none => simp [hf] at h
      | some tc =>
        simp only [hf] at h
        obtain ⟨hh, hn⟩ := Option.filter_eq_some_iff.mp hf
        cases hq : tc.high.filter (fun _ => !ignoreLock) with
        | none => simp [hq] at h
        | some q =>
          simp only [hq] at h
          obtain ⟨hq', _⟩ := Option.filter_eq_some_iff.mp hq
          cases hb : i.blocks q.fields.value.blockHash with
          | none => simp [hb] at h
          | some b =>
            simp only [hb, ProposeOut.block.injEq] at h
            obtain ⟨rfl, rfl⟩ := h
            exact ⟨tc, q, rfl, hh, checkedAdd_one hn, hq', hb⟩

/-- `propose` requests a fresh build only for `TC(view − 1)` without a PrepareQC. -/
theorem propose_build {i : ProposeIn} (h : propose i = .build) :
    ∃ tc, i.highTc = some tc ∧ tc.view.toNat + 1 = i.view.toNat ∧ tc.high = none := by
  unfold propose at h
  cases he : i.eligible with
  | none => simp [he] at h
  | some me =>
    simp only [he] at h
    by_cases hz : (i.view == 0) = true
    · simp [hz] at h
    · simp only [hz, Bool.false_eq_true, ite_false] at h
      cases hf : i.highTc.filter (fun tc => proposeNext tc i.view) with
      | none => simp [hf] at h
      | some tc =>
        simp only [hf] at h
        obtain ⟨hh, hn⟩ := Option.filter_eq_some_iff.mp hf
        cases hq : tc.high with
        | none => exact ⟨tc, hh, checkedAdd_one hn, hq⟩
        | some q =>
          simp only [hq, Option.filter, ignoreLock, Bool.not_false, ite_true] at h
          cases hb : i.blocks q.fields.value.blockHash <;> simp [hb] at h

/-- At view zero `propose` only schedules the build. -/
theorem propose_zero {i : ProposeIn} (zero : i.view = 0) :
    propose i = .idle ∨ propose i = .schedule := by
  unfold propose
  cases i.eligible with
  | none => exact Or.inl rfl
  | some _ => simp [zero]

theorem tryRepropose_some {i : ReproposeIn} {body : Nat} {justify : Option TcHead}
    (h : tryRepropose i = some (body, justify)) :
    ∃ tc q, justify = some tc ∧ i.highTc = some tc ∧ tc.view.toNat + 1 = i.view.toNat ∧
      tc.high = some q ∧ i.blocks q.fields.value.blockHash = some body := by
  unfold tryRepropose at h
  cases hh : i.highTc with
  | none => simp [hh] at h
  | some tc =>
    simp only [hh] at h
    cases hb : tc.high.bind (fun q => i.blocks q.fields.value.blockHash) with
    | none => simp [hb] at h
    | some b =>
      simp only [hb] at h
      obtain ⟨q, hq, hbq⟩ := Option.bind_eq_some_iff.mp hb
      by_cases hn : reproposeNext tc i.view = true
      · simp only [hn, ite_true, Option.some.injEq, Prod.mk.injEq] at h
        obtain ⟨rfl, rfl⟩ := h
        exact ⟨tc, q, rfl, rfl, checkedAdd_one hn, hq, hbq⟩
      · simp [hn] at h

theorem requestAuthoring_some {i : AuthoringIn} {j : Option TcHead} (h : requestAuthoring i = some j) :
    (i.view = 0 ∧ j = none) ∨ ∃ tc, j = some tc ∧ i.highTc = some tc ∧ tc.view.toNat + 1 = i.view.toNat := by
  unfold requestAuthoring at h
  cases he : i.eligible with
  | none => simp [he] at h
  | some me =>
    simp only [he] at h
    by_cases hz : (i.view == 0) = true
    · simp only [hz, ite_true, Option.some.injEq] at h
      exact Or.inl ⟨by simpa using hz, h.symm⟩
    · simp only [hz, Bool.false_eq_true, ite_false] at h
      cases hh : i.highTc with
      | none => simp [hh] at h
      | some tc =>
        simp only [hh] at h
        by_cases hn : authoringNext tc i.view = true
        · simp only [hn, ite_true, Option.some.injEq] at h
          exact Or.inr ⟨tc, h.symm, rfl, checkedAdd_one hn⟩
        · simp [hn] at h

/-- A deferred authoring reaches no `propose_block` call. The model has no
`proposal_admission` field. That the Rust branch also writes none is pinned by the
MIR template in `sumeragi_own_proposal_mir.py`, not proved here. -/
theorem deferred_no_proposal (i : AuthoredIn) (defer : i.deferReservation = true) :
    onPayloadAuthored i = none := by
  simp [onPayloadAuthored, defer]

theorem onPayloadAuthored_some {i : AuthoredIn} {body : Nat} {j : Option TcHead}
    (h : onPayloadAuthored i = some (body, j)) :
    i.authoring = some j ∧ i.originView = i.view ∧ body = i.body := by
  unfold onPayloadAuthored at h
  split at h
  · contradiction
  unfold authoredCandidate at h
  by_cases stop : (i.awaiting || i.eligible.isNone || !i.admitted || i.otherInstance || i.otherConfig) = true
  · simp [stop] at h
  simp only [stop, Bool.false_eq_true, ite_false] at h
  cases hr : i.requested with
  | none => simp [hr] at h
  | some r =>
    simp only [hr] at h
    by_cases hq : (i.req != r) = true
    · simp [hq] at h
    simp only [hq, Bool.false_eq_true, ite_false] at h
    cases ha : i.authoring with
    | none => simp [ha] at h
    | some justify =>
      simp only [ha] at h
      by_cases bad : (i.otherHeader || (i.templateHeight != i.height) || (i.originView != i.view) ||
          i.otherEpoch || i.otherParent || i.otherResult) = true
      · simp [bad] at h
      simp only [bad, Bool.false_eq_true, ite_false] at h
      by_cases hadm : i.admission = true
      · simp only [hadm, Bool.not_true, Bool.false_eq_true, ite_false, Option.some.injEq,
          Prod.mk.injEq] at h
        obtain ⟨rfl, rfl⟩ := h
        have origin : (i.originView != i.view) = false := by
          cases e : (i.originView != i.view)
          · rfl
          · simp [e] at bad
        exact ⟨rfl, by simpa using origin, rfl⟩
      · simp [hadm] at h

theorem proposeBlock_some {i : BlockIn} {o : BlockOut} (h : proposeBlock i = some o) :
    o.body = i.body ∧ o.justify = i.justify ∧
      o.recorded = if i.hasRecord then some ⟨i.view, i.hash i.body, i.justify⟩ else none := by
  unfold proposeBlock at h
  cases he : i.eligible with
  | none => simp [he] at h
  | some me =>
    simp only [he, Option.some.injEq] at h
    subst h
    exact ⟨rfl, rfl, rfl⟩

theorem sendProposal_accepts {i : SendIn} {v : UInt64} {j : Option TcHead} {bh : Nat}
    (h : (sendProposal i).accepts = some (v, j, bh)) :
    v = i.view ∧ j = i.justify ∧ bh = i.hash i.body ∧ i.held = none := by
  unfold sendProposal at h
  split at h
  · simp at h
  · by_cases hn : i.held.isNone = true
    · simp only [hn, ite_true, Option.some.injEq, Prod.mk.injEq] at h
      obtain ⟨rfl, rfl, rfl⟩ := h
      exact ⟨rfl, rfl, rfl, Option.isNone_iff_eq_none.mp hn⟩
    · simp [hn] at h

/-- `accept_proposal` is called only after the proposal was broadcast. -/
theorem sendProposal_sent {i : SendIn} {p : UInt64 × Option TcHead × Nat}
    (h : (sendProposal i).accepts = some p) : (sendProposal i).sent = some p := by
  unfold sendProposal at h ⊢
  split at h
  · simp at h
  · by_cases hn : i.held.isNone = true
    · simp only [hn, ite_true, Option.some.injEq] at h
      rw [h]
    · simp [hn] at h

theorem resendRecorded_some {i : ResendIn} {me : Me} {body : Nat} {j : Option TcHead}
    (h : resendRecorded i = some (me, body, j)) :
    ∃ r bh, i.pending = some bh ∧ i.recorded = some r ∧ r.view = i.view ∧ r.blockHash = bh ∧
      i.blocks bh = some body ∧ j = r.justify := by
  unfold resendRecorded at h
  cases hp : i.pending with
  | none => simp [hp] at h
  | some bh =>
    simp only [hp] at h
    cases hs : i.signer with
    | none => simp [hs] at h
    | some m =>
      simp only [hs] at h
      cases hf : i.recorded.filter (fun r => (r.view == i.view) && (r.blockHash == bh)) with
      | none => simp [hf] at h
      | some r =>
        simp only [hf] at h
        obtain ⟨hr, hm⟩ := Option.filter_eq_some_iff.mp hf
        obtain ⟨hv, hb⟩ := Bool.and_eq_true_iff.mp hm
        cases hbody : i.blocks bh with
        | none => simp [hbody] at h
        | some b =>
          simp only [hbody, Option.some.injEq, Prod.mk.injEq] at h
          obtain ⟨_, rfl, rfl⟩ := h
          exact ⟨r, bh, rfl, hr, by simpa using hv, by simpa using hb, hbody, rfl⟩

/-! ## The rule -/

/-- Bodies are stored under their hash: `AvailableBody::hash(&blocks[k]) = k`. -/
def Keyed (blocks : Nat → Option Nat) (hash : Nat → Nat) : Prop :=
  ∀ k b, blocks k = some b → hash b = k

/-- The view-change rule at one proposal: at view zero no TC; above it a TC for
`view − 1` with property `P` whose PrepareQC, when present, names the block. -/
def Rule (P : TcHead → Prop) (view : UInt64) (justify : Option TcHead) (bh : Nat) : Prop :=
  (view = 0 ∧ justify = none) ∨
    ∃ tc, justify = some tc ∧ tc.view.toNat + 1 = view.toNat ∧ P tc ∧
      ∀ q, tc.high = some q → bh = q.fields.value.blockHash

theorem Rule.zero {P : TcHead → Prop} {j : Option TcHead} {bh : Nat} (r : Rule P 0 j bh) : j = none := by
  rcases r with ⟨_, h⟩ | ⟨tc, _, view, _⟩
  · exact h
  · simp at view

theorem Rule.pos {P : TcHead → Prop} {v : UInt64} {j : Option TcHead} {bh : Nat} (r : Rule P v j bh)
    (pos : v ≠ 0) :
    ∃ tc, j = some tc ∧ tc.view.toNat + 1 = v.toNat ∧ P tc ∧
      ∀ q, tc.high = some q → bh = q.fields.value.blockHash := by
  rcases r with ⟨zero, _⟩ | h
  · exact absurd zero pos
  · exact h

theorem Rule.mono {P P' : TcHead → Prop} (imp : ∀ tc, P tc → P' tc) {v : UInt64} {j : Option TcHead}
    {bh : Nat} (r : Rule P v j bh) : Rule P' v j bh := by
  rcases r with h | ⟨tc, hj, hv, hp, hq⟩
  · exact Or.inl h
  · exact Or.inr ⟨tc, hj, hv, imp tc hp, hq⟩

/-- `propose`'s re-proposal: the TC of `Core.high_tc`, the stored body of its PrepareQC. -/
theorem rule_propose {P : TcHead → Prop} {p : ProposeIn} {body : Nat} {j : Option TcHead}
    (decided : propose p = .block body j) {hash : Nat → Nat} (keyed : Keyed p.blocks hash)
    (source : ∀ tc, p.highTc = some tc → P tc) : Rule P p.view j (hash body) := by
  obtain ⟨tc, q, rfl, hh, hv, hq, hb⟩ := propose_block decided
  refine Or.inr ⟨tc, rfl, hv, source tc hh, fun q' hq' => ?_⟩
  rw [hq] at hq'
  cases hq'
  exact keyed _ _ hb

/-- `try_repropose`: the same rule. -/
theorem rule_repropose {P : TcHead → Prop} {r : ReproposeIn} {body : Nat} {j : Option TcHead}
    (decided : tryRepropose r = some (body, j)) {hash : Nat → Nat} (keyed : Keyed r.blocks hash)
    (source : ∀ tc, r.highTc = some tc → P tc) : Rule P r.view j (hash body) := by
  obtain ⟨tc, q, rfl, hh, hv, hq, hb⟩ := tryRepropose_some decided
  refine Or.inr ⟨tc, rfl, hv, source tc hh, fun q' hq' => ?_⟩
  rw [hq] at hq'
  cases hq'
  exact keyed _ _ hb

/-- A fresh block: the justification `request_authoring` stored, under `gate`. -/
theorem rule_authored {P : TcHead → Prop} {a : AuthoringIn} {j : Option TcHead}
    (stored : requestAuthoring a = some j)
    (gate : ∀ tc, a.highTc = some tc → tc.view.toNat + 1 = a.view.toNat → tc.high = none)
    (source : ∀ tc, a.highTc = some tc → P tc) (bh : Nat) : Rule P a.view j bh := by
  rcases requestAuthoring_some stored with h | ⟨tc, rfl, hh, hv⟩
  · exact Or.inl h
  · refine Or.inr ⟨tc, rfl, hv, source tc hh, fun q hq => ?_⟩
    rw [gate tc hh hv] at hq
    cases hq

/-- The resend path re-sends a recorded proposal that obeys the rule. -/
theorem rule_resend {P : TcHead → Prop} {r : ResendIn} {me : Me} {body : Nat} {j : Option TcHead}
    (decided : resendRecorded r = some (me, body, j)) {hash : Nat → Nat} (keyed : Keyed r.blocks hash)
    (rule : ∀ rec, r.recorded = some rec → Rule P rec.view rec.justify rec.blockHash) :
    Rule P r.view j (hash body) := by
  obtain ⟨rec, bh, _, hr, hv, hb, hbody, rfl⟩ := resendRecorded_some decided
  have := rule rec hr
  rw [hv] at this
  rw [keyed _ _ hbody, ← hb]
  exact this

/-- The record `propose_block` writes obeys the rule its call obeyed. -/
theorem recorded_rule {P : TcHead → Prop} {b : BlockIn} {o : BlockOut} (blocked : proposeBlock b = some o)
    (rule : Rule P b.view b.justify (b.hash b.body)) {rec : Recorded} (hrec : o.recorded = some rec) :
    Rule P rec.view rec.justify rec.blockHash := by
  obtain ⟨_, _, hr⟩ := proposeBlock_some blocked
  rw [hrec] at hr
  by_cases has : b.hasRecord = true
  · simp only [has, ite_true, Option.some.injEq] at hr
    subst hr
    exact rule
  · simp [has] at hr

/-- At reservation a high can be overridden only with the exact current
contrary TC and the same pair comparison used by receiving validators. -/
theorem authored_override {i : AuthoredIn} {b : Nat} {tc : TcHead}
    {e : Option Exclusion} (high : tc.high.isSome = true)
    (sent : authoredAttachments i = some (b, some tc, e)) :
    ∃ w, e = some w ∧ i.alternate = some w ∧ permitsFresh tc w = true ∧
      (accept i.view (required (some tc) e) b).expected = none := by
  unfold authoredAttachments at sent
  split at sent
  · contradiction
  split at sent
  · contradiction
  · cases sent
  next body original _ =>
    cases alt : i.alternate with
    | none =>
      simp only [alt] at sent
      split at sent
      · contradiction
      · cases sent
        contradiction
    | some w =>
      by_cases ok : permitsFresh original w = true
      · simp only [alt, Option.filter_some, ok, ite_true, Option.map_some] at sent
        split at sent
        · cases sent
          exact ⟨w, rfl, rfl, ok, rfl⟩
        · cases sent
          contradiction
      · simp only [alt, Option.filter_some, ok] at sent
        split at sent
        · contradiction
        · cases sent
          contradiction

/-- The plain fresh-authoring branch cannot silently ignore a PrepareQC. -/
theorem authored_gate {a : AuthoringIn} {d : AuthoredIn} {j : Option TcHead} {b : Nat}
    {just : Option TcHead} (stored : requestAuthoring a = some j)
    (taken : d.authoring = some j) (sent : onPayloadAuthored d = some (b, just))
    (tc : TcHead) (hh : a.highTc = some tc) (nextView : tc.view.toNat + 1 = a.view.toNat) :
    tc.high = none := by
  rcases requestAuthoring_some stored with ⟨zero, _⟩ | ⟨t, rfl, high, _⟩
  · simp [zero] at nextView
  · rw [hh] at high
    cases high
    cases h : tc.high with
    | none => rfl
    | some _ => simp [onPayloadAuthored, taken, h] at sent

/-! ## Ordinary own proposals -/

/-- The plain calls that reach `send_proposal` without an exclusion, observed as `s`, by
caller (call-site inventory `CompiledOwnProposalProgram.callSites`). `P` is the property of
every TC a source may carry. Hypotheses:

* `body`, `justify`: `propose_block` passes its arguments on (template).
* `frame`: `Core.view` is the same at the decision and in `send_proposal` (MIR frame check
  `CompiledOwnProposalProgram.frame`; the authored path compares the template's origin view
  with `Core.view`).
* `keyed`: bodies are stored under their hash. [rust] `put_body` callers.
* `taken`, `origin`: the justification and origin view `on_payload_authored` reads from
  `fresh_build.authoring` are those `request_authoring` stored (writer inventory
  `stateWriters`: only `request_authoring` sets it, only `on_payload_authored` takes it).
* `gate` says the preceding TC carried no PrepareQC. The plain reservation
  establishes this through `authored_gate`. A build started by `retry_excluded_high`
  can instead use the exclusion branch, covered by `OverrideSent`.
* `rule`: the record's proposal obeys the rule. `recorded_rule` for a record
  `propose_block` wrote; [rust] `SafetyRecord::check_consistency` for a restored one;
  `SafetyRecord::fresh` records none. -/
inductive Sent (P : TcHead → Prop) (s : SendIn) : Prop where
  | propose (p : ProposeIn) (b : BlockIn) (o : BlockOut)
      (decided : propose p = .block b.body b.justify) (blocked : proposeBlock b = some o)
      (body : s.body = o.body) (justify : s.justify = o.justify) (frame : s.view = p.view)
      (keyed : Keyed p.blocks s.hash) (source : ∀ tc, p.highTc = some tc → P tc)
  | repropose (r : ReproposeIn) (b : BlockIn) (o : BlockOut)
      (decided : tryRepropose r = some (b.body, b.justify)) (blocked : proposeBlock b = some o)
      (body : s.body = o.body) (justify : s.justify = o.justify) (frame : s.view = r.view)
      (keyed : Keyed r.blocks s.hash) (source : ∀ tc, r.highTc = some tc → P tc)
  | authored (a : AuthoringIn) (j : Option TcHead) (stored : requestAuthoring a = some j)
      (d : AuthoredIn) (taken : d.authoring = some j) (origin : d.originView = a.view)
      (b : BlockIn) (o : BlockOut) (decided : onPayloadAuthored d = some (b.body, b.justify))
      (blocked : proposeBlock b = some o)
      (body : s.body = o.body) (justify : s.justify = o.justify) (frame : s.view = d.view)
      (gate : ∀ tc, a.highTc = some tc → tc.view.toNat + 1 = a.view.toNat → tc.high = none)
      (source : ∀ tc, a.highTc = some tc → P tc)
  | resend (r : ResendIn) (me : Me) (decided : resendRecorded r = some (me, s.body, s.justify))
      (frame : s.view = r.view) (keyed : Keyed r.blocks s.hash)
      (rule : ∀ rec, r.recorded = some rec → Rule P rec.view rec.justify rec.blockHash)

/-- The justification and block reaching `send_proposal` obey the rule. -/
theorem sent_rule {P : TcHead → Prop} {s : SendIn} (sent : Sent P s) :
    Rule P s.view s.justify (s.hash s.body) := by
  cases sent with
  | propose p b o decided blocked body justify frame keyed source =>
    obtain ⟨ob, oj, _⟩ := proposeBlock_some blocked
    rw [frame, justify, body, oj, ob]
    exact rule_propose decided keyed source
  | repropose r b o decided blocked body justify frame keyed source =>
    obtain ⟨ob, oj, _⟩ := proposeBlock_some blocked
    rw [frame, justify, body, oj, ob]
    exact rule_repropose decided keyed source
  | authored a j stored d taken origin b o decided blocked body justify frame gate source =>
    obtain ⟨ob, oj, _⟩ := proposeBlock_some blocked
    obtain ⟨hauth, horigin, _⟩ := onPayloadAuthored_some decided
    rw [taken, Option.some.injEq] at hauth
    rw [frame, ← horigin, origin, justify, oj, ← hauth]
    exact rule_authored stored gate source _
  | resend r me decided frame keyed rule =>
    rw [frame]
    exact rule_resend decided keyed rule

/-- **The rule for own proposals.** Every `accept_proposal(None, proposal, bh, ad)` call of
the compiled leader path obeys the view-change rule: at view zero the proposal carries no
TC; at view `w + 1` it carries a TC for view `w` with property `P` (for the `propose`,
`try_repropose` and fresh paths, the TC the decision read from `Core.high_tc`), and when
that TC carries a PrepareQC `Q`, `bh = Q.block_hash`. -/
theorem own_rule {P : TcHead → Prop} {s : SendIn} (sent : Sent P s) {v : UInt64} {j : Option TcHead}
    {bh : Nat} (acc : (sendProposal s).accepts = some (v, j, bh)) : Rule P v j bh := by
  obtain ⟨rfl, rfl, rfl, _⟩ := sendProposal_accepts acc
  exact sent_rule sent

/-- The held proposal of an own proposal: `Held.expected = Q.result` and `Held.bh =
Q.block_hash` when the TC carries `Q`. -/
theorem own_held {P : TcHead → Prop} {s : SendIn} (sent : Sent P s) {v : UInt64} {j : Option TcHead}
    {bh : Nat} (acc : (sendProposal s).accepts = some (v, j, bh)) (pos : v ≠ 0) :
    ∃ tc, j = some tc ∧ tc.view.toNat + 1 = v.toNat ∧ P tc ∧
      ∀ q, tc.high = some q → (accept v j bh).bh = q.fields.value.blockHash ∧
        (accept v j bh).expected = some q.fields.value.result := by
  obtain ⟨tc, rfl, hv, hp, bind⟩ := (own_rule sent acc).pos pos
  refine ⟨tc, rfl, hv, hp, fun q hq => ⟨bind q hq, ?_⟩⟩
  have gt : decide (v > 0) = true := by
    simp only [decide_eq_true_eq]
    exact UInt64.pos_iff_ne_zero.mpr pos
  simp [accept, carried, hq, Option.filter, gt, noTcRule]

/-- **View zero.** An own proposal at view zero carries no TC. -/
theorem own_view_zero {P : TcHead → Prop} {s : SendIn} (sent : Sent P s) {j : Option TcHead} {bh : Nat}
    (acc : (sendProposal s).accepts = some (0, j, bh)) : j = none :=
  (own_rule sent acc).zero

/-- At view zero the held proposal expects no result: no TC rule applies, as for a
received proposal (`justify_defect` requires no justification at view zero). -/
theorem accept_zero (j : Option TcHead) (bh : Nat) : (accept 0 j bh).expected = none := by
  simp only [accept, Option.filter]
  cases carried j <;> rfl

/-! ## Every `Sent` constructor holds at once

At view 4 with `Core.high_tc` the TC of view 3. `P` is "the TC is of view 3". -/

namespace Example

open CompiledLearn.Example (qc₃)

/-- The TC of view 3 carrying `qc₃` (block 7, result 8), and one carrying no PrepareQC. -/
def tc : TcHead := ⟨5, 3, true, some qc₃⟩
def tcNoLock : TcHead := ⟨5, 3, true, none⟩

def P (t : TcHead) : Prop := t.view = 3

def me : Me := ⟨0, 0⟩

/-- Block 7's body is `70`; `hash b = b / 10`. -/
def blocks : Nat → Option Nat := fun k => if k = 7 then some 70 else none
def hash : Nat → Nat := fun b => b / 10

theorem keyed : Keyed blocks hash := by
  intro k b h
  by_cases hk : k = 7
  · subst hk
    simp only [blocks, ite_true, Option.some.injEq] at h
    subst h
    rfl
  · simp [blocks, hk] at h

def block : BlockIn := ⟨some me, 70, some tc, hash, 4, true⟩
def out : BlockOut := ⟨me, 70, some tc, some ⟨4, 7, some tc⟩⟩
def send : SendIn := ⟨70, some tc, hash, none, some 0, 4, none⟩

theorem sent_propose : Sent P send :=
  .propose ⟨some me, 4, some tc, blocks⟩ block out rfl rfl rfl rfl rfl keyed
    (fun _ h => by cases h; rfl)

theorem sent_repropose : Sent P send :=
  .repropose ⟨some tc, blocks, 4⟩ block out rfl rfl rfl rfl rfl keyed (fun _ h => by cases h; rfl)

theorem sent_authored : Sent P ⟨40, some tcNoLock, fun x => x, none, some 9, 4, none⟩ :=
  .authored ⟨some me, 4, some tcNoLock⟩ (some tcNoLock) rfl
    ⟨false, some me, true, false, false, some 3, 3, some (some tcNoLock), false, 5, 5, 4, 4,
      false, false, false, true, false, 0, 40, none⟩ rfl rfl
    ⟨some me, 40, some tcNoLock, fun x => x, 4, true⟩
    ⟨me, 40, some tcNoLock, some ⟨4, 40, some tcNoLock⟩⟩ rfl rfl rfl rfl rfl
    (fun _ h _ => by cases h; rfl) (fun _ h => by cases h; rfl)

theorem sent_resend : Sent P send :=
  .resend ⟨some 7, some me, out.recorded, 4, blocks⟩ me rfl rfl keyed
    (fun _ h => recorded_rule (b := block) rfl
      (rule_propose (p := ⟨some me, 4, some tc, blocks⟩) rfl keyed (fun _ h => by cases h; rfl)) h)

/-- The re-proposal is accepted holding block 7 and expecting result 8. -/
theorem accepted : (sendProposal send).accepts = some (4, some tc, 7) ∧
    accept 4 (some tc) 7 = ⟨4, 7, some 8⟩ := ⟨rfl, rfl⟩

end Example

end Sumeragi.CompiledOwnProposal
