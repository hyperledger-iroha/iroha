import Sumeragi.RestoredRecordRules

/-! # Records on which the compiled `check_consistency` decides

`record4_ok`: a four-validator record at height 5 with a lock (a Prepare QC of view 1 signed by
validators 0, 1, 2), a recorded timeout of view 2 carrying that lock, a high TC of view 1 and
a recorded proposal of view 2 justified by that TC, passes the compiled `check_consistency`
for every `Checks` that accepts its key and certificates (`record4_ok_all`: the checks that
accept everything), and the compiled `decode` returns it.

`finding2_inconsistent`: the record of `reports/pooled.md` finding 2 (lock `Q`, a PrepareQC of
`(h, view 3)`, and `timeout = RecordedTimeout { view: 2, high_pqc: Some(Q) }`) is
`Inconsistent` under every `Checks`, so the compiled `decode` rejects it before
`record_matches_tip` or `restore_round` see it. -/
namespace Sumeragi.RestoredRecordRulesWitness

open CompiledRecordCheck

def zero32 : VotePreimage.Hash32 := Vector.replicate 32 0
def block32 : VotePreimage.Hash32 := Vector.replicate 32 1
def result32 : VotePreimage.Hash32 := Vector.replicate 32 2

/-- A QC of the four-validator committee signed by validators 0, 1, 2 (bitmap `0b0111`). -/
def qcAt (kind : VotePool.Kind) (height view : UInt64) : CompiledVerifierProgram.Qc :=
  ⟨⟨kind, zero32, 1, zero32, height, view, block32, result32⟩, [7], 0⟩

/-- The lock: a Prepare QC of `(5, view 1)`. -/
def lock4 : CompiledVerifierProgram.Qc := qcAt .prepare 5 1

/-- The parent: a CommitQC of height 4. -/
def parent4 : CompiledVerifierProgram.Qc := qcAt .commit 4 0

/-- A TC of `(5, view 1)` from validators 0, 1, 2, all reporting the lock's view. -/
def tc4 : CompiledTcVerifierProgram.TimeoutCert :=
  ⟨zero32, 1, zero32, 5, 1, [⟨0, some 1⟩, ⟨1, some 1⟩, ⟨2, some 1⟩], 0, some lock4⟩

def record4 : SafetyRecord where
  instanceId := zero32
  epoch := 1
  epochContext := zero32
  key := 0
  height := 5
  parentCommitQc := some parent4
  proposal := some ⟨2, block32, some tc4, none⟩
  proposalSignature := some 11
  prepare := none
  prepareSignature := none
  timeout := some ⟨2, some lock4⟩
  lock := some lock4
  highTc := some tc4
  alternateTc := none
  firstPrepare := none

/-- **The four-validator record is consistent** under any checks that accept its key and its
three certificates. -/
theorem record4_ok (chk : Checks) (key : chk.keyWellFormed 0 = true) (lock : chk.qc lock4 = true)
    (parent : chk.qc parent4 = true) (tc : chk.tc tc4 = true) :
    checkConsistency chk record4 = .ok () := by
  have here : PrepareHere chk record4 lock4 := ⟨rfl, rfl, rfl, rfl, rfl, lock⟩
  have tcHere : TcHere chk record4 tc4 := ⟨rfl, rfl, rfl, rfl, tc⟩
  refine (checkConsistency_ok_iff chk).mpr ⟨?_, ?_, key, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · exact Or.inl rfl
  · exact Or.inr rfl
  · intro qc h
    cases h
    exact ⟨rfl, rfl, by decide, parent⟩
  · intro qc h
    cases h
    exact here
  · intro t h
    cases h
    exact tcHere
  · intro _ h; cases h
  · intro t h qc hq
    cases h
    cases hq
    exact ⟨here, by decide⟩
  · intro p h
    cases h
    refine Or.inr ⟨tc4, rfl, tcHere, by decide, ?_⟩
    intro qc hq
    cases hq
    rfl

