import FastpqPlatformCoherence

/-! Map the three borrowed input slices and the entire normalized
caller stack before key validation. The stack starts with arbitrary
bytes, including the constructor result and wrapper destinations. -/
namespace Fastpq.Security.CallerInput
open IteratorMapping (Process Completion)
open WideStack (Stack get)
open NoritoProof (Bytes)
open PlatformSlices (normalized)
open PlatformProcess (bytes)
open SignatureExit (outer)
set_option maxRecDepth 16384
set_option maxHeartbeats 320000
noncomputable section

def External (p : Nat) : Prop :=
  (4160 ≤ p ∧ p < 4192) ∨ (8192 ≤ p ∧ p < 8256) ∨ (12288 ≤ p ∧ p < 12320)

instance (p : Nat) : Decidable (External p) := by
  unfold External
  infer_instance

/-- The wrapper owns the 288 bytes immediately above the inner stack. -/
def buffers (s : Stack) (prior : Process) (sig key msg : Bytes) : Process := fun p =>
  if External p then some ⟨ChallengeInputs.place s sig key msg p,3,none⟩
  else if 65248 ≤ p ∧ p < 65536 then some ⟨s p,3,none⟩
  else prior p

def initial (s : Stack) (prior : Process) (rest : Completion) (sig key msg : Bytes) : Process :=
  ImportFrames.place normalized s (PlatformLink.install (buffers s prior sig key msg) 0) rest 16384

structure Loaded (m : Process) (sig key msg : Bytes) : Prop where
  args : KeyMachine.Before outer (bytes m) sig key msg
  resident : PlatformCoherence.Resident normalized 16384 0 m (bytes m)
  stack : ∀ p, 62688 ≤ p ∧ p < 65536 → m p = some ⟨bytes m p,3,none⟩
  external : ∀ p, External p → m p = some ⟨bytes m p,3,none⟩

theorem valid : ImportLoader.Valid 16384 0 :=
  ⟨by unfold ScalarLink.Valid; decide,by decide,by decide,by decide⟩

theorem separate : ImportDispatch.Separate 16384 0 :=
  Or.inl (by change _ ≤ 0+0x18045f000; decide)

theorem space : ImportFrames.Space normalized 16384 :=
  ⟨by change 2560 ≤ 65248; decide,Or.inl (by change 65248 ≤ 16384+0x100000000; decide)⟩

private theorem apart : ImportFrames.Apart normalized 0 :=
  Or.inl (by change 65248 ≤ 0x18045f000; decide)

private theorem lower (s : Stack) (prior : Process) (rest : Completion)
    (sig key msg : Bytes) {p : Nat} (h : p < 62688 ∨ 65248 ≤ p ∧ p < 65536) :
    initial s prior rest sig key msg p = buffers s prior sig key msg p := by
  apply PlatformResident.outside s _ rest valid
  · change p < 65248-2560 ∨ 65248 ≤ p
    omega
  · left
    change p < 16384+0x100000000
    omega
  · left
    change p < 0+0x1855e7000
    omega

theorem externalBytes (s : Stack) (prior : Process) (rest : Completion)
    (sig key msg : Bytes) {p : Nat} (h : External p) :
    initial s prior rest sig key msg p = some ⟨ChallengeInputs.place s sig key msg p,3,none⟩ := by
  rw [lower _ _ _ _ _ _ (by unfold External at h; omega)]
  simp only [buffers,h,↓reduceIte]

/-- Neither the input placement nor image loading fills in key results. -/
theorem stackBytes (s : Stack) (prior : Process) (rest : Completion)
    (sig key msg : Bytes) {p : Nat} (h : 62688 ≤ p ∧ p < 65536) :
    initial s prior rest sig key msg p = some ⟨s p,3,none⟩ := by
  by_cases below : p < 65248
  · exact ImportFrames.stackByte s _ rest valid.exec space ⟨h.1,below⟩
  rw [lower _ _ _ _ _ _ (by omega)]
  have away : ¬ External p := by unfold External; omega
  simp only [buffers,away,show 65248 ≤ p by omega,h.2,and_self,↓reduceIte]

private theorem supplied {m : Process} {s : Stack} {sig key msg : Bytes}
    (n : sig.length = 64) (k : key.length = 32) (w : msg.length = 32)
    (h : ∀ p, External p → m p = some ⟨ChallengeInputs.place s sig key msg p,3,none⟩) :
    KeyMachine.Before outer (bytes m) sig key msg := by
  have same (p len : Nat) (cover : ∀ i, i < len → External (p+i)) :
      get (bytes m) p len = get (ChallengeInputs.place s sig key msg) p len := by
    unfold WideStack.get
    apply List.map_congr_left
    intro i hi
    exact PlatformProcess.bytes_at (h _ (cover i (List.mem_range.mp hi)))
  have original := SignatureExit.layout s sig key msg n k w
  refine ⟨original.depth,original.keyLength,original.sigLength,original.msgLength,
    original.keyOutside,original.sigOutside,original.msgOutside,?_,?_,?_⟩
  · exact (same 8192 64 (by unfold External; omega)).trans original.signature
  · exact (same 12288 32 (by unfold External; omega)).trans original.message
  · exact (same 4160 32 (by unfold External; omega)).trans original.keyBytes

private theorem projected {m : Process} {p : Nat} {v : UInt8} (h : m p = some ⟨v,3,none⟩) :
    m p = some ⟨bytes m p,3,none⟩ := by
  rw [PlatformProcess.bytes_at h]
  exact h

theorem loaded (s : Stack) (prior : Process) (rest : Completion) (sig key msg : Bytes)
    (n : sig.length = 64) (k : key.length = 32) (w : msg.length = 32) :
    Loaded (initial s prior rest sig key msg) sig key msg := by
  have ext := fun p h => externalBytes s prior rest sig key msg (p := p) h
  have frame := fun p h => stackBytes s prior rest sig key msg (p := p) h
  refine ⟨supplied n k w ext,
    ⟨ImportFrames.executable _ s _ rest valid.exec,PlatformKeep.placed s _ rest valid separate apart,
      ?_,ImportFrames.ready s _ rest valid.exec space⟩,
    fun p h => projected (frame p h), fun p h => projected (ext p h)⟩
  intro p live
  rcases live with stack | arg
  · change 64384 ≤ p ∧ p < 64384+512 at stack
    exact projected (frame p (by omega))
  · change (8192 ≤ p ∧ p < 8192+32) ∨ (65440 ≤ p ∧ p < 65440+32) ∨
      (12288 ≤ p ∧ p < 12288+32) at arg
    rcases arg with sigArg | keyArg | msgArg
    · exact projected (ext p (by unfold External; omega))
    · exact projected (frame p (by omega))
    · exact projected (ext p (by unfold External; omega))

end
end Fastpq.Security.CallerInput
