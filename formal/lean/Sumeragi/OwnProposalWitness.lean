import Sumeragi.OwnProposalJustified

/-! # Four validators: the leader of view 1 re-proposes the reported lock

Committee `CompiledJustify.Example.C4` (keys 0–3, none faulty, `q = 3`). Every key prepared
`(7, 8)` at view 0, then timed out of view 0 reporting its PrepareQC at view 0, then
prepared `(7, 8)` at view 1 (`H1`).

Key 1 leads view 1. It forms `t0`, the TC of view 0 from keys 0, 1, 2 whose attached
PrepareQC is `q0` at view 0 for `(7, 8)` (`try_form_tc` → `on_verified_tc`; `t0_writes`
starts from `Core::blank`'s `None` and runs `enter_height`'s reset first). `propose` reads
`Core.high_tc = Some(t0)`, finds the body of block 7 in `blocks` and calls
`propose_block(body, Some(t0))`; `send_proposal` signs and calls
`accept_proposal(None, ..)`, holding `(1, 7, expected 8)`. `try_prepare` builds the
candidate `(1, (7, 8))`, and `leader_justified` derives `HonestMemberRules.justified` for
that Prepare event from `OwnProposalJustified.justified_event`. -/
namespace Sumeragi.OwnProposalWitness

open CompiledOwnProposalProgram CompiledOwnProposal OwnProposalJustified
open CompiledJustifyProgram CompiledJustify
open CompiledJustify.Example (C4)
open VotePool (QC)

/-- Prepare `(7, 8)` at view 0, time out of view 0 reporting view 0, prepare `(7, 8)` at
view 1. -/
def H1 : History C4 :=
  ⟨fun _ t => if t = 0 then .prepare 0 ⟨7, 8⟩ else if t = 1 then .timeout 0 (some 0) else .prepare 1 ⟨7, 8⟩⟩

/-- The PrepareQC of view 0 for `(7, 8)` at height 5. -/
def q0 : QC := ⟨⟨.prepare, 1, 0, 5, 0, ⟨7, 8⟩⟩, [0, 1, 2], 0⟩

theorem q0_honest : HonestPrepareQC H1 0 ⟨7, 8⟩ :=
  ⟨⟨fun p => decide (p < 3), by decide⟩, fun _ _ _ => ⟨0, rfl⟩⟩

theorem q0_sound : QcSound H1 q0 := q0_honest

/-- The TC of view 0 from keys 0, 1, 2, each reporting view 0, carrying `q0`. -/
def t0 : Tc := ⟨⟨5, 0, true, some q0⟩, fun p => decide (p < 3), fun _ => some 0⟩

/-- `HonestTimeoutCert` at view 0 for `t0`: the formed-TC hypothesis of the instance. -/
def t0Cert : HonestTimeoutCert H1 0 where
  signers := ⟨fun p => decide (p < 3), by decide⟩
  reported := fun _ => some 0
  high := some (0, ⟨7, 8⟩)
  signed := fun _ _ _ => ⟨1, rfl⟩
  bounded := fun _ _ _ => by decide
  upper := fun _ _ _ => Nat.le_refl _
  attained := ⟨0, ⟨by decide, rfl⟩, rfl, by decide⟩
  checked := fun v x hh => by
    obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hh)
    exact q0_honest

theorem t0_sound : TcSound H1 t0 := ⟨t0Cert, rfl⟩

/-- A QC contract whose verifier accepts nothing. -/
def Q1 : QcContract C4 H1 where
  dom := fun _ => ⟨0, 0, 0⟩
  agg := fun _ _ _ => false
  log := fun _ _ => none
  reached := fun _ _ _ => False
  origin := fun _ => by intro _ _ _ _ seen; exact seen.elim
  recorded := fun _ => by intro _ _ _ _ logged; simp at logged
  packet := fun _ => RouteOrigin.Witness.packetA
  ok := fun _ => false
  packet_qc := fun _ ok => by simp at ok
  verify := fun _ ok => by simp at ok
  seen := fun _ ok => by simp at ok

/-- A TC contract whose verifiers accept nothing (`t0` is formed locally, not verified). -/
def T1 : TcContract C4 H1 Q1 where
  ok := fun _ => false
  okHigh := fun _ => false
  quorum := fun _ any => by simp at any
  bounded := fun _ any => by simp at any
  upper := fun _ any => by simp at any
  attained := fun _ any => by simp at any
  highKind := fun _ _ any => by simp at any
  highHeight := fun _ _ any => by simp at any
  highOk := fun _ _ ok => by simp at ok
  tlog := fun _ _ => none
  timeoutOrigin := fun _ any => by simp at any
  timeoutRecorded := fun _ _ _ _ logged => by simp at logged

/-- Digests of height 5 that never bind a sound and an unsound certificate together and
commit to the height. -/
noncomputable def D1 : Digests H1 := classicalDigests H1 5

/-- `Core::blank` (`None`), `enter_height`'s reset, then `try_form_tc` → `on_verified_tc(t0)`. -/
theorem t0_writes : Writes D1 Q1 T1 none (some t0) :=
  .step (.step (.refl none) (.reset none)) (.verified none t0 (.formTc t0_sound))

theorem highTc_t0 : HighTcSound H1 (some t0) := highTc_sound t0_writes

