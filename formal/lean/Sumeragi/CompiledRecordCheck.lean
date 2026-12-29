import Sumeragi.CompiledRecordCheckProgram
import Sumeragi.CompiledRestore
import Sumeragi.CompiledEnterProgram
import Sumeragi.CompiledVerifier

/-! # What a decoded safety record satisfies

`checkConsistency_ok_iff`: the compiled `SafetyRecord::check_consistency`
(`crates/iroha_sumeragi/src/safety.rs`) returns `Ok` exactly when `Spec` holds: each signature is
present only with its message, the key is well formed, the parent is a CommitQC of the previous
height, the lock is a Prepare QC of the record's height, instance and epoch, so is the QC the
recorded timeout carries and its view is at most the timeout's, the high TC and the proposal's
justification, alternate and exclusion TCs belong to the record's height, instance and epoch.
A positive-view proposal binds the high unless the second TC covers it. An alternate can be
retained before its view reaches the high. `message::check_qc`/`check_tc` and `PublicKey::is_well_formed`
stay the named observations `Checks`: no consumer needs their length bounds.

`decode_ok`: the compiled tail of `SafetyRecord::decode` returns `Ok(record)` only after
`check_consistency(record)` returned `Ok` and both signature checks passed.

`restoreDecode_consistent`: as `CompiledRestore`'s opaque `decode` (record projection
`toRestore`), the compiled `decode` satisfies `DecodeConsistent`: every `Ok` record is the
projection of a record that passed `check_consistency`. `readLoop_consistent` and
`restore_setRestore` carry it through `CompiledRestore.readLoop` and every
`LocalKey.restore` write of `Core::restore`; `takeRestore_slots` carries an invariant of the
`LocalKey.restore` slots through `take_restore` to the record it returns to `enter_height`,
which passes it to `restore_round` (`CompiledRecordCheckProgram.recordCalls` and
`restoreWriters` are the translator's whole-MIR inventory of these calls and writers). -/
namespace Sumeragi.CompiledRecordCheck

/-! ## `check_consistency` -/

variable (chk : Checks)

/-- `SafetyRecord::check_consistency`'s `prepare_qc_here(qc)`. -/
def PrepareHere (r : SafetyRecord) (qc : CompiledVerifierProgram.Qc) : Prop :=
  qc.fields.kind = .prepare ∧ qc.fields.height = r.height ∧ qc.fields.instanceId = r.instanceId ∧
    qc.fields.epoch = r.epoch ∧ qc.fields.epochContext = r.epochContext ∧ chk.qc qc = true

/-- `SafetyRecord::check_consistency`'s `tc_here(tc)`. -/
def TcHere (r : SafetyRecord) (tc : CompiledTcVerifierProgram.TimeoutCert) : Prop :=
  tc.height = r.height ∧ tc.instanceId = r.instanceId ∧ tc.epoch = r.epoch ∧
    tc.epochContext = r.epochContext ∧ chk.tc tc = true

/-- A retained alternate disagrees with the latest high. Its own view
may still be too low to override that high. -/
def Alternate (r : SafetyRecord) (a : CompiledTcVerifierProgram.TimeoutCert) : Prop :=
  TcHere chk r a ∧ ∃ tc, r.highTc = some tc ∧ a.view ≤ tc.view ∧
    ∃ q, tc.highPqc = some q ∧ ∀ b, a.highPqc = some b → b.fields.blockHash ≠ q.fields.blockHash

/-- An exclusion must be usable for this high. Ordinary proposals follow it. -/
def Binds (r : SafetyRecord) (p : RecordedProposal) (tc : CompiledTcVerifierProgram.TimeoutCert) : Prop :=
  match p.exclusion with
  | none => ∀ qc, tc.highPqc = some qc → qc.fields.blockHash = p.blockHash
  | some a => TcHere chk r a ∧ permitsFresh tc a = true ∧
      ∃ qc, tc.highPqc = some qc ∧ qc.fields.blockHash ≠ p.blockHash

def ProposalRule (r : SafetyRecord) (p : RecordedProposal) : Prop :=
  (p.view = 0 ∧ p.justify = none ∧ p.exclusion = none) ∨
    ∃ tc, p.justify = some tc ∧ TcHere chk r tc ∧ tc.view.toNat + 1 = p.view.toNat ∧ Binds chk r p tc

/-- The conjunction `check_consistency` computes, conjunct by conjunct. -/
structure Spec (r : SafetyRecord) : Prop where
  /-- `prepare_signature.is_none() || prepare.is_some()`. -/
  prepareSig : r.prepareSignature.isNone = true ∨ r.prepare.isSome = true
  /-- `proposal_signature.is_none() || proposal.is_some()`. -/
  proposalSig : r.proposalSignature.isNone = true ∨ r.proposal.isSome = true
  /-- `key.is_well_formed()`. -/
  key : chk.keyWellFormed r.key = true
  /-- `parent_commit_qc`: a CommitQC of this instance at `height - 1` that passes `check_qc`. -/
  parent : ∀ qc, r.parentCommitQc = some qc →
    qc.fields.kind = .commit ∧ qc.fields.instanceId = r.instanceId ∧
      qc.fields.height.toNat + 1 = r.height.toNat ∧ chk.qc qc = true
  /-- `lock.is_none_or(prepare_qc_here)`. -/
  lock : ∀ qc, r.lock = some qc → PrepareHere chk r qc
  /-- `high_tc.is_none_or(tc_here)`. -/
  highTc : ∀ tc, r.highTc = some tc → TcHere chk r tc
  alternate : ∀ tc, r.alternateTc = some tc → Alternate chk r tc
  /-- The recorded timeout's carried QC: `prepare_qc_here(qc) && qc.view <= timeout.view`. -/
  timeout : ∀ t, r.timeout = some t → ∀ qc, t.highPqc = some qc →
    PrepareHere chk r qc ∧ qc.fields.view ≤ t.view
  /-- The recorded proposal's justification rule. -/
  proposal : ∀ p, r.proposal = some p → ProposalRule chk r p

theorem all_iff {α : Type} {o : Option α} {f : α → Bool} :
    o.all f = true ↔ ∀ x, o = some x → f x = true := by
  cases o <;> simp [Option.all]

theorem checkedSub_one_none {v : UInt64} : checkedSub v 1 = none ↔ v = 0 := by
  unfold checkedSub
  by_cases h : v < 1
  · simp only [h, if_true, true_iff]
    have : v.toNat < 1 := UInt64.lt_iff_toNat_lt.mp h
    exact UInt64.toNat_inj.mp (by simp; omega)
  · simp only [h, if_false, reduceCtorEq, false_iff]
    intro hv
    exact h (by subst hv; decide)

theorem checkedSub_one_some {v w : UInt64} : checkedSub v 1 = some w ↔ w.toNat + 1 = v.toNat := by
  unfold checkedSub
  by_cases h : v < 1
  · simp only [h, if_true, reduceCtorEq, false_iff]
    have : v.toNat < 1 := UInt64.lt_iff_toNat_lt.mp h
    omega
  · have hle : (1 : UInt64) ≤ v := by
      rw [UInt64.le_iff_toNat_le]; rw [UInt64.lt_iff_toNat_lt] at h; simp at h ⊢; omega
    simp only [h, if_false, Option.some.injEq]
    constructor
    · intro e; subst e
      rw [UInt64.toNat_sub_of_le _ _ hle]
      have : (1 : UInt64).toNat ≤ v.toNat := UInt64.le_iff_toNat_le.mp hle
      simp at this ⊢; omega
    · intro e
      apply UInt64.toNat_inj.mp
      rw [UInt64.toNat_sub_of_le _ _ hle]
      simp; omega

theorem prepareQcHere_iff {r : SafetyRecord} {qc : CompiledVerifierProgram.Qc} :
    prepareQcHere chk r qc = true ↔ PrepareHere chk r qc := by
  simp [prepareQcHere, PrepareHere, CompiledVerifier.epochEq_iff, and_assoc]

theorem tcHere_iff {r : SafetyRecord} {tc : CompiledTcVerifierProgram.TimeoutCert} :
    tcHere chk r tc = true ↔ TcHere chk r tc := by
  simp [tcHere, TcHere, CompiledVerifier.epochEq_iff, and_assoc]

theorem parentOk_iff {r : SafetyRecord} {qc : CompiledVerifierProgram.Qc} :
    parentOk chk r qc = true ↔ qc.fields.kind = .commit ∧ qc.fields.instanceId = r.instanceId ∧
      qc.fields.height.toNat + 1 = r.height.toNat ∧ chk.qc qc = true := by
  simp only [parentOk, Bool.and_eq_true, beq_iff_eq, and_assoc]
  rw [eq_comm (a := some qc.fields.height), checkedSub_one_some]

theorem timeoutOk_iff {r : SafetyRecord} {t : RecordedTimeout} :
    timeoutOk chk r t = true ↔ ∀ qc, t.highPqc = some qc → PrepareHere chk r qc ∧ qc.fields.view ≤ t.view := by
  simp only [timeoutOk, all_iff, timeoutQcOk, Bool.and_eq_true, prepareQcHere_iff, decide_eq_true_eq]

theorem alternateOk_iff {r : SafetyRecord} {tc : CompiledTcVerifierProgram.TimeoutCert} :
    alternateOk chk r tc = true ↔ Alternate chk r tc := by
  simp only [alternateOk, Alternate, Bool.and_eq_true, tcHere_iff, Option.any_eq_true,
    alternateLatest, alternateHigh, all_iff, alternateDifferent, decide_eq_true_eq, bne_iff_ne]

theorem permitsFresh_iff {t w : CompiledTcVerifierProgram.TimeoutCert} :
    permitsFresh t w = true ↔ t.instanceId = w.instanceId ∧ t.epoch = w.epoch ∧
      t.epochContext = w.epochContext ∧ t.height = w.height ∧ w.view ≤ t.view ∧
      ∃ q, t.highPqc = some q ∧ q.fields.view ≤ w.view ∧
        ∀ a, w.highPqc = some a → a.fields.blockHash ≠ q.fields.blockHash := by
  simp only [permitsFresh, Bool.and_eq_true, beq_iff_eq, CompiledVerifier.epochEq_iff,
    decide_eq_true_eq, Option.any_eq_true, all_iff, bne_iff_ne, and_assoc]

theorem proposalOk_iff {r : SafetyRecord} {p : RecordedProposal} :
    proposalOk chk r p = true ↔ ProposalRule chk r p := by
  unfold proposalOk ProposalRule
  cases hj : p.justify <;> cases hs : checkedSub p.view 1
  · simp [checkedSub_one_none.mp hs]
  · have := checkedSub_one_some.mp hs
    have pos : p.view ≠ 0 := by intro eq; simp [eq] at this
    simp [pos]
  · simp [checkedSub_one_none.mp hs]
  · rename_i tc w
    have eq : tc.view = w ↔ tc.view.toNat + 1 = p.view.toNat := by
      rw [← checkedSub_one_some, hs, Option.some.injEq, eq_comm]
    cases ha : p.exclusion <;>
      simp [Binds, ha, tcHere_iff, all_iff, justifyQcOk, exclusionQcOk,
        eq, Option.any_eq_true, and_assoc]

/-- **`check_consistency` returns `Ok` iff the conjunction holds.** -/
theorem checkConsistency_ok_iff {r : SafetyRecord} : checkConsistency chk r = .ok () ↔ Spec chk r := by
  have spec : Spec chk r ↔
      ((r.prepareSignature.isNone = true ∨ r.prepare.isSome = true) ∧
        (r.proposalSignature.isNone = true ∨ r.proposal.isSome = true) ∧ chk.keyWellFormed r.key = true ∧
        (∀ qc, r.parentCommitQc = some qc → qc.fields.kind = .commit ∧ qc.fields.instanceId = r.instanceId ∧
          qc.fields.height.toNat + 1 = r.height.toNat ∧ chk.qc qc = true) ∧
        (∀ qc, r.lock = some qc → PrepareHere chk r qc) ∧
        (∀ tc, r.highTc = some tc → TcHere chk r tc) ∧
        (∀ a, r.alternateTc = some a → Alternate chk r a) ∧
        (∀ t, r.timeout = some t → ∀ qc, t.highPqc = some qc → PrepareHere chk r qc ∧ qc.fields.view ≤ t.view) ∧
        (∀ p, r.proposal = some p → ProposalRule chk r p)) :=
    ⟨fun s => ⟨s.1, s.2, s.3, s.4, s.5, s.6, s.7, s.8, s.9⟩, fun ⟨a, b, c, d, e, f, g, i, j⟩ => ⟨a, b, c, d, e, f, g, i, j⟩⟩
  rw [spec]
  unfold checkConsistency
  split
  · rename_i hc
    simp only [true_iff]
    simp only [Bool.and_eq_true, Bool.or_eq_true, all_iff, parentOk_iff, prepareQcHere_iff, tcHere_iff,
      alternateOk_iff, timeoutOk_iff, proposalOk_iff, and_assoc] at hc
    exact hc
  · rename_i hc
    simp only [reduceCtorEq, false_iff]
    intro h
    apply hc
    simp only [Bool.and_eq_true, Bool.or_eq_true, all_iff, parentOk_iff, prepareQcHere_iff, tcHere_iff,
      alternateOk_iff, timeoutOk_iff, proposalOk_iff, and_assoc]
    exact h

/-- `check_consistency` reports only `Inconsistent`. -/
theorem checkConsistency_error {r : SafetyRecord} {e : RecordError} (h : checkConsistency chk r = .error e) :
    e = .inconsistent := by
  unfold checkConsistency at h
  split at h <;> cases h; rfl

/-! ## `decode` -/

/-- **`decode` returns only records that passed `check_consistency`** and both signature
checks: its `Ok` value is the envelope record its frame read. -/
theorem decode_ok {β : Type} {frame : β → Except RecordError SafetyRecord} {prepareSigOk proposalSigOk : SafetyRecord → Bool}
    {bytes : β} {r : SafetyRecord} (h : decode chk frame prepareSigOk proposalSigOk bytes = .ok r) :
    frame bytes = .ok r ∧ checkConsistency chk r = .ok () ∧ prepareSigOk r = true ∧ proposalSigOk r = true := by
  unfold decode at h
  cases hf : frame bytes with
  | error e => simp [hf] at h
  | ok x =>
    simp only [hf] at h
    cases hc : checkConsistency chk x with
    | error e => simp [hc] at h
    | ok u =>
      simp only [hc] at h
      cases hp : prepareSigOk x <;> cases hq : proposalSigOk x <;> simp [hp, hq] at h
      subst h
      exact ⟨rfl, hc, hp, hq⟩

theorem decode_spec {β : Type} {frame : β → Except RecordError SafetyRecord} {prepareSigOk proposalSigOk : SafetyRecord → Bool}
    {bytes : β} {r : SafetyRecord} (h : decode chk frame prepareSigOk proposalSigOk bytes = .ok r) : Spec chk r :=
  (checkConsistency_ok_iff chk).mp (decode_ok chk h).2.1

/-- Exact Prepare preimage for either stored vote. The original signature
is checked under the record key. Cryptographic verification stays external. -/
def prepareBytes (r : SafetyRecord) (v : RecordedVote) : List UInt8 :=
  VotePreimage.encode ⟨.prepare, r.instanceId, r.epoch, r.epochContext, r.height,
    v.view, v.blockHash, v.result⟩

/-- Instantiate the compiled decoder's Prepare observation with the source
rule in `DriverPrepare.prepareRules`. An unsigned reservation still orders
earlier evidence. A record without a reservation cannot carry either signature. -/
def prepareSignatures (verify : Nat → List UInt8 → Nat → Bool) (r : SafetyRecord) : Bool :=
  (r.firstPrepare.all fun (first, signature) =>
    r.prepare.any fun last =>
      decide (first.view < last.view) && verify r.key (prepareBytes r first) signature) &&
  (r.prepareSignature.all fun signature =>
    r.prepare.any fun last => verify r.key (prepareBytes r last) signature)

/-- With this observation, successful decode authenticates both original
messages independently and orders the earlier vote before the reservation. -/
theorem decodedPrepares {β : Type} {frame : β → Except RecordError SafetyRecord}
    {verify : Nat → List UInt8 → Nat → Bool} {proposalSigOk : SafetyRecord → Bool}
    {bytes : β} {r : SafetyRecord}
    (h : decode chk frame (prepareSignatures verify) proposalSigOk bytes = .ok r) :
    (∀ first sig, r.firstPrepare = some (first, sig) →
      ∃ last, r.prepare = some last ∧ first.view < last.view ∧
        verify r.key (prepareBytes r first) sig = true) ∧
    (∀ sig, r.prepareSignature = some sig →
      ∃ last, r.prepare = some last ∧ verify r.key (prepareBytes r last) sig = true) := by
  have checked := (decode_ok chk h).2.2.1
  unfold prepareSignatures at checked
  obtain ⟨earlier, latest⟩ := Bool.and_eq_true_iff.mp checked
  constructor
  · intro first sig retained
    cases reserved : r.prepare <;> simp [retained, reserved] at earlier ⊢
    exact earlier
  · intro sig retained
    cases reserved : r.prepare <;> simp [retained, reserved] at latest ⊢
    exact latest

/-! ## As `CompiledRestore`'s `decode` -/

/-- `Hash32` as the `CompiledRestore`/`VotePool` identity. -/
def hashNat (h : VotePreimage.Hash32) : Nat := VoteAuthentication.byteIdentity h.toList

/-- `EpochId` as the identity `VoteAuthentication.project` uses. -/
def epochNat (e : UInt64) (c : VotePreimage.Hash32) : Nat :=
  VoteAuthentication.byteIdentity (VotePreimage.be64 e ++ c.toList)

def kindOf : VotePool.Kind → CompiledRestore.VoteKind
  | .prepare => .prepare
  | .commit => .commit

/-- A record QC as `CompiledRestore` reads it. -/
def projQc (q : CompiledVerifierProgram.Qc) : CompiledRestore.Qc :=
  ⟨kindOf q.fields.kind, q.fields.height, q.fields.view, hashNat q.fields.blockHash, hashNat q.fields.result⟩

/-- A record TC as `CompiledRestore` reads it. -/
def projTc (t : CompiledTcVerifierProgram.TimeoutCert) : CompiledRestore.Tc := ⟨t.height, t.view⟩

/-- A whole record as `CompiledRestore` reads it; the signing payload is the record itself. -/
def toRestore (x : SafetyRecord) : CompiledRestore.Record SafetyRecord where
  instanceId := hashNat x.instanceId
  epoch := epochNat x.epoch x.epochContext
  key := x.key
  height := x.height
  parentCommitQc := x.parentCommitQc.map projQc
  proposal := x.proposal.map fun p => ⟨p.view, p.justify.map projTc, p.exclusion.map projTc⟩
  timeout := x.timeout.map fun t => ⟨t.view, t.highPqc.map projQc⟩
  lock := x.lock.map projQc
  highTc := x.highTc.map projTc
  alternateTc := x.alternateTc.map projTc
  signing := x

/-- The `RecordError` code `CompiledRestore.RecordError.decode` carries. -/
def errorCode : RecordError → Nat
  | .encode => 0 | .tooShort => 1 | .tooLarge => 2 | .checksum => 3 | .decode => 4
  | .wrongProtocol => 5 | .inconsistent => 6 | .wrongInstance => 7 | .wrongKey => 8

/-- The compiled `decode` as `CompiledRestore`'s `decode` parameter. -/
def restoreDecode (frame : Nat → Except RecordError SafetyRecord) (prepareSigOk proposalSigOk : SafetyRecord → Bool)
    (bytes : Nat) : Except CompiledRestore.RecordError (CompiledRestore.Record SafetyRecord) :=
  match decode chk frame prepareSigOk proposalSigOk bytes with
  | .ok x => .ok (toRestore x)
  | .error e => .error (.decode (errorCode e))

/-- A `CompiledRestore` record that is the projection of a record that passed
`check_consistency`. -/
def Consistent (x : CompiledRestore.Record SafetyRecord) : Prop :=
  x = toRestore x.signing ∧ checkConsistency chk x.signing = .ok ()

/-- **The predicate on `CompiledRestore`'s `decode`**: its `Ok` results are consistent. -/
def DecodeConsistent (dec : Nat → Except CompiledRestore.RecordError (CompiledRestore.Record SafetyRecord)) : Prop :=
  ∀ bytes x, dec bytes = .ok x → Consistent chk x

theorem Consistent.spec {x : CompiledRestore.Record SafetyRecord} (h : Consistent chk x) : Spec chk x.signing :=
  (checkConsistency_ok_iff chk).mp h.2

/-- **The compiled `decode` satisfies `DecodeConsistent`.** -/
theorem restoreDecode_consistent (frame : Nat → Except RecordError SafetyRecord)
    (prepareSigOk proposalSigOk : SafetyRecord → Bool) :
    DecodeConsistent chk (restoreDecode chk frame prepareSigOk proposalSigOk) := by
  intro bytes x h
  unfold restoreDecode at h
  cases hd : decode chk frame prepareSigOk proposalSigOk bytes with
  | error e => simp [hd] at h
  | ok y =>
    simp only [hd, Except.ok.injEq] at h
    subst h
    exact ⟨rfl, (decode_ok chk hd).2.1⟩

/-- `read_record` returns only `decode`'s records, of this instance and key. -/
theorem readRecord_consistent {dec : Nat → Except CompiledRestore.RecordError (CompiledRestore.Record SafetyRecord)}
    (hd : DecodeConsistent chk dec) {instanceId key : Nat} {s : CompiledRestore.RecordState}
    {x : CompiledRestore.Record SafetyRecord}
    (h : CompiledRestore.readRecord dec instanceId key s = .ok (some x)) :
    Consistent chk x ∧ x.instanceId = instanceId ∧ x.key = key := by
  unfold CompiledRestore.readRecord at h
  cases s with
  | absent => simp at h
  | present bytes =>
    simp only at h
    cases hb : dec bytes with
    | error e => simp [hb] at h
    | ok v =>
      simp only [hb] at h
      by_cases hi : (v.instanceId != instanceId) = true
      · simp [hi] at h
      · by_cases hk : (v.key != key) = true
        · simp [hi, hk] at h
        · simp only [hi, hk, Bool.false_eq_true, ite_false, Except.ok.injEq, Option.some.injEq] at h
          subst h
          exact ⟨hd _ _ hb, by simpa using hi, by simpa using hk⟩

/-- **`readLoop`'s output**: every record `Core::restore`'s scan read is consistent. -/
theorem readLoop_consistent {dec : Nat → Except CompiledRestore.RecordError (CompiledRestore.Record SafetyRecord)}
    (hd : DecodeConsistent chk dec) {core : CompiledRestore.CoreView SafetyRecord} {keys : List Nat}
    {states : List CompiledRestore.RecordState} {rs : List (Option (CompiledRestore.Record SafetyRecord))}
    (h : CompiledRestore.readLoop core dec keys states [] = .ok rs) :
    ∀ o ∈ rs, ∀ x, o = some x → Consistent chk x ∧ x.instanceId = core.instanceId := by
  obtain ⟨ys, rfl, hl, hg⟩ := CompiledRestore.readLoop_ok core dec keys states [] rs h
  intro o mo x hx
  obtain ⟨i, hi, rfl⟩ := List.mem_iff_getElem.mp mo
  have h1 : i < keys.length := by omega
  have h2 : i < states.length := by omega
  have read := hg i h1 h2 hi
  rw [hx] at read
  obtain ⟨c, inst, -⟩ := readRecord_consistent chk hd read
  exact ⟨c, inst⟩

theorem record_classify {σ : Type} {r : Option (CompiledRestore.Record σ)} {t : UInt64}
    {x : CompiledRestore.Record σ} (h : CompiledRestore.record (CompiledRestore.classify r t) = some x) :
    r = some x := by
  cases r with
  | none => simp [CompiledRestore.classify, CompiledRestore.record] at h
  | some y =>
    simp only [CompiledRestore.classify] at h
    split at h
    · simp [CompiledRestore.record] at h
    · split at h <;> simp_all [CompiledRestore.record]

/-- **Every `LocalKey.restore` value `Core::restore` writes is consistent**: a `setRestore`
operation of the compiled `restore` with the compiled `decode` carries a record that passed
`check_consistency`. -/
theorem restore_setRestore {dec : Nat → Except CompiledRestore.RecordError (CompiledRestore.Record SafetyRecord)}
    (hd : DecodeConsistent chk dec) {core : CompiledRestore.CoreView SafetyRecord} {keys : List Nat}
    {states : List CompiledRestore.RecordState}
    {recommit : CompiledRestore.Cfg → UInt64 → CompiledRestore.Record SafetyRecord → Except CompiledRestore.HaltReason CompiledRestore.Qc}
    {install : CompiledRestore.Qc → UInt64 × Option CompiledRestore.HaltReason} {i : Nat}
    {x : CompiledRestore.Record SafetyRecord}
    (h : CompiledRestore.Op.setRestore i (some x) ∈ CompiledRestore.restore core dec keys states recommit install) :
    Consistent chk x ∧ x.instanceId = core.instanceId := by
  rcases CompiledRestore.restore_cases core dec keys states recommit install with ⟨e, -⟩ | ⟨rs, hr, cases⟩
  · rw [e] at h; simp at h
  · rcases cases with ⟨r, e⟩ | ⟨qc, e, -⟩ | ⟨pre, t, e, hpre⟩
    · rw [e] at h; simp at h
    · rw [e] at h; simp at h
    · rw [e] at h
      have notPre : CompiledRestore.Op.setRestore i (some x) ∉ pre := by
        rcases hpre with ⟨rfl, -⟩ | ⟨qc, rfl, -⟩ <;> simp
      simp only [List.mem_append, List.mem_map, List.mem_singleton] at h
      rcases h with ((hp | hp) | ⟨f, -, hf⟩) | hp
      · exact absurd hp notPre
      · obtain ⟨j, r, -, hj, hk⟩ := CompiledRestore.planOps_slot t rs 0 _ hp
        simp only [CompiledRestore.keyOps, List.mem_cons, reduceCtorEq, false_or,
          CompiledRestore.Op.setRestore.injEq, List.not_mem_nil, or_false] at hk
        have hr' : r = some x := record_classify hk.2.symm
        subst hr'
        exact readLoop_consistent chk hd hr _ (List.mem_of_getElem? hj) x rfl
      · cases hf
      · cases hp

/-! ## `take_restore` -/

/-- **`take_restore` keeps a slot invariant and returns a slot's record.** If every
`LocalKey.restore` slot holds a record satisfying `P`, so does every slot after
`take_restore`, and the record it returns satisfies `P` and is of the entered height. The
slot writers are `restoreWriters`: `local_keys` (`None`), `Core::restore` (`setRestore` of
`restore_setRestore`'s records) and `take_restore`; `enter_height` passes the returned record
to `restore_round` (`recordCalls`). -/
theorem takeRestore_slots (P : CompiledEnter.Record → Prop) {keys : List CompiledEnter.Key}
    {me : Option CompiledEnter.Me} {awaiting : Bool} {height : UInt64} {matchesTip : CompiledEnter.Record → Bool}
    (inv : ∀ k ∈ keys, ∀ r, k.restore = some r → P r) :
    (∀ k ∈ (CompiledEnter.takeRestore keys me awaiting height matchesTip).1, ∀ r, k.restore = some r → P r) ∧
      ∀ r, (CompiledEnter.takeRestore keys me awaiting height matchesTip).2.2 = some r → P r ∧ r.height = height := by
  have pruned : ∀ k ∈ CompiledEnter.pruneKeys keys height, ∀ r, k.restore = some r → P r := by
    intro k mk r hr
    simp only [CompiledEnter.pruneKeys, List.mem_map] at mk
    obtain ⟨k₀, m₀, rfl⟩ := mk
    split at hr
    · simp at hr
    · exact inv k₀ m₀ r hr
  unfold CompiledEnter.takeRestore
  simp only
  split
  · split
    · exact ⟨pruned, by simp⟩
    · split
      · exact ⟨pruned, by simp⟩
      · rename_i m _ k hk
        split
        · exact ⟨pruned, by simp⟩
        · rename_i r hr
          have mk : k ∈ CompiledEnter.pruneKeys keys height := List.mem_of_getElem? hk
          obtain ⟨held, eq⟩ : k.restore = some r ∧ (r.height == height) = true := by
            simpa [Option.filter_eq_some_iff] using hr
          refine ⟨?_, ?_⟩
          · intro k' mk' r' hr'
            rcases List.mem_or_eq_of_mem_set mk' with m' | rfl
            · exact pruned k' m' r' hr'
            · simp at hr'
          · intro r' hr'
            simp only [Option.some.injEq] at hr'
            subst hr'
            exact ⟨pruned k mk r held, by simpa using eq⟩
  · exact ⟨pruned, by simp⟩

end Sumeragi.CompiledRecordCheck
