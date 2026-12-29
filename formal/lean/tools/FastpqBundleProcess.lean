import FastpqBundleWindows
import FastpqBundleTrace
import FastpqBundleLimits
import FastpqBundleHandoff

/-! The iterator's process supplies the retained caller blocks, borrowed
slice, policy and verifier wrapper. Caller copies use a normalized stack.
The successful batch continuation, verifier body and callback retain
their typed contracts. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
namespace Fastpq.Security.BundleProcess
open IteratorMapping (Completion Process)
open IteratorAdmission (Input Prepared)
open IteratorProcess (byte Preserves localArea)
open CaptureLoading (Mapped)
open Native.Abi (Relation)
open ProcessPlacement (Placed)
open FieldRealization FixedAirInputs
set_option maxHeartbeats 1400000
set_option maxRecDepth 16384
noncomputable section

variable {m next prior : Process} {rest : Completion} {slide : UInt64}
  {u : Input} {t : Prepared} {b sp : Nat}

/-- The null test precedes the borrow. On exhaustion, neither X0 from
next nor any prospective slice or verifier word affects the branch. -/
def test (slide : UInt64) (x : BundleCall.Input UInt64) (m : Process) :=
  (BundleTrace.start (BundleWindows.words m slide) x .effect).bind BundleTrace.branch

theorem stopped (map : Mapped slide (BundleWindows.overlay rest) m)
    (hs : Link.NativeLoading.placement slide) (regs : IteratorFlat.Bank) (zero : regs 1 = 0)
    (data len ceiling : UInt64) :
    test slide ⟨(regs 0).toUInt64,(regs 1).toUInt64,data,len,ceiling⟩ m = some false := by
  rw [test,BundleTrace.tested (BundleWindows.fetched map hs)]
  simp [zero]

/-- Decode the caller from its mapped instructions. The call target and
first verifier word are fetched separately at their runtime addresses. -/
def enter (r : Relation) (slide : UInt64) (x : BundleCall.Input UInt64) (m : Process) := do
  let a ← BundleTrace.dispatch (BundleWindows.words m slide) x r
  let (pc,_) ← CaptureLoading.jump m r slide
  let _ ← CaptureLoading.instruction m pc
  BundleLimits.receive a m

theorem enter_eq (map : Mapped slide (BundleWindows.overlay rest) m)
    (hs : Link.NativeLoading.placement slide) (r : Relation) (x : BundleCall.Input UInt64) :
    enter r slide x m = BundleVerify.enter r slide x (byte m) := by
  have first : (Link.words (BundleCall.entry r))[0]? = some 0xd10443ff := by cases r <;> rfl
  rw [enter,BundleTrace.dispatch_eq (BundleWindows.fetched map hs)]
  by_cases stop : x.frame = 0
  · simp only [stop,↓reduceIte,BundleVerify.exhausted r slide x (byte m) stop]
    rfl
  · rw [BundleVerify.enter,BundleCall.invoke_entry r slide hs x stop]
    simp only [stop,↓reduceIte,bind,Option.bind_some,CaptureLoading.destination map hs,
      CaptureLoading.slots map hs _ first,BundleLimits.received]

/-- The post-copy memory at the call. Padding is tracked as an optional
byte. No initialized relation byte is inferred from a missing source. -/
def Arguments (slide : UInt64) (x : BundleCall.Input UInt64) (m : Process) :=
  let p := BundleCall.path .effect
  ∃ a z, BundleTrace.dispatch (BundleWindows.words m slide) x .effect = some a ∧
    a = BundleCall.expected x .effect ∧ BundleLimits.execute a m = some z ∧
    (∀ i, i < p.size → z (p.arg+i) = byte m (p.relation+i)) ∧
    (∀ i, i < 72 → z (p.limits+i) = byte m (0x11030+i)) ∧
    (∀ q n, 0x12008 ≤ q → ReturnBytes.load z q n = ReturnBytes.load (byte m) q n)

theorem arguments (map : Mapped slide (BundleWindows.overlay rest) m)
    (hs : Link.NativeLoading.placement slide) {x : BundleCall.Input UInt64}
    {bs : NoritoProof.Bytes} {l : Codegen.Segment}
    (live : x.frame ≠ 0) (read : enter .effect slide x m = some (bs,l)) :
    Arguments slide x m := by
  have dispatch := BundleTrace.dispatch_eq (BundleWindows.fetched map hs) x .effect
  simp only [live,↓reduceIte] at dispatch
  simp only [enter,dispatch,bind,Option.bind_some] at read
  obtain ⟨⟨_,_⟩,_,next⟩ := Option.bind_eq_some_iff.mp read
  obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp next
  simp only [BundleLimits.receive,BundleCall.expected,bind] at done
  obtain ⟨z,moved,_⟩ := Option.bind_eq_some_iff.mp done
  exact ⟨_,z,dispatch,rfl,moved,BundleLimits.arguments .effect x m z moved⟩

variable {σ : Type} (v : Verifier.Profile Base Extension)
    (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)

/-- A borrow fixes the process throughout the wrapper call. This
execution reads the same bytes that the iterator returned in X0/X1. -/
def invoke (r : Relation) (slide : UInt64) (ctx : Nat → IteratorLoop.Context)
    (x : BundleCall.Input UInt64) (m : Process) : Option BundleWork.Child := do
  let (bs,l) ← enter r slide x m
  let c := ctx x.ordinal.toNat
  let z ← CaptureLoading.execute (fun _ => m) r slide l
    (Codegen.closure v c.p c.h {c.a with bytes := bs} c.log) raw f
  Codegen.unpack z.1