/-- Key 1 (slot 0 of the local keys). -/
def me : Me := ⟨0, 1⟩

/-- `leader_eligible` at view 1: key 1 leads, timed out of view 0, no proposal recorded. -/
def e1 : EligibleIn := ⟨some me, 1, none, 1, some 0⟩

theorem e1_eligible : leaderEligible e1 = some me := rfl

/-- Bodies under their hashes: block 7's body is `70`. -/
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

/-- `propose` at view 1 with `Core.high_tc = Some(t0)`. -/
def p1 : ProposeIn := ⟨leaderEligible e1, 1, (some t0).map Tc.head, blocks⟩

theorem p1_decides : propose p1 = .block 70 (some t0.head) := rfl

/-- `propose_block(body, Some(t0))`. -/
def b1 : BlockIn := ⟨leaderEligible e1, 70, some t0.head, hash, 1, true⟩

def o1 : BlockOut := ⟨me, 70, some t0.head, some ⟨1, 7, some t0.head⟩⟩

theorem b1_blocks : proposeBlock b1 = some o1 := rfl

/-- `send_proposal(me, body, Some(t0))` signs freshly; nothing is held at view 1 yet. -/
def s1 : SendIn := ⟨70, some t0.head, hash, none, some 0, 1, none⟩

theorem s1_accepts : (sendProposal s1).accepts = some (1, some t0.head, 7) := rfl

theorem s1_sent : Sent (SoundHead H1) s1 :=
  .propose p1 b1 o1 p1_decides b1_blocks rfl rfl rfl keyed (soundHead_of highTc_t0)

/-- The held own proposal expects the reported lock's result. -/
theorem held1 : accept 1 (some t0.head) 7 = ⟨1, 7, some 8⟩ := rfl

/-- `try_prepare` at view 1 after timing out of view 0 and preparing `(7, 8)` at view 0. -/
def pi1 : CompiledSigningProgram.PrepareInput :=
  ⟨1, some 0, some ⟨0, ⟨7, 8⟩⟩, none, some 0, true, false, some (1, 7), fun _ => true, fun _ => some 8,
   certifiedResults (some (accept 1 (some t0.head) 7)) none, fun _ => true, 1, none, 0⟩

theorem pi1_prepares : CompiledSigningProgram.preparePrefix pi1 = some (0, ⟨1, ⟨7, 8⟩⟩) := rfl

/-- **The instance.** Key 1's Prepare of `(7, 8)` at view 1 (`H1.events 1 2`) for its own
re-proposal is justified: an `HonestTimeoutCert` at view 0 binds `(7, 8)`. -/
theorem leader_justified :
    ∃ tc : HonestTimeoutCert H1 0, ∀ u y, tc.high = some (u, y) → (⟨7, 8⟩ : Value) = y :=
  justified_event (D := D1) (Q := Q1) (T := T1) (.own s1_sent s1_accepts) (w := 0) rfl pi1_prepares
    (lock := none) rfl rfl rfl (p := 1) (t := 2) rfl

/-- The same through the own-proposal theorem directly. -/
theorem leader_own_justified :
    ∃ tc : HonestTimeoutCert H1 0, ∀ u y, tc.high = some (u, y) → (⟨7, 8⟩ : Value) = y := by
  obtain ⟨tc, bind⟩ := own_justified s1_sent s1_accepts (w := 0) rfl pi1_prepares (lock := none) rfl rfl
  exact ⟨tc, bind⟩

/-- **View zero.** The leader's view-zero decision schedules a fresh build and carries no TC;
`request_authoring` at view zero stores no TC. -/
theorem view_zero :
    propose ⟨some me, 0, (some t0).map Tc.head, blocks⟩ = .schedule ∧
      requestAuthoring ⟨some me, 0, (some t0).map Tc.head⟩ = some none := ⟨rfl, rfl⟩

/-- `Sent`'s `authored` hypotheses hold together: at view 1 with a `Core.high_tc` of view 0
without PrepareQC the fresh path proposes a new block. -/
def tcNoLock : TcHead := ⟨5, 0, true, none⟩

theorem authored_sent :
    Sent (fun tc => tc = tcNoLock) ⟨40, some tcNoLock, fun x => x, none, some 9, 1, none⟩ :=
  .authored ⟨some me, 1, some tcNoLock⟩ (some tcNoLock) rfl
    ⟨false, some me, true, false, false, some 3, 3, some (some tcNoLock), false, 5, 5, 1, 1,
      false, false, false, true, false, 0, 40⟩ rfl rfl
    ⟨some me, 40, some tcNoLock, fun x => x, 1, true⟩
    ⟨me, 40, some tcNoLock, some ⟨1, 40, some tcNoLock⟩⟩ rfl rfl rfl rfl rfl
    (fun tc h _ => by cases h; rfl) (fun tc h => by cases h; rfl)

/-- `Sent`'s `resend` hypotheses hold together: the record `b1` wrote is re-sent at view 1. -/
theorem resend_sent : Sent (SoundHead H1) s1 :=
  .resend ⟨some 7, some me, o1.recorded, 1, blocks⟩ me rfl rfl keyed
    (fun _ h => recorded_rule b1_blocks (rule_propose p1_decides keyed (soundHead_of highTc_t0)) h)

end Sumeragi.OwnProposalWitness
