import Sumeragi.CompiledRecordCheck
import Sumeragi.CompiledTimeoutPool
import Sumeragi.OwnProposalGate

/-! # The premises a restored safety record discharges

Each theorem here takes a record `x` that the compiled `SafetyRecord::decode` returned
(`decoded`, so `x` passed the compiled `check_consistency`: `CompiledRecordCheck.decode_spec`)
and on which the compiled `record_matches_tip` returned `true` (`tip`, on the projection
`CompiledRecordCheck.toRestore x` that `CompiledRestore` reads), and gives a premise of an
existing theorem:

* `recordCarried`: `CompiledTimeoutPool.RecordCarried` for the record's timeout, and
  `restoredStep`, a `PoolStep.restored` built from it;
* `resendRule` and `resendRecorded_rule`: the resend `rule` of
  `OwnProposalGate.SentDerived.resend` with `P = OwnProposalJustified.SoundHead H`;
* `restoredHighTcStored` and `restoredHighTcWrite`: the restore case of
  `OwnProposalJustified.highTc_sound`;
* `restoredLockShape`, `restoredLockObservations` and `restoredLockSound`: the kind and height
  facts `RestartSigning.restoredLockHonest` takes as observations, and its conclusion.

The shape (kind, height, instance, epoch, views, the justification rule) is
`check_consistency`'s. Soundness comes from the compiled verifiers that
`record_round_certificates_verify` runs (restart.rs:435): `carriedVerified` and
`justifyVerified` add the two certificates `RestartSigning.restoredLockVerified` and
`CompiledIntakeCache.restoredHighTcVerified` do not cover. `QcBridge` and `TcBridge` are the
per-certificate observations that `CoreView.verifyQc`/`verifyTc` on the record's certificate is
the compiled `verify_qc`/`verify_tc` of that certificate. -/
namespace Sumeragi.RestoredRecordRules

open CompiledRecordCheck
open CompiledVerifier (toQC)

/-! ## What `record_matches_tip` verified -/

section Tip

variable {σ : Type} {core : CompiledRestore.CoreView σ} {r : CompiledRestore.Record σ}

theorem tip_height (tip : CompiledRestore.matchesTip core r = true) : r.height = core.height := by
  unfold CompiledRestore.matchesTip at tip
  by_cases h : (r.height != core.height) = true
  · simp [h] at tip
  · simpa using h

theorem tip_roundVerify (tip : CompiledRestore.matchesTip core r = true) : CompiledRestore.roundVerify core r = true := by
  cases hrv : CompiledRestore.roundVerify core r
  · simp [CompiledRestore.matchesTip, hrv] at tip
  · rfl

/-- The QC the record's timeout carries passed the compiled `verify_qc` in
`record_round_certificates_verify`, under the configuration of its height, which covers it. -/
theorem carriedVerified (tip : CompiledRestore.matchesTip core r = true) {t : CompiledRestore.RecordedTimeout}
    (held : r.timeout = some t) {q : CompiledRestore.Qc} (carried : t.highPqc = some q) :
    ∃ cfg, core.config q.height = some cfg ∧ cfg.contains q.height = true ∧ core.verifyQc cfg q = true := by
  have hv := tip_roundVerify tip
  unfold CompiledRestore.roundVerify at hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨h4, -⟩ := RestartSigning.ite_false_true hv
  have := List.all_eq_true.mp h4 q (by simp [held, carried])
  revert this
  cases hc : core.config q.height with
  | none => simp
  | some cfg =>
    intro h
    obtain ⟨contains, ok⟩ := RestartSigning.ite_false_true h
    exact ⟨cfg, rfl, contains, ok⟩

