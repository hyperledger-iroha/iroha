import FastpqCaptureLoading

/-! Form the input of the bundle verifier from the two provider returns
and a read of the verifier ceiling. The null descriptor stops iteration
before a borrow. The first register in that case is unspecified. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
namespace Fastpq.Security.BundleHandoff
open IteratorMapping (Process)
open IteratorAdmission (Input Prepared)
open IteratorProcess (Cpu Post word applyOp returned cursorAt Preserves localArea byte)
open IteratorFlat (Bank Op takePath stopPath)
open IteratorRetention (walk call)
open IteratorFixups (Imports)
open MappedSelection (head)
set_option maxHeartbeats 1600000
set_option maxRecDepth 16384
noncomputable section

variable {u : Input} {t : Prepared} {b sp ptr i : Nat}
  {m orig : Process} {links : Imports} {regs : Bank}

/-- The provider returns (ordinal, descriptor) from next and
(data, length) from deref. X0 for the verifier comes from memory. -/
def input (next slice : Bank) (m : Process) : Option (BundleCall.Input UInt64) := do
  let ceiling ← word m 0x12000
  return ⟨(next 0).toUInt64,(next 1).toUInt64,(slice 0).toUInt64,(slice 1).toUInt64,
    ceiling.toUInt64⟩

theorem ceiling (ok : IteratorAdmission.prepare u = some t)
    (agree : ProcessContinuity.Agrees u t m) : word m 0x12000 = some u.limits.allocation := by
  obtain ⟨fit,stored⟩ := (HeapWrite.word_iff ..).mp (IteratorAdmission.stored ok).ceiling
  refine (HeapWrite.word_iff ..).mpr ⟨fit,?_⟩
  intro j x read
  have width := (List.getElem?_eq_some_iff.mp read).choose
  change j < 8 at width
  exact agree _ (.inr (.inl (by omega))) x (stored _ _ read)

/-- Read back the allocation field of the *decoded* segment. -/
theorem allocation {x : BundleCall.Input UInt64} {bs : NoritoProof.Bytes}
    (live : x.frame ≠ 0)
    (read : BundleVerify.enter .effect u.slide x (byte m) = some (bs,u.limits)) :
    x.verifier.toNat = u.limits.allocation := by
  rw [BundleVerify.enter,BundleCall.invoke_entry _ _ u.mapped x live] at read
  change BundleVerify.receive (BundleCall.expected x .effect) (byte m) = _ at read
  simp only [BundleVerify.receive,BundleCall.expected,bind] at read
  obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp read
  obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,seg,last⟩ := Option.bind_eq_some_iff.mp h
  cases last
  unfold BundleVerify.interpret at seg
  split at seg
  · exact congrArg Codegen.Segment.allocation (Option.some.inj seg)
  contradiction

theorem recovered {x : BundleCall.Input UInt64} {bs : NoritoProof.Bytes} {a d : Bank}
    (ok : IteratorAdmission.prepare u = some t) (agree : ProcessContinuity.Agrees u t m)
    (ord : a 0 = x.ordinal.toNat) (frame : a 1 = x.frame.toNat)
    (data : d 0 = x.bytes.toNat) (len : d 1 = x.length.toNat) (live : x.frame ≠ 0)
    (read : BundleVerify.enter .effect u.slide x (byte m) = some (bs,u.limits)) :
    input a d m = some x := by
  simp [input,ceiling ok agree,ord,frame,data,len,← allocation live read]

/-- Strengthen the continuation of an executed path, keeping all intermediate
image, permission and instruction checks in the path. -/
private theorem extend {path : List Nat} {pc : Nat} {s : Cpu} {p q : Post}
    (ok : walk b links orig p path pc s) (more : ∀ j z, p j z → q j z) :
    walk b links orig q path pc s := by
  induction path generalizing pc s with
  | nil => exact ⟨ok.1,more _ _ ok.2⟩
  | cons j path ih =>
    rw [walk] at ok ⊢
    obtain ⟨keep,addr,range,w,fetch,op⟩ := ok
    refine ⟨keep,addr,range,w,fetch,?_⟩
    generalize IteratorFlat.decode w = k at op ⊢
    cases k <;> simp only [applyOp,Op.apply] at op ⊢
    all_goals first
      | exact False.elim op
      | exact ih op
      | exact ⟨op.1,ih op.2⟩
      | (obtain ⟨a,c,x,y,r,h,last⟩ := op; exact ⟨a,c,x,y,r,h,ih last⟩)
      | (obtain ⟨a,c,x,r,last⟩ := op; exact ⟨a,c,x,r,ih last⟩)
      | (obtain ⟨a,c,r,last⟩ := op; exact ⟨a,c,r,ih last⟩)

