import FastpqGuardAttempt

/-! Entry to the strict test and return to the validator. Coordinates
0 through 895 cover the preimage frame, the strict locals and the
six saved pairs. The validator receives the resulting stack on every exit. -/
namespace Fastpq.Security.GuardKeys
open WideStack (Stack)
open NoritoProof (Bytes)
open GuardSave (Bank active)
open GuardKeyFrame (localize save restore reload)
set_option maxRecDepth 24576
set_option maxHeartbeats 300000

def slideOf (r : Bank) := (r 30).toNat - GuardSave.resume 0

theorem slide_active (r : Bank) (sp slide : Nat) (aligned : (sp+400)%16 = 0)
    (room : sp+400 < 2^64) (v : ScalarLink.Valid slide) :
    slideOf (active r sp slide) = slide := by
  rw [slideOf,GuardKeyFrame.live_pc _ _ _ aligned room v]
  unfold GuardSave.resume
  omega

def result (s : Stack) (sp : Nat) (r : Bank) (key : Bytes) (h : key.length = 32) :=
  let t := save (localize sp s) r
  (GuardAttempt.run t (sp-896) (slideOf r) key h).getD (t,false)

theorem computed (s : Stack) (sp : Nat) (r : Bank) (key : Bytes) (h : key.length = 32) :
    (result s sp r key h).2 = GuardStrict.run key h ∧
    ∀ i, 800 ≤ i → (result s sp r key h).1 i = save (localize sp s) r i := by
  obtain ⟨m,eq,safe⟩ := GuardAttempt.executed (save (localize sp s) r) (sp-896) (slideOf r) key h
  simp only [result,eq,Option.getD_some]
  exact And.intro True.intro safe

def invoke (s : Stack) (sp : Nat) (r : Bank) (key : Bytes) (h : key.length = 32) :=
  let t := result s sp r key h
  (restore t.1,t.2)

def test (s : Stack) (sp : Nat) (r : Bank) (key : Bytes) :=
  if h : key.length = 32 then (invoke s sp r key h).2 else false

theorem returned (s : Stack) (sp : Nat) (r : Bank) (key : Bytes) (h : key.length = 32) :
    invoke s sp r key h = (GuardKeyFrame.pairs r,GuardStrict.run key h) := by
  have eq := computed s sp r key h
  exact Prod.ext (GuardKeyFrame.returned _ _ _ eq.2) eq.1

theorem agrees (s : Stack) (sp : Nat) (r : Bank) (key : Bytes) :
    test s sp r key = GuardStrict.test key := by
  unfold test GuardStrict.test
  split
  · rw [returned]
  · rfl

/-- Return the local bytes to their original absolute addresses. -/
def writeBack (s : Stack) (sp : Nat) (t : Stack) : Stack := fun i =>
  if sp-896 ≤ i ∧ i < sp then t (i-(sp-896)) else s i

theorem local_byte (s t : Stack) (sp i : Nat) (lo : 896 ≤ sp) (hi : i < 896) :
    localize sp (writeBack s sp t) i = t i := by
  unfold localize writeBack
  split
  · rw [Nat.add_sub_cancel_left]
  · omega

theorem outside (s t : Stack) (sp i : Nat) (away : i < sp-896 ∨ sp ≤ i) :
    writeBack s sp t i = s i := by
  unfold writeBack
  split
  · omega
  · rfl

def memory (s : Stack) (sp : Nat) (r : Bank) (key : Bytes) : Stack :=
  if h : key.length = 32 then writeBack s sp (result s sp r key h).1 else s

def process (s : Stack) (sp : Nat) (r : Bank) (key : Bytes) : Stack × Bool :=
  if h : key.length = 32 then
    let t := result s sp r key h
    (writeBack s sp t.1,t.2)
  else (s,false)

theorem process_eq (s : Stack) (sp : Nat) (r : Bank) (key : Bytes) :
    process s sp r key = (memory s sp r key,test s sp r key) := by
  unfold process memory test
  split <;> rfl