/-- The recorded proposal's justification passed the compiled `verify_tc` in
`record_round_certificates_verify`, under the configuration of its height, which covers it. -/
theorem justifyVerified (tip : CompiledRestore.matchesTip core r = true) {p : CompiledRestore.RecordedProposal}
    (held : r.proposal = some p) {j : CompiledRestore.Tc} (justify : p.justify = some j) :
    ∃ cfg, core.config j.height = some cfg ∧ cfg.contains j.height = true ∧ core.verifyTc cfg j = true := by
  have hv := tip_roundVerify tip
  unfold CompiledRestore.roundVerify at hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  have := List.all_eq_true.mp hv j (by simp [held, justify])
  revert this
  cases hc : core.config j.height with
  | none => simp
  | some cfg =>
    intro h
    obtain ⟨contains, ok⟩ := RestartSigning.ite_false_true h
    exact ⟨cfg, rfl, contains, ok⟩

/-- The record's high TC passed the compiled `verify_tc` (as
`CompiledIntakeCache.restoredHighTcVerified`, restated here without that module's imports). -/
theorem highTcVerified (tip : CompiledRestore.matchesTip core r = true) {t : CompiledRestore.Tc}
    (held : r.highTc = some t) :
    ∃ cfg, core.config t.height = some cfg ∧ cfg.contains t.height = true ∧ core.verifyTc cfg t = true := by
  have hv := tip_roundVerify tip
  unfold CompiledRestore.roundVerify at hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  have := List.all_eq_true.mp hv t (by simp [held])
  revert this
  cases hc : core.config t.height with
  | none => simp
  | some cfg =>
    intro h
    obtain ⟨contains, ok⟩ := RestartSigning.ite_false_true h
    exact ⟨cfg, rfl, contains, ok⟩

end Tip

/-! ## The verifier observations -/

variable {C : Committee} {H : History C}

/-- **[obs]** `CoreView.verifyQc` on this record QC's projection, at the configuration of its
height, is the compiled `verify_qc` of the QC under the setting's verifier of that height, and
its aggregate call is reached: both are `Core::verifier(cfg).verify_qc(qc).is_ok()` in
`record_round_certificates_verify` on the same `&Core`. -/
def QcBridge (S : VerifierContracts.QcSetting C H) (core : CompiledRestore.CoreView SafetyRecord)
    (qc : CompiledVerifierProgram.Qc) : Prop :=
  ∀ cfg, core.config qc.fields.height = some cfg → core.verifyQc cfg (projQc qc) = true →
    CompiledVerifierProgram.verifyQc (S.ctx qc.fields.height) S.agg qc = .ok () ∧
      VerifierContracts.Seen S.reached (S.ctx qc.fields.height) qc

/-- **[obs]** `CoreView.verifyTc` on this record TC's projection is the compiled
`verify_tc` (`verify_tc_inner(tc, true)`) of the TC under the setting's verifier of its height,
and its aggregate calls are reached. -/
def TcBridge (S : VerifierContracts.QcSetting C H) (T : VerifierContracts.TcSetting C H S)
    (core : CompiledRestore.CoreView SafetyRecord) (tc : CompiledTcVerifierProgram.TimeoutCert) : Prop :=
  ∀ cfg, core.config tc.height = some cfg → core.verifyTc cfg (projTc tc) = true →
    CompiledTcVerifierProgram.verifyTcInner (S.ctx tc.height) S.agg T.multi T.tmo tc true = .ok () ∧
      VerifierContracts.SeenTc S.reached T.treached T.tmo (S.ctx tc.height) tc true

theorem qcAccepted {S : VerifierContracts.QcSetting C H} {core : CompiledRestore.CoreView SafetyRecord}
    {qc : CompiledVerifierProgram.Qc} (bridge : QcBridge S core qc)
    (verified : ∃ cfg, core.config qc.fields.height = some cfg ∧ cfg.contains qc.fields.height = true ∧
      core.verifyQc cfg (projQc qc) = true) :
    (VerifierContracts.qcContract S).ok (toQC qc) = true := by
  obtain ⟨cfg, hc, -, ok⟩ := verified
  obtain ⟨run, seen⟩ := bridge cfg hc ok
  exact (VerifierContracts.qcContract_ok S (toQC qc)).mpr ⟨qc, rfl, run, seen⟩

