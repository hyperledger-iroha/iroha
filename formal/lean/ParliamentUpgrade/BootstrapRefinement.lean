import ParliamentUpgrade.BootstrapRustSource

/-! The production bootstrap authority reader refines the retained-certificate model.
The abstract certificate identity denotes the outcome of successful canonical encoding.
A local refusal is propagated, and a malformed candidate cannot supply authority. -/

-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn activated(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(crate) fn certified_runtime_proposer(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(crate) fn purpose_authority(
-- Rust: crates/iroha_core/src/smartcontracts/isi/parliament_anonymous/runtime_upgrade.rs::impl Execute for CreateAnonymousRuntimeUpgradeAttemptV1

namespace ParliamentUpgrade.BootstrapRust
open Iroha Iroha.Isi Iroha.Isi.Runtime.ChangeSets

def modelState (h : Host) (s : State) : State :=
  {s with
    taira := match decision h s.chain s.network with
      | .ok (some .owner) => true
      | _ => false
    operator := match decision h s.chain s.network with
      | .ok (some (.operator account)) => some account
      | _ => none
    globalScope := h.global.toOption == some true
    receipts := fun k => if k = .parliamentBootstrap then (inputPlan h).toOption.join else s.receipts k}

def modelCrypto (h : Host) (crypto : Crypto) : Crypto :=
  {crypto with
    operatorRule := h.operatorRule
    certified := fun k cert =>
      if k = .parliamentBootstrap then (verify h cert).isOk else crypto.certified k cert}

/-- The reader's decision is the one the model takes from its deployment projection. -/
private theorem decided_iff {h s c cert} : decides (modelCrypto h c) (modelState h s) cert = true ↔
    ∃ d, decision h s.chain s.network = .ok (some d) ∧ names h cert d = true := by
  simp only [decides, modelCrypto, modelState]
  cases read : decision h s.chain s.network with
  | error e => by_cases rule : cert.authorization = h.operatorRule <;> simp [rule]
  | ok o =>
    cases o with
    | none => by_cases rule : cert.authorization = h.operatorRule <;> simp [rule]
    | some d =>
      cases d with
      | owner => by_cases rule : cert.authorization = h.operatorRule <;> simp [names, rule]
      | operator account =>
        by_cases rule : cert.authorization = h.operatorRule
        · simpa [names, rule] using eq_comm
        · simp [names, rule]

/-- A schedule admitted by `may_schedule` has the deployment and the sender the model requires. -/
theorem may_schedule_iff {h s c cert sender} : maySchedule h s cert sender = .ok true ↔
    deploys (modelCrypto h c) .parliamentBootstrap sender cert (modelState h s) = true := by
  simp only [deploys, if_true, decides, modelCrypto, modelState, maySchedule]
  cases read : decision h s.chain s.network with
  | error e => by_cases rule : cert.authorization = h.operatorRule <;> simp [rule, bind, Except.bind]
  | ok o =>
    cases o with
    | none =>
      by_cases rule : cert.authorization = h.operatorRule <;>
        simp [rule, bind, Except.bind, pure, Except.pure]
    | some d =>
      cases d <;> by_cases rule : cert.authorization = h.operatorRule <;>
        simp [names, rule, bind, Except.bind, pure, Except.pure] <;> grind

private theorem retained_some {h cert} : retained h = .ok (some cert) ↔
    inputPlan h = .ok (some cert) ∧ verify h cert = .ok () := by
  cases input : inputPlan h with
  | error e => simp [retained, input, bind, Except.bind]
  | ok o =>
    cases o with
    | none => simp [retained, input, bind, Except.bind, pure, Except.pure]
    | some c =>
      cases checked : verify h c with
      | error e => simp [retained, input, checked, bind, Except.bind]; rintro rfl; simp [checked]
      | ok u => cases u; simp [retained, input, checked, bind, Except.bind, pure, Except.pure]; rintro rfl; exact checked

private theorem scoped_some {h s cert} : scopedPlan h s = .ok (some cert) ↔
    (∃ d, decision h s.chain s.network = .ok (some d) ∧ names h cert d = true) ∧
    inputPlan h = .ok (some cert) ∧
    verify h cert = .ok () ∧ cert.chain = s.chain ∧ cert.network = s.network ∧ h.global = .ok true := by
  rw [← and_assoc (a := inputPlan h = .ok (some cert)), ← retained_some]
  cases decided : decision h s.chain s.network with
  | error e => simp [scopedPlan, decided, bind, Except.bind]
  | ok o => cases o with
  | none => simp [scopedPlan, decided, bind, Except.bind, pure, Except.pure]
  | some d =>
  simp only [scopedPlan, decided, bind, Except.bind, pure, Except.pure, Except.ok.injEq,
    Option.some.injEq, exists_eq_left']
  cases held : retained h with
  | error e => cases e <;> simp [verified]
  | ok o =>
    cases o with
    | none => simp [verified]
    | some c =>
      cases scope : h.global with
      | error e =>
        by_cases ch : c.chain = s.chain <;> by_cases net : c.network = s.network <;>
          simp [verified, ch, net] <;> grind
      | ok v =>
        cases v <;> by_cases ch : c.chain = s.chain <;> by_cases net : c.network = s.network <;>
          simp [verified, ch, net] <;> grind

private theorem erased_input (h : Host) (c : Certificate) :
    (inputPlan h).toOption.join = some c ↔ inputPlan h = .ok (some c) := by
  cases inputPlan h <;> simp [Except.toOption]

private theorem erased_scope (h : Host) : h.global.toOption = some true ↔ h.global = .ok true := by
  cases h.global <;> simp [Except.toOption]

private theorem erased_verify (h : Host) (c : Certificate) : (verify h c).isOk = true ↔ verify h c = .ok () := by
  cases verify h c <;> simp [Except.isOk, Except.toBool]

private theorem model_active {h s c cert} :
    activeBootstrap (modelCrypto h c) (modelState h s) = some cert ↔
    scopedPlan h s = .ok (some cert) ∧ cert.changeSet.effective ≤ s.height ∧
    (s.records cert.changeSet.id).any (matchesRow · cert) = true := by
  rw [active_bootstrap_iff, scoped_some, decided_iff]
  generalize (∃ d, decision h s.chain s.network = .ok (some d) ∧ names h cert d = true) = decided
  simp only [modelState, modelCrypto, if_pos, beq_iff_eq, erased_input, erased_scope, erased_verify]
  cases row : s.records cert.changeSet.id <;> simp [matchesRow, and_assoc]
  constructor
  · rintro ⟨frame, decided, scope, verify, ch, net, due, change, notice, width, status⟩
    exact ⟨decided, frame, verify, ch, net, scope, due, status, change, notice, width⟩
  · rintro ⟨decided, frame, verify, ch, net, scope, due, status, change, notice, width⟩
    exact ⟨frame, decided, scope, verify, ch, net, due, change, notice, width, status⟩

/-- Exact authority correspondence. Encoding the change-set ID is the extra observation
between the model's total identity and a successful production read. -/
theorem activated_refines {h s c cert} :
    activated h s = .ok (some cert) ↔ activeBootstrap (modelCrypto h c) (modelState h s) = some cert ∧
      h.changeIdentity cert.changeSet = .ok () := by
  rw [model_active]
  cases saved : scopedPlan h s with
  | error e => simp [activated, saved, bind, Except.bind]
  | ok o =>
    cases o with
    | none => simp [activated, saved, bind, Except.bind, pure, Except.pure]
    | some p =>
      by_cases same : p = cert
      · subst p
        cases identity : h.changeIdentity cert.changeSet with
        | error e =>
          cases e <;> by_cases due : cert.changeSet.effective ≤ s.height <;>
            simp [activated, saved, verified, identity, due, show (cert.changeSet.effective > s.height) ↔
              ¬cert.changeSet.effective ≤ s.height by omega, bind, Except.bind, pure, Except.pure]
        | ok u =>
          cases u
          cases row : (s.records cert.changeSet.id).any (matchesRow · cert) <;>
            by_cases due : cert.changeSet.effective ≤ s.height <;>
            simp [activated, saved, verified, identity, row, due, show (cert.changeSet.effective > s.height) ↔
              ¬cert.changeSet.effective ≤ s.height by omega, bind, Except.bind, pure, Except.pure]
      · cases identity : h.changeIdentity p.changeSet with
        | error e =>
          cases e <;> by_cases late : p.changeSet.effective > s.height <;>
            simp [activated, saved, same, late, verified, identity, bind, Except.bind, pure, Except.pure]
        | ok u =>
          cases u
          cases row : (s.records p.changeSet.id).any (matchesRow · p) <;>
            by_cases late : p.changeSet.effective > s.height <;>
            simp [activated, saved, same, late, verified, identity, row, bind, Except.bind, pure, Except.pure]

theorem proposer_refines {h s a} (c : Crypto) : proposer h s a = .ok true ↔
    ∃ cert, activeBootstrap (modelCrypto h c) (modelState h s) = some cert ∧
      h.changeIdentity cert.changeSet = .ok () ∧ cert.runtimeProposer = a := by
  simp only [← and_assoc (a := activeBootstrap _ _ = _), ← activated_refines]
  cases run : activated h s with
  | error e => simp [proposer, run, bind, Except.bind]
  | ok opt => cases opt <;> simp [proposer, run, bind, Except.bind, pure, Except.pure]

theorem authority_refines {h s auth plan} (c : Crypto) : authority h s = .ok (some (auth, plan)) ↔
    ∃ cert, activeBootstrap (modelCrypto h c) (modelState h s) = some cert ∧
      h.changeIdentity cert.changeSet = .ok () ∧ h.planIdentity cert = .ok () ∧
      cert.authorization = auth ∧ cert.plan = plan := by
  simp only [← and_assoc (a := activeBootstrap _ _ = _), ← activated_refines]
  cases run : activated h s with
  | error e => simp [authority, run, bind, Except.bind]
  | ok opt =>
    cases opt with
    | none => simp [authority, run, bind, Except.bind, pure, Except.pure]
    | some cert =>
      cases r : h.planIdentity cert with
      | error e => cases e <;> simp [authority, run, r, verified, bind, Except.bind, pure, Except.pure]
      | ok u => cases u; simp [authority, run, r, verified, bind, Except.bind, pure, Except.pure]

/-- Successful direct-source consumption and global-root admission precede permission
checking. A grant bypasses reading the bootstrap authority, including a local read refusal. -/
theorem creator_refines {h s g a required direct global} (c : Crypto) :
    creatorGate h s g a required direct global = .ok true ↔
      direct = .ok () ∧ global = .ok () ∧ (holds g a required = true ∨
      ∃ cert, activeBootstrap (modelCrypto h c) (modelState h s) = some cert ∧
        h.changeIdentity cert.changeSet = .ok () ∧ cert.runtimeProposer = a) := by
  rw [← proposer_refines]
  cases direct <;> cases global <;> cases h : holds g a required <;>
    simp [creatorGate, h, bind, Except.bind, pure, Except.pure]

/-- All four signatures refer to the same canonical signing bytes. -/
theorem verify_iff (h : Host) (cert : Certificate) : verify h cert = .ok () ↔
    h.frameSize cert = .ok () ∧ ∃ bytes, h.signingBytes cert = .ok bytes ∧
      ∀ i, h.signedAt cert i bytes = true := by
  cases size : h.frameSize cert with
  | error e => simp [verify, size, bind, Except.bind]
  | ok u =>
    cases u
    cases signing : h.signingBytes cert with
    | error e => simp [verify, size, signing, bind, Except.bind]
    | ok bytes =>
      have allSlots : (List.ofFn fun i : Fin 4 => h.signedAt cert i bytes).all id = true ↔
          ∀ i, h.signedAt cert i bytes = true := by
        simp only [List.all_eq_true, List.mem_ofFn, id_eq, forall_exists_index]
        constructor
        · intro check i
          exact check _ i rfl
        · rintro all a i rfl
          exact all i
      have verifiedSlots : verify h cert = .ok () ↔
          (List.ofFn fun i : Fin 4 => h.signedAt cert i bytes).all id = true := by
        simp only [verify, size, signing, bind, Except.bind]
        split
        · exact iff_of_true rfl (by assumption)
        · exact iff_of_false (by intro bad; cases bad) (by assumption)
      rw [verifiedSlots, allSlots]
      simp

/-- A local plan-ID writer refusal while preparing G3 supplies no execution verdict.
The same activated record still names a proposer without this extra encoding. -/
theorem purpose_id_refusal {h s cert} (active : activated h s = .ok (some cert))
    (unavailable : h.planIdentity cert = .error .unavailable) :
    authority h s = .error .unavailable ∧ proposer h s cert.runtimeProposer = .ok true := by
  simp [authority, proposer, active, unavailable, verified, bind, Except.bind, pure, Except.pure]

end ParliamentUpgrade.BootstrapRust