theorem memory_outside (s : Stack) (sp : Nat) (r : Bank) (key : Bytes) (i : Nat)
    (away : i < sp-896 ∨ sp ≤ i) : memory s sp r key i = s i := by
  unfold memory
  split
  · exact outside _ _ _ _ away
  · rfl

/-- Run the decoded epilogue on the absolute memory produced by the
key check. The given volatile registers need not survive the body. -/
def exit (s : Stack) (sp slide : Nat) (r volatile : Bank) (key : Bytes) (h : key.length = 32) :=
  let t := result s sp (active r sp slide) key h
  GuardKeyFrame.leave (writeBack s sp t.1) sp slide (GuardSave.set volatile 0 t.2.toUInt64)

theorem resumed (s : Stack) (sp slide : Nat) (r volatile : Bank) (key : Bytes)
    (h : key.length = 32) (lo : 896 ≤ sp) (aligned : (sp+400)%16 = 0)
    (room : sp+400 < 2^64) (v : ScalarLink.Valid slide) :
    ∃ cpu, exit s sp slide r volatile key h = some cpu ∧ cpu.sp = sp ∧
      cpu.pc = GuardSave.resume slide ∧ GuardKeyFrame.pairs cpu.reg = GuardKeyFrame.pairs (active r sp slide) ∧
      cpu.reg 0 = (GuardStrict.run key h).toUInt64 ∧
      ∀ i, i < sp-896 ∨ sp ≤ i → cpu.mem i = s i := by
  let bank := active r sp slide
  let m := writeBack s sp (result s sp bank key h).1
  let last := GuardSave.set volatile 0 (result s sp bank key h).2.toUInt64
  have eq := computed s sp bank key h
  have safe : ∀ i, 800 ≤ i → i < 896 → localize sp m i = save (localize sp s) bank i :=
    fun i a b => (local_byte _ _ sp i lo b).trans (eq.2 i a)
  have ret := GuardKeyFrame.resumed s m sp slide r last lo aligned room v safe
  refine ⟨_,ret.1,rfl,rfl,ret.2.1,?_,fun i hi => outside _ _ _ _ hi⟩
  exact ret.2.2.trans (congrArg Bool.toUInt64 eq.1)

structure Checked : Prop where
  attempt : GuardAttempt.Checked
  image : ∀ r sp slide, (sp+400)%16 = 0 → sp+400 < 2^64 → ScalarLink.Valid slide →
    slideOf (active r sp slide) = slide
  both : ∀ s sp r key, process s sp r key = (memory s sp r key,test s sp r key)
  opening : GuardOpening.Checked
  roots : GuardRootFrame.Checked
  parent : GuardParent.Checked
  preimage : GuardPreReturn.Checked
  frame : GuardKeyFrame.Checked
  literal : ∀ {slide}, ScalarLink.Valid slide →
    GuardControl.address slide GuardText.strictEntry GuardText.strict 166 16 =
      slide+GuardText.negativeEntry ∧
    GuardControl.address slide GuardText.strictEntry GuardText.strict 168 16 =
      slide+(GuardText.negativeEntry+16)
  decision : ∀ s sp r key, test s sp r key = GuardStrict.test key
  returnPC : ∀ s sp slide r volatile (key : Bytes) (h : key.length = 32),
    896 ≤ sp → (sp+400)%16 = 0 → sp+400 < 2^64 → ScalarLink.Valid slide →
    ∃ cpu, exit s sp slide r volatile key h = some cpu ∧ cpu.sp = sp ∧
      cpu.pc = GuardSave.resume slide ∧ GuardKeyFrame.pairs cpu.reg = GuardKeyFrame.pairs (active r sp slide) ∧
      cpu.reg 0 = (GuardStrict.run key h).toUInt64 ∧
      ∀ i, i < sp-896 ∨ sp ≤ i → cpu.mem i = s i

theorem checked : Checked :=
  ⟨GuardAttempt.checked,slide_active,process_eq,GuardOpening.checked,GuardRootFrame.checked,GuardParent.checked,GuardPreReturn.checked,
    GuardKeyFrame.checked,GuardFactor.literals,agrees,resumed⟩

end Fastpq.Security.GuardKeys