theorem qcSound {S : VerifierContracts.QcSetting C H} {core : CompiledRestore.CoreView SafetyRecord}
    {qc : CompiledVerifierProgram.Qc} (bridge : QcBridge S core qc)
    (verified : ∃ cfg, core.config qc.fields.height = some cfg ∧ cfg.contains qc.fields.height = true ∧
      core.verifyQc cfg (projQc qc) = true) :
    CompiledJustify.QcSound H (toQC qc) :=
  (VerifierContracts.qcContract S).sound (qcAccepted bridge verified)

/-- The head `CompiledJustify` gives a record TC (`denote`'s head). -/
def tcHead (tc : CompiledTcVerifierProgram.TimeoutCert) : CompiledJustifyProgram.TcHead :=
  ⟨tc.height, tc.view, true, tc.highPqc.map toQC⟩

theorem tcAccepted {S : VerifierContracts.QcSetting C H} {T : VerifierContracts.TcSetting C H S}
    {core : CompiledRestore.CoreView SafetyRecord} {tc : CompiledTcVerifierProgram.TimeoutCert}
    (bridge : TcBridge S T core tc)
    (verified : ∃ cfg, core.config tc.height = some cfg ∧ cfg.contains tc.height = true ∧
      core.verifyTc cfg (projTc tc) = true)
    (height : tc.height = T.height) :
    VerifierContracts.TcAccepts S T true (CompiledTcVerifier.denote C.members tc true) := by
  obtain ⟨cfg, hc, -, ok⟩ := verified
  obtain ⟨run, seen⟩ := bridge cfg hc ok
  rw [height] at run seen
  have distinct : tc.entries.Pairwise (fun a b => a.signer ≠ b.signer) := by
    obtain ⟨-, -, -, -, g, l, sc, -⟩ := CompiledTcVerifier.verifyTcInner_ok run
    exact (CompiledTcVerifier.scan_ok sc).2.1.imp (fun h => Nat.ne_of_lt h)
  exact ⟨tc, height, CompiledTcVerifier.denote_denotes C.unique distinct true, run, seen⟩

theorem tcSound {S : VerifierContracts.QcSetting C H} {T : VerifierContracts.TcSetting C H S}
    {core : CompiledRestore.CoreView SafetyRecord} {tc : CompiledTcVerifierProgram.TimeoutCert}
    (bridge : TcBridge S T core tc)
    (verified : ∃ cfg, core.config tc.height = some cfg ∧ cfg.contains tc.height = true ∧
      core.verifyTc cfg (projTc tc) = true)
    (height : tc.height = T.height) :
    CompiledJustify.TcSound H (CompiledTcVerifier.denote C.members tc true) :=
  VerifierContracts.tc_sound S T (tcAccepted bridge verified height)

/-! ## The consumers -/

section Consumers

variable {chk : Checks} {frame : Nat → Except RecordError SafetyRecord}
  {prepareSigOk proposalSigOk : SafetyRecord → Bool} {bytes : Nat} {x : SafetyRecord}
  {core : CompiledRestore.CoreView SafetyRecord}

/-- **Replaces `PoolStep.restored.recorded`.** The timeout of a decoded record that matches
the tip carries a sound Prepare QC at a view not above its own. -/
theorem recordCarried (decoded : decode chk frame prepareSigOk proposalSigOk bytes = .ok x)
    (tip : CompiledRestore.matchesTip core (toRestore x) = true) {S : VerifierContracts.QcSetting C H}
    {t : RecordedTimeout} (held : x.timeout = some t)
    (bridge : ∀ qc, t.highPqc = some qc → QcBridge S core qc) :
    CompiledTimeoutPool.RecordCarried H (t.view, t.highPqc) := by
  intro qc carried
  simp only at carried
  obtain ⟨here, le⟩ := (decode_spec chk decoded).timeout t held qc carried
  refine ⟨here.1, le, qcSound (bridge qc carried) ?_⟩
  exact carriedVerified tip (t := ⟨t.view, t.highPqc.map projQc⟩) (by simp [toRestore, held])
    (q := projQc qc) (by simp [carried])

/-- The carried QC is at the record's height, which is `Core.height`. -/
theorem carriedHeight (decoded : decode chk frame prepareSigOk proposalSigOk bytes = .ok x)
    (tip : CompiledRestore.matchesTip core (toRestore x) = true) {t : RecordedTimeout} (held : x.timeout = some t)
    {qc : CompiledVerifierProgram.Qc} (carried : t.highPqc = some qc) :
    qc.fields.height = x.height ∧ x.height = core.height :=
  ⟨((decode_spec chk decoded).timeout t held qc carried).1.2.1, tip_height tip⟩

/-- **`PoolStep.restored` from a decoded record.** `restore_round` inserted the timeout `tv`
it rebuilt from the record's `RecordedTimeout` `t`. `recorded` is discharged by
`recordCarried`. Left: `asPooled` and `durable` as in `PoolStep.restored`; `built` [rust]: the
rebuilt vote's height is `Core.height` (`build_timeout` reads it:
`CompiledSigning.buildTimeout_emitted`, `CompiledRestoreView.rebuilt_some`); `setting` [obs]:
`Core.height` is the setting's height (as `PoolStep.received.core`). Together they replace
`height`; `check_consistency` itself says nothing about the rebuilt vote's height. -/
theorem restoredStep (decoded : decode chk frame prepareSigOk proposalSigOk bytes = .ok x)
    (tip : CompiledRestore.matchesTip core (toRestore x) = true)
    {S : VerifierContracts.QcSetting C H} {T : VerifierContracts.TcSetting C H S} {D : CompiledJustify.Digests H}
    {verify : CompiledFormTcProgram.Verify} {vreached : Nat → List UInt8 → Nat → Prop} {me : Nat}
    (pool : CompiledTimeoutPoolProgram.Pool) (tv : CompiledFormTcProgram.TimeoutVote) {t : RecordedTimeout}
    (held : x.timeout = some t) (bridge : ∀ qc, t.highPqc = some qc → QcBridge S core qc)
    (asPooled : tv.view = t.view ∧ tv.highPqc = t.highPqc ∧ tv.signer = me)
    (built : tv.height = core.height) (setting : core.height = T.height)
    (durable : CompiledTimeoutPool.RestoredDurable C H tv) :
    CompiledTimeoutPool.PoolStep S T D verify vreached me pool (CompiledTimeoutPoolProgram.timeoutInsert pool tv) :=
  .restored pool tv (t.view, t.highPqc) asPooled (built.trans setting) durable
    (recordCarried decoded tip held bridge)

