import FastpqCallerEntry
import FastpqCallerCopy
import FastpqPlatformMapped

/-! Compose the validator, constructor and paired loads and stores with
the seven library calls. After entry, the route takes no key, signature,
digest or auxiliary data memory. It reads the wrapper arguments at the
addresses selected by the adapter and stops on the scalar error branch. -/
namespace Fastpq.Security.CallerMapped
open IteratorMapping (Process Completion)
open CallerInput (Loaded valid)
open PlatformProcess (bytes replace)
open PlatformSlices (normalized)
open SignatureExit (outer)
open GuardBuffer (Effects)
open SignatureInput (Point decodePoint order)
open DecoderRefinement (little writeLE)
open NoritoProof (Bytes)
open ImportBinder (Bank)
open ImportSchedule (Registers)
set_option maxRecDepth 16384
set_option maxHeartbeats 520000
noncomputable section

def adapter (m : Process) (e : Effects) : Option (Nat × CallerCopy.Args × Process) :=
  (CallerEntry.run m e).bind fun t => CallerCopy.run t 16384 outer

def dispatch (rest : Completion) (regs : Nat → Bank) (buf : Bytes) (r : Registers)
    (x : Nat × CallerCopy.Args × Process) : Option (Process × Process) := do
  let (pc,args,w) := x
  guard (pc = 16384+BorrowedLink.wrapper ∧ args.2.2.1 = 64)
  let a := SignatureExit.wrapper outer (by decide) (fun _ => 0) args
  let (sig,key,msg) := ChallengeInputs.load a (bytes w)
  let state ← ScalarMachine.execute w 16384 a sig
  guard (state.1 = 52)
  let final ← PlatformMapped.execute a w rest 16384 0 regs buf sig key msg r
  return (w,final)

def run (m : Process) (e : Effects) (rest : Completion) (regs : Nat → Bank)
    (buf : Bytes) (r : Registers) : Option (Process × Process) :=
  (adapter m e).bind (dispatch rest regs buf r)

variable {m u t w : Process} {e : Effects} {sig key msg : Bytes} {p : Point}

structure Transfer (m : Process) (e : Effects) (sig key msg : Bytes)
    (p : Point) (u t w : Process) : Prop where
  entry : CallerEntry.Receipt m e sig key msg p u t
  copied : adapter m e = some (16384+BorrowedLink.wrapper,BorrowedKey.wrapperArgs outer,w)
  loaded : Loaded w sig key msg
  data : bytes w = BorrowedKey.transferred outer (bytes u) (bytes t)
  borrow : ChallengeInputs.Borrow normalized (bytes w) sig key msg
  outside : ∀ i, i < 62688 ∨ 65536 ≤ i → w i = m i

theorem transferred (h : CallerEntry.Receipt m e sig key msg p u t) :
    ∃ w, Transfer m e sig key msg p u t w := by
  let frame := BorrowedKey.transferred outer (bytes u) (bytes t)
  have locality : GuardBorrow.Unchanged outer (bytes t) frame := by
    intro i hi
    have unchanged : bytes t i = bytes u i := (congrFun h.prepared i).trans
      (CallerWrites.prepared _ _ i hi)
    exact (CallerWrites.transferred _ _ i hi).trans unchanged.symm
  have proj : bytes (replace t frame) = frame := CallerMemory.projected h.loaded locality
  refine ⟨replace t frame,h,?_,CallerMemory.preserved h.loaded locality,proj,?_,?_⟩
  · rw [adapter,h.executed,Option.bind_some]
    exact CallerCopy.executed h.loaded.resident.code.1.1 valid.exec h.prepared h.inputs.tag
      (fun i lo hi => ⟨_,h.loaded.stack _ (by
        change 65264 ≤ i at lo
        change i < 65472 at hi
        omega)⟩)
  · rw [proj]
    exact (BorrowedKey.handed h.inputs (fun _ => 0)).borrow
  · intro i hi
    exact (CallerMemory.outside locality i hi).trans (h.outside i hi)

theorem routed (h : Transfer m e sig key msg p u t w) (rest : Completion)
    (regs : Nat → Bank) (buf : Bytes) (r : Registers) :
    run m e rest regs buf r =
      if little (sig.drop 32) < order then
        (PlatformMapped.execute normalized w rest 16384 0 regs buf sig key msg r).map
          (fun final => (w,final))
      else none := by
  have code := ImportLink.context h.loaded.resident.code.1.1.1.1
  have image := WideLink.scalar (AffineLink.wide (ChallengeLink.affine (ContextLink.challenge code)))
  have len : sig.length = 64 := by rw [← h.borrow.signature]; simp [WideStack.get]
  have enter : SignatureExit.wrapper outer (by decide) (fun _ => 0) (BorrowedKey.wrapperArgs outer)
      = normalized := rfl
  have count : (BorrowedKey.wrapperArgs outer).2.2.1 = 64 := rfl
  simp only [run,h.copied,Option.bind_some,dispatch,count,and_self,guard,↓reduceIte,
    bind,enter,ChallengeInputs.loaded h.borrow,ScalarMachine.decision image valid.exec _ _ len]
  by_cases good : little (sig.drop 32) < order
  · simp only [good,↓reduceIte,decide_true,ScalarMachine.exitAt,show true.toNat = 1 by rfl,
      Nat.one_ne_zero,Option.bind_some,pure]
    cases PlatformMapped.execute normalized w rest 16384 0 regs buf sig key msg r <;> rfl
  · simp only [good,↓reduceIte,decide_false,ScalarMachine.exitAt,show false.toNat = 0 by rfl,
      show ¬ (5814 : Nat) = 52 by decide]
    rfl

structure Receipt (m : Process) (e : Effects) (sig key msg : Bytes)
    (p : Point) (rest : Completion) (regs : Nat → Bank) (w final : Process) : Prop where
  transfer : ∃ u t, Transfer m e sig key msg p u t w
  executed : ∀ buf r, run m e rest regs buf r = some (w,final)
  library : PlatformMapped.Receipt normalized w rest 16384 0 (bytes w) regs sig key msg final

theorem reached (h : Loaded m sig key msg) (e : Effects) (rest : Completion) (regs : Nat → Bank)
    (point : decodePoint key = some p) (nontrivial : sig.take 32 ≠ writeLE 32 1)
    (small : little (sig.drop 32) < order) :
    ∃ w final, Receipt m e sig key msg p rest regs w final := by
  obtain ⟨u,t,h0⟩ := CallerEntry.completed h e point nontrivial
  obtain ⟨w,h1⟩ := transferred h0
  obtain ⟨final,lib⟩ := PlatformMapped.complete w rest valid CallerInput.separate
    CallerInput.space PlatformSlices.ready h1.borrow regs h1.loaded.resident
  refine ⟨w,final,⟨u,t,h1⟩,?_,lib⟩
  intro buf r
  rw [routed h1]
  simp only [small,↓reduceIte,lib.executed,Option.map_some]

end
end Fastpq.Security.CallerMapped