/-- The checks that accept every key and certificate. -/
def chkAll : Checks := ⟨fun _ => true, fun _ => true, fun _ => true⟩

theorem record4_ok_all : checkConsistency chkAll record4 = .ok () :=
  record4_ok chkAll rfl rfl rfl rfl

/-- Two quorums can agree on the reports of their common signers 0 and 1
while only the first sees signer 2's prepare. -/
def mixed4 : CompiledTcVerifierProgram.TimeoutCert :=
  { tc4 with entries := [⟨0, none⟩, ⟨1, none⟩, ⟨2, some 1⟩] }

def empty4 : CompiledTcVerifierProgram.TimeoutCert :=
  { tc4 with entries := [⟨0, none⟩, ⟨1, none⟩, ⟨3, none⟩], highPqc := none }

/-- The structural checker accepts a fresh proposal with a covering exclusion.
The round verifier must still validate both certificates. -/
def excluded4 : SafetyRecord :=
  { record4 with
    highTc := some mixed4
    alternateTc := some empty4
    proposal := some ⟨2, zero32, some mixed4, some empty4⟩ }

theorem excluded4_ok : checkConsistency chkAll excluded4 = .ok () := by rfl

theorem excluded4_independent :
    checkConsistency chkAll { excluded4 with alternateTc := none } = .ok () := by rfl

theorem sameHigh_rejected :
    checkConsistency chkAll { excluded4 with alternateTc := some mixed4 } = .error .inconsistent := by rfl

/-- A retained alternate may be older than the high QC. Using it as the proposal's
exclusion in that case is rejected even though its record slot is legal. -/
theorem oldExclusion_rejected :
    let old := { empty4 with view := 0 }
    checkConsistency chkAll { record4 with alternateTc := some old } = .ok () ∧
    checkConsistency chkAll { excluded4 with
      alternateTc := some old
      proposal := some ⟨2, zero32, some mixed4, some old⟩ } = .error .inconsistent := by
  exact ⟨rfl, rfl⟩

/-- The compiled `decode` returns the record when its frame reads it and both signatures
verify. -/
theorem record4_decodes :
    decode chkAll (fun _ : Nat => .ok record4) (fun _ => true) (fun _ => true) 0 = .ok record4 := by
  simp [decode, record4_ok_all]

/-- `Q`, a PrepareQC of `(5, view 3)`. -/
def q3 : CompiledVerifierProgram.Qc := qcAt .prepare 5 3

/-- The record of pooled's finding 2: lock `Q` and a recorded timeout of view 2 carrying `Q`. -/
def finding2 : SafetyRecord where
  instanceId := zero32
  epoch := 1
  epochContext := zero32
  key := 0
  height := 5
  parentCommitQc := some parent4
  proposal := none
  proposalSignature := none
  prepare := none
  prepareSignature := none
  timeout := some ⟨2, some q3⟩
  lock := some q3
  highTc := none
  alternateTc := none
  firstPrepare := none

/-- **Finding 2's record is `Inconsistent`** under every `Checks`: `check_consistency`
requires `qc.view <= timeout.view` of the carried QC, and `3 > 2`. -/
theorem finding2_inconsistent (chk : Checks) : checkConsistency chk finding2 = .error .inconsistent := by
  cases h : checkConsistency chk finding2 with
  | error e => rw [checkConsistency_error chk h]
  | ok u =>
    cases u
    have view := ((checkConsistency_ok_iff chk).mp h).timeout _ rfl q3 rfl
    exact absurd view.2 (by decide)

/-- So the compiled `decode` rejects it, whatever its frame and signature checks. -/
theorem finding2_rejected (chk : Checks) (frame : Nat → Except RecordError SafetyRecord)
    (prepareSigOk proposalSigOk : SafetyRecord → Bool) (bytes : Nat) (read : frame bytes = .ok finding2) :
    decode chk frame prepareSigOk proposalSigOk bytes = .error .inconsistent := by
  simp [decode, read, finding2_inconsistent]

end Sumeragi.RestoredRecordRulesWitness