/-- The `Recorded` that `resend_recorded_proposal` reads for a record proposal. -/
def recordedOf (p : RecordedProposal) : CompiledOwnProposalProgram.Recorded :=
  ⟨p.view, hashNat p.blockHash, p.justify.map tcHead⟩

/-- **Replaces `SentDerived.resend.rule` for a restored proposal.** The proposal of a decoded
record that matches the tip obeys the leader's rule with sound TC heads: no TC at view zero; at
view `v` a TC of `v - 1` that `verify_tc` accepted and whose PrepareQC, if any, names the
proposed block. `setting` [obs]: `Core.height` is the TC setting's height. -/
theorem resendRule (decoded : decode chk frame prepareSigOk proposalSigOk bytes = .ok x)
    (tip : CompiledRestore.matchesTip core (toRestore x) = true)
    {S : VerifierContracts.QcSetting C H} {T : VerifierContracts.TcSetting C H S}
    {p : RecordedProposal} (held : x.proposal = some p)
    (bridge : ∀ tc, p.justify = some tc → TcBridge S T core tc) (setting : core.height = T.height) :
    CompiledOwnProposal.Rule (OwnProposalJustified.SoundHead H) (recordedOf p).view (recordedOf p).justify
      (recordedOf p).blockHash := by
  rcases (decode_spec chk decoded).proposal p held with ⟨zero, none⟩ | ⟨tc, justify, here, view, high⟩
  · exact Or.inl ⟨zero, by simp [recordedOf, none]⟩
  · refine Or.inr ⟨tcHead tc, by simp [recordedOf, justify], view, ?_, ?_⟩
    · have verified := justifyVerified tip (p := ⟨p.view, p.justify.map projTc⟩) (by simp [toRestore, held])
        (j := projTc tc) (by simp [justify])
      have height : tc.height = T.height := here.1.trans ((tip_height tip).trans setting)
      exact ⟨_, rfl, tcSound (bridge tc justify) verified height⟩
    · intro q hq
      simp only [tcHead, Option.map_eq_some_iff] at hq
      obtain ⟨qc, carried, rfl⟩ := hq
      simp [recordedOf, toQC, VoteAuthentication.project, hashNat, high qc carried]