/-- Includes exhaustion, a failed argument read and a rejected proof.
The entire child result agrees, including its root and work record. -/
theorem invoke_eq (map : Mapped slide (BundleWindows.overlay rest) m) (hs : Link.NativeLoading.placement slide)
    (r : Relation) (ctx : Nat → IteratorLoop.Context) (x : BundleCall.Input UInt64) :
    invoke v raw f r slide ctx x m =
      BundleWork.invoke v raw f r slide (IteratorLoop.bindCall ctx (byte m) x) := by
  simp only [invoke,enter_eq map hs,
    CaptureLoading.execute_eq (memory := fun _ => m) (fun _ => map) hs,
    BundlePC.execute_eq r slide hs,BundleWork.invoke,IteratorLoop.bindCall,
    BundleWork.child,BundleWork.delivered]
  rfl

/-- The full Mach-O reservation avoids the initial byte map and the
regions initialized by the call. In particular it covers both lazy slots. -/
structure Room (u : Input) (t : Prepared) : Prop where
  empty : ∀ j, j < 13533184 → u.initial (u.slide.toNat+j) = none
  separate : ∀ w ∈ IteratorMemory.writes u.layout t.wire.frames u.limits,
    ReturnBytes.Apart u.slide.toNat 13533184 w.addr w.data.length

theorem reserved (room : Room u t) : BoundPayment.Reserved u t := by
  constructor
  · intro x i hi
    have := (IteratorPlacement.segment x).2
    rw [IteratorPlacement.slot,Nat.add_comm (IteratorLink.cell x),Nat.add_assoc]
    exact room.empty _ (by omega)
  · intro x w hw
    have := (IteratorPlacement.segment x).2
    have clear := room.separate w hw
    unfold ReturnBytes.Apart at clear ⊢
    unfold IteratorPlacement.slot
    omega

/-- The provider's mapping and relocation stores leave executable
caller pages unchanged. -/
theorem provider {data : IteratorFixups.File} {links : IteratorFixups.Imports}
    (map : Mapped u.slide rest prior) (place : Placed u t b)
    (checked : IteratorFixups.accepts data = true)
    (image : IteratorFixups.Installed data prior b links m) :
    Mapped u.slide rest m := by
  intro j hj
  let p := u.slide.toNat+j
  have dis := place.caller
  unfold ReturnBytes.Apart at dis
  have away : p < b ∨ b+65536 ≤ p := by unfold p; omega
  have clear (a n : Nat) (bound : a+8 ≤ 65536) (z : Process) :
      IteratorProcess.store z (b+a) n p = z p := by
    rw [IteratorProcess.store]
    split <;> first | omega | rfl
  have eq := Option.some.inj (image.generated.symm.trans
    (IteratorFixups.installed checked place.image prior links))
  refine Eq.trans ?_ (map j hj)
  change m p = prior p
  rw [eq,IteratorFixups.patch,IteratorFixups.protect]
  simp only [show ¬(b+16384 ≤ p ∧ p < b+32768) by omega,↓reduceIte]
  cases links.panic <;>
    simp (disch := decide) only [IteratorFixups.expected,IteratorFixups.rebase,clear,
      IteratorMapping.outside (IteratorFixups.raw data) prior p away]

theorem published (map : Mapped slide rest m) (slots : IteratorPlacement.Slots slide m next) :
    Mapped slide rest next := by
  intro j hj
  refine (slots.outside _ ?_).trans (map j hj)
  intro x
  unfold IteratorPlacement.slot IteratorLink.cell
  omega

theorem mounted (map : Mapped u.slide rest m) (place : Placed u t sp)
    (room : Room u t) (ok : IteratorAdmission.prepare u = some t)
    (b : Nat) (fill : IteratorFlat.Bank) :
    Mapped u.slide rest (ProcessContinuity.mounted m b sp (sp+112) u t fill) := by
  intro j hj
  let p := u.slide.toNat+j
  have outside := place.caller
  unfold ReturnBytes.Apart at outside
  have empty : IteratorAdmission.memory u t.wire p = none := by
    unfold IteratorAdmission.memory IteratorMemory.install
    rw [IteratorMemory.untouched _ _ _ (by
      intro w hw
      have clear := room.separate w hw
      unfold ReturnBytes.Apart at clear
      unfold p
      omega)]
    exact room.empty j (by omega)
  obtain ⟨w,hw,addr,size⟩ := BoundPayment.selected_record (IteratorAdmission.issued ok).live
  have away := room.separate w hw
  rw [addr,size] at away
  unfold ReturnBytes.Apart at away
  refine Eq.trans ?_ (map j hj)
  change ProcessContinuity.mounted m b sp (sp+112) u t fill p = m p
  simp [ProcessContinuity.mounted,IteratorProcess.mount,empty,
    show ¬((sp ≤ p ∧ p < sp+112) ∨ (sp+112 ≤ p ∧ p < sp+112+24)) by unfold p; omega,
    show ¬(IteratorProcess.frame u ≤ p ∧ p < IteratorProcess.frame u+24) by unfold p; omega]

theorem preserved (map : Mapped u.slide rest m) (place : Placed u t sp)
    (off : Preserves (localArea sp (sp+112)) m next) : Mapped u.slide rest next := by
  intro j hj
  refine (off _ ?_).trans (map j hj)
  intro p hp
  have clear := place.caller
  unfold ReturnBytes.Apart at clear
  unfold localArea at hp
  omega

end
end Fastpq.Security.BundleProcess