private theorem resume {op : IteratorLink.External} {path : List Nat} {p q : Bank → Post}
    (ok : call orig links u b sp ptr m regs op path p) (more : ∀ e j z, p e j z → q e j z) :
    call orig links u b sp ptr m regs op path q := by
  unfold call at ok ⊢
  split at ok
  · contradiction
  exact extend ok (more _)

/-- Evaluate the consumer in the scope of both returned register banks. -/
def item (orig : Process) (links : Imports) (u : Input) (t : Prepared)
    (b sp ptr i : Nat) (m : Process) (r : Bank) (consumer : BundleCall.Input UInt64 → Cpu → Prop) :=
  cursorAt m ptr (IteratorFrames.cursor (head u t) i) ∧
  call orig links u b sp ptr m r .next takePath (fun e ret s =>
    returned e sp ret s ∧ s.reg 0 = i ∧ s.reg 1 = u.layout.base+24*i ∧ s.reg 1 ≠ 0 ∧
    cursorAt s.mem ptr (IteratorFrames.cursor (head u t) (i+1)) ∧
    Preserves (localArea sp ptr) m s.mem ∧ ProcessContinuity.Agrees u t s.mem ∧
    call orig links u b sp (s.reg 1) s.mem s.reg .deref [68,69,70,71] (fun e' ret' z =>
      returned e' sp ret' z ∧ z.mem = s.mem ∧
      ∃ x, input s.reg z.reg z.mem = some x ∧ consumer x z))

theorem borrowed {x : BundleCall.Input UInt64} {bs : NoritoProof.Bytes}
    {consumer : BundleCall.Input UInt64 → Cpu → Prop}
    (ok : IteratorAdmission.prepare u = some t)
    (ord : x.ordinal.toNat = i) (addr : x.frame.toNat = u.layout.base+24*i) (live : x.frame ≠ 0)
    (ran : IteratorRetention.item orig links u t b sp ptr i x m regs (fun z =>
      BundleVerify.enter .effect u.slide x (byte z.mem) = some (bs,u.limits) ∧ consumer x z)) :
    item orig links u t b sp ptr i m regs consumer := by
  refine ⟨ran.1,resume ran.2 ?_⟩
  rintro _ _ s ⟨back,num,frame,cur,off,agree,deref⟩
  refine ⟨back,num,frame.trans addr,?_,cur,off,agree,resume deref ?_⟩
  · rw [frame]
    intro zero
    exact live (by simpa using congrArg Nat.toUInt64 zero)
  rintro _ _ z ⟨ret,data,len,same,read,cont⟩
  have preserved : ProcessContinuity.Agrees u t z.mem := same.symm ▸ agree
  exact ⟨ret,same,x,recovered ok preserved (num.trans ord.symm) frame data len live read,cont⟩

def stop (orig : Process) (links : Imports) (u : Input) (t : Prepared)
    (b sp ptr : Nat) (m : Process) (r : Bank) (done : Cpu → Prop) :=
  let d := IteratorFrames.cursor (head u t) t.wire.frames.length
  cursorAt m ptr d ∧
  call orig links u b sp ptr m r .next stopPath (fun e ret z =>
    returned e sp ret z ∧ word m (sp+64) = some (z.reg 0) ∧
    z.reg 1 = 0 ∧ cursorAt z.mem ptr d ∧ Preserves (localArea sp ptr) m z.mem ∧
    ProcessContinuity.Agrees u t z.mem ∧ IteratorMapping.resolver z.mem b = IteratorExports.resolver b ∧
    (∀ x, IteratorPlacement.Warm u.slide b z.mem x) ∧ done z)

theorem exhausted {done : Cpu → Prop} (ran : IteratorRetention.stop orig links u t b sp ptr m regs)
    (more : ∀ z : Cpu, z.reg 1 = 0 → Preserves (localArea sp ptr) m z.mem → done z) :
    stop orig links u t b sp ptr m regs done := by
  refine ⟨ran.1,resume ran.2 ?_⟩
  rintro _ _ z ⟨back,spill,zero,cur,off,agree,link,warm⟩
  exact ⟨back,spill,zero,cur,off,agree,link,warm,more z zero off⟩

end
end Fastpq.Security.BundleHandoff
