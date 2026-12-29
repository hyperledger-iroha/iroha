import FastpqCallerMemory
import FastpqCallerWrites

/-! The validator returns its saved registers and its memory to the
borrowed caller. Fetch the length and identity tests before entering
the constructor. Each stage obtains its inputs from the current map. -/
namespace Fastpq.Security.CallerEntry
open IteratorMapping (Process)
open CallerInput (Loaded valid)
open CallerMemory (available)
open PlatformProcess (bytes replace)
open GuardBuffer (Effects)
open SignatureExit (outer)
open SignatureInput (decodePoint)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open WideStack (Stack get)
set_option maxRecDepth 16384
set_option maxHeartbeats 460000

def resume (r : GuardInvoke.Returned) : Bool :=
  r.cpu.pc == GuardBorrow.continuation 16384 &&
  r.cpu.sp == BorrowedKey.base outer && GuardBranch.resume (r.cpu.reg 0) == 16

def validate (m : Process) (e : Effects) : Option (Process × ScalarMachine.Caller) :=
  if available m then
    (GuardInvoke.call m 16384 e outer (bytes m)).bind fun r =>
      if resume r then some (replace m r.cpu.mem,GuardEntry.forward outer r.cpu.reg)
      else none
  else none

/-- The continuation marks success with zero. The length and identity
branches of the adapter instead return the all-ones word. -/
def proceed (m : Process) (a : ScalarMachine.Caller) : Bool :=
  ((ContextLink.words m (16384+BorrowedLink.entry) 66).bind fun code =>
    SignatureExit.gate code
      (if (a.reg 3).toNat = 64 then get (bytes m) (a.reg 2).toNat 64 else [])
      (fun _ => some 0)) == some 0

def construct (m : Process) (a : ScalarMachine.Caller) : Option Process :=
  if proceed m a then
    (KeyMachine.execute m 16384 a (bytes m)).map (replace m)
  else none

def run (m : Process) (e : Effects) : Option Process :=
  (validate m e).bind fun x => construct x.1 x.2

variable {m : Process} {sig key msg : Bytes}

theorem denied (m : Process) (e : Effects) (bad : available m = false) :
    run m e = none := by simp only [run,validate,bad,Bool.false_eq_true,↓reduceIte,Option.bind_none]

private theorem returned (h : Loaded m sig key msg) (e : Effects) :
    ∃ r, GuardInvoke.call m 16384 e outer (bytes m) = some r ∧
      resume r = GuardDecision.strict key ∧ GuardEntry.forward outer r.cpu.reg = outer := by
  have b := h.args
  have read := (GuardBorrow.preserved b (GuardBorrow.saved outer _ b.depth)).keyBytes
  refine ⟨_,GuardInvoke.returns h.resident.code valid.exec e b.depth b.keyLength b.keyOutside read,
    ?_,GuardEntry.forwarded _ _ _ b.keyLength⟩
  simp only [resume,beq_self_eq_true,Bool.true_and,
    (GuardInvoke.registersBack _ _ _ _).1,GuardStatus.proceeds]

theorem rejected (h : Loaded m sig key msg) (e : Effects) (bad : decodePoint key = none) :
    run m e = none := by
  obtain ⟨r,call,go,_⟩ := returned h e
  have no : GuardDecision.strict key = false := by
    simp [Bool.eq_false_iff,GuardDecision.point,bad]
  simp only [run,validate,CallerMemory.granted h,↓reduceIte,call,Option.bind_some,go,no,
    Bool.false_eq_true,Option.bind_none]

theorem branch (h : Loaded m sig key msg) :
    proceed m outer = decide (sig.take 32 ≠ writeLE 32 1) := by
  have eq : BorrowedLink.borrowed[16]? = some (0xf10002ff+64*1024) ∧
      BorrowedLink.borrowed[17]? = some 0x540002c1 ∧
      BorrowedLink.borrowed[39]? = some 0x92800000 := by decide +kernel
  have len : sig.length = 64 := by rw [← h.args.signature]; simp [WideStack.get]
  have sz : (outer.reg 3).toNat = 64 := rfl
  simp only [proceed,(BorrowedLink.code h.resident.code.1.1 valid.exec).1,Option.bind_some,
    sz,↓reduceIte,h.args.signature,SignatureExit.gate,eq,and_self,len,
    BorrowedKey.identity_eq _ len,decide_eq_true_eq]
  by_cases same : sig.take 32 = writeLE 32 1
  · simp only [same,↓reduceIte,ne_eq,not_true_eq_false,decide_false]
    rfl
  · simp only [same,↓reduceIte,ne_eq,not_false_eq_true,decide_true]
    rfl

theorem identity (h : Loaded m sig key msg) (e : Effects)
    (same : sig.take 32 = writeLE 32 1) : run m e = none := by
  obtain ⟨r,call,_,back⟩ := returned h e
  have keep : GuardBorrow.Unchanged outer (bytes m) r.cpu.mem := CallerWrites.call call
  have stop := branch (CallerMemory.preserved h keep)
  simp only [same,ne_eq,not_true_eq_false,decide_false] at stop
  cases pass : resume r <;> simp only [run,validate,CallerMemory.granted h,call,pass,
    back,Option.bind_some,Option.bind_none,Bool.false_eq_true,↓reduceIte,construct,stop]

/-- Both returned byte functions are projections of the updated process.
In particular, the constructor output needs no second prologue or
scratch overlay to serve as input to the adapter. -/
structure Receipt (m : Process) (e : Effects) (sig key msg : Bytes)
    (p : SignatureInput.Point) (u t : Process) : Prop where
  validated : validate m e = some (u,outer)
  constructed : construct u outer = some t
  executed : run m e = some t
  loaded : Loaded t sig key msg
  inputs : BorrowedKey.Inputs outer (bytes u) (bytes t) p sig key msg
  prepared : bytes t = BorrowedKey.prepared outer (bytes u) (bytes t)
  outside : ∀ i, i < 62688 ∨ 65536 ≤ i → t i = m i

theorem completed (h : Loaded m sig key msg) (e : Effects) {p}
    (point : decodePoint key = some p) (nontrivial : sig.take 32 ≠ writeLE 32 1) :
    ∃ u t, Receipt m e sig key msg p u t := by
  obtain ⟨r,call,go,back⟩ := returned h e
  let u := replace m r.cpu.mem
  have first : validate m e = some (u,outer) := by
    simp only [validate,CallerMemory.granted h,↓reduceIte,call,Option.bind_some,go,
      (GuardDecision.point key).mpr ⟨p,point⟩,back,u]
  have val : GuardBorrow.Unchanged outer (bytes m) r.cpu.mem := CallerWrites.call call
  have mid : Loaded u sig key msg := CallerMemory.preserved h val
  obtain ⟨k,ke,input⟩ := KeyMachine.supplies mid.resident.code.1.1 valid.exec point mid.args
  let t := replace u k
  have second : construct u outer = some t := by
    simp only [construct,branch mid,decide_eq_true nontrivial,↓reduceIte,ke,Option.map_some,t]
  have built : GuardBorrow.Unchanged outer (bytes u) k := CallerWrites.execute ke
  have proj : bytes t = k := CallerMemory.projected mid built
  refine ⟨u,t,first,second,?_,CallerMemory.preserved mid built,?_,?_,?_⟩
  · rw [run,first,Option.bind_some]
    exact second
  · rw [proj]
    exact input
  · rw [proj,CallerWrites.prepared_eq ke]
  · intro i hi
    exact (CallerMemory.outside built i hi).trans (CallerMemory.outside val i hi)

end Fastpq.Security.CallerEntry