/-- **`SentDerived.resend.rule`** when `ResendIn.recorded` is the restored record's proposal.
`link` [obs]: `resend_recorded_proposal` reads `Core.safety`'s proposal, which
`restore_round` set to this record and no writer changed since (`Core.safety` writers:
`select_keys`, `restore_round`, `try_prepare`, `propose_block`, `send_proposal`,
`sign_timeout`, `record_vote`, `persist`; a proposal written by `send_proposal` is covered by
`own_rule` instead). -/
theorem resendRecorded_rule (decoded : decode chk frame prepareSigOk proposalSigOk bytes = .ok x)
    (tip : CompiledRestore.matchesTip core (toRestore x) = true)
    {S : VerifierContracts.QcSetting C H} {T : VerifierContracts.TcSetting C H S}
    (r : CompiledOwnProposalProgram.ResendIn) (link : r.recorded = x.proposal.map recordedOf)
    (bridge : ∀ p, x.proposal = some p → ∀ tc, p.justify = some tc → TcBridge S T core tc)
    (setting : core.height = T.height) :
    ∀ rec, r.recorded = some rec → CompiledOwnProposal.Rule (OwnProposalJustified.SoundHead H) rec.view rec.justify
      rec.blockHash := by
  intro rec hrec
  rw [link, Option.map_eq_some_iff] at hrec
  obtain ⟨p, held, rfl⟩ := hrec
  exact resendRule decoded tip held (bridge p held) setting

/-- **The restore case of `highTc_sound`**: the high TC `restore_round` installs is
`Stored.restore`, `verify_tc` having accepted it. `setting` [obs] as in `resendRule`. -/
theorem restoredHighTcStored (decoded : decode chk frame prepareSigOk proposalSigOk bytes = .ok x)
    (tip : CompiledRestore.matchesTip core (toRestore x) = true)
    {S : VerifierContracts.QcSetting C H} {T : VerifierContracts.TcSetting C H S} {D : CompiledJustify.Digests H}
    {tc : CompiledTcVerifierProgram.TimeoutCert} (held : x.highTc = some tc) (bridge : TcBridge S T core tc)
    (setting : core.height = T.height) :
    OwnProposalJustified.Stored D (VerifierContracts.qcContract S) (VerifierContracts.tcContract S T)
      (CompiledTcVerifier.denote C.members tc true) := by
  have verified := highTcVerified tip (t := projTc tc) (by simp [toRestore, held])
  have height : tc.height = T.height := ((decode_spec chk decoded).highTc tc held).1.trans ((tip_height tip).trans setting)
  exact .restore (@decide_eq_true _ (Classical.propDecidable _) (tcAccepted bridge verified height))

/-- `restore_round`'s `high_tc.clone_from(&record.high_tc)` as a `Write`. -/
theorem restoredHighTcWrite (decoded : decode chk frame prepareSigOk proposalSigOk bytes = .ok x)
    (tip : CompiledRestore.matchesTip core (toRestore x) = true)
    {S : VerifierContracts.QcSetting C H} {T : VerifierContracts.TcSetting C H S} {D : CompiledJustify.Digests H}
    (bridge : ∀ tc, x.highTc = some tc → TcBridge S T core tc) (setting : core.height = T.height)
    (old : Option CompiledJustify.Tc) :
    OwnProposalJustified.Write D (VerifierContracts.qcContract S) (VerifierContracts.tcContract S T) old
      (x.highTc.map (CompiledTcVerifier.denote C.members · true)) := by
  refine .restore old _ ?_
  intro t ht
  rw [Option.map_eq_some_iff] at ht
  obtain ⟨tc, held, rfl⟩ := ht
  exact restoredHighTcStored decoded tip held (bridge tc held) setting

/-- **The lock's shape**: a Prepare QC of the record's (= `Core.height`'s) height, instance and
epoch. -/
theorem restoredLockShape (decoded : decode chk frame prepareSigOk proposalSigOk bytes = .ok x)
    (tip : CompiledRestore.matchesTip core (toRestore x) = true) {qc : CompiledVerifierProgram.Qc}
    (held : x.lock = some qc) :
    qc.fields.kind = .prepare ∧ qc.fields.height = core.height ∧ qc.fields.instanceId = x.instanceId ∧
      qc.fields.epoch = x.epoch ∧ qc.fields.epochContext = x.epochContext := by
  obtain ⟨kind, height, inst, epoch, ctx, -⟩ := (decode_spec chk decoded).lock qc held
  exact ⟨kind, height.trans (tip_height tip), inst, epoch, ctx⟩

/-- **The observations `RestartSigning.restoredLockHonest` takes**, for the packet of the
record lock and the verifier domain of its height: `height` and `kind`. -/
theorem restoredLockObservations (decoded : decode chk frame prepareSigOk proposalSigOk bytes = .ok x)
    (tip : CompiledRestore.matchesTip core (toRestore x) = true) (S : VerifierContracts.QcSetting C H)
    {qc : CompiledVerifierProgram.Qc} (held : x.lock = some qc) :
    (CompiledVerifier.packetOf C qc 0).qc.fields.height =
        (CompiledVerifier.domain (S.ctx qc.fields.height) qc.fields.height).height ∧
      VotePoolAgreement.event (CompiledVerifier.packetOf C qc 0).qc.fields =
        .prepare qc.fields.view.toNat (VoteAuthentication.project qc.fields).value := by
  have kind := (restoredLockShape decoded tip held).1
  refine ⟨rfl, ?_⟩
  simp [CompiledVerifier.packetOf_qc, toQC, VotePoolAgreement.event, VoteAuthentication.project, kind]

/-- **`restoredLockHonest`'s conclusion from the compiled verifier**: the restored lock is an
`HonestPrepareQC`, with the per-certificate `QcBridge` in place of `verdict`, `height` and
`kind`. -/
theorem restoredLockSound (decoded : decode chk frame prepareSigOk proposalSigOk bytes = .ok x)
    (tip : CompiledRestore.matchesTip core (toRestore x) = true) {S : VerifierContracts.QcSetting C H}
    {qc : CompiledVerifierProgram.Qc} (held : x.lock = some qc) (bridge : QcBridge S core qc) :
    HonestPrepareQC H qc.fields.view.toNat (VoteAuthentication.project qc.fields).value := by
  have sound := qcSound bridge (RestartSigning.restoredLockVerified (q := projQc qc) tip (by simp [toRestore, held]))
  have kind := (restoredLockShape decoded tip held).1
  unfold CompiledJustify.QcSound at sound
  simpa [toQC, VotePoolAgreement.event, VoteAuthentication.project, kind] using sound

end Consumers

end Sumeragi.RestoredRecordRules
