import FastpqDispatchUnwind
import FastpqDispatchPages

/-! Instantiate the callback relocations and follow the two BLR sites
to the closure and, on exception delivery, the cleanup routine.
The stack base t is the low end of the 80-byte thunk frame. All caller
addresses below are derived from the prologue sizes in the object. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
namespace Fastpq.Security.DispatchTransit
open DispatchUnwind
open DispatchNative (Data put)
open DispatchCopy (word word_copy word_copy_other Bytes)
open DispatchCapture (target)
set_option maxHeartbeats 600000

def callbacks (i reg dst : Nat) : Option Nat := do
  let hi ← catching[i]?
  let lo ← catching[i+1]?
  let (x,y) ← DispatchPages.patch (catchingPC+4*i) dst reg hi lo
  DispatchPages.decode (catchingPC+4*i) reg x y

theorem addresses :
    callbacks 23 0 doCallPC = some doCallPC ∧ callbacks 25 2 doCatchPC = some doCatchPC := by
  have ac : DispatchPages.patch (catchingPC+4*23) doCallPC 0 0x90000000 0x91000000 =
      some (0xd000fe40,0x91136000) := by decide +kernel
  have bc : DispatchPages.patch (catchingPC+4*25) doCatchPC 2 0x90000002 0x91000042 =
      some (0xd000fe82,0x913f3042) := by decide +kernel
  exact ⟨DispatchPages.correct ac,DispatchPages.correct bc⟩

/-- The member offsets are the test placement. The installation theorem
in DispatchSites treats the BL instructions at arbitrary placements. -/
def Edges : Prop :=
  target catchingPC catching 27 rustTryPC = some rustTryPC ∧
  target doCallPC doCall 14 shimPC = some shimPC ∧
  target shimPC shim 12 DispatchCapture.thunkPC = some DispatchCapture.thunkPC ∧
  rustTry[7]? = some 0xd63f0100 ∧ rustTry[17]? = some 0xd63f0100

theorem edges : Edges := ⟨rfl,rfl,rfl,rfl,rfl⟩

def seed (x : Data) (stack : Words) (fp lr : Nat) : Data :=
  put (put ⟨x.reg,stack⟩ 29 fp) 30 lr

def toTry (x : Frame) (stack : Words) : Option Data := do
  let call ← callbacks 23 0 doCallPC
  let fail ← callbacks 25 2 doCatchPC
  return put (put (seed x.toData stack (x.reg 29) (catchingPC+112)) 0 call) 2 fail

def toCall (y : Frame) (stack : Words) :=
  seed y.toData stack (y.reg 29) (rustTryPC+32)

def toShim (z : Frame) (stack : Words) :=
  seed z.toData stack (z.reg 29) (doCallPC+60)

def toThunk (w : Frame) (stack : Words) :=
  seed w.toData stack (w.reg 29) (shimPC+52)

def stackSizes (t : Nat) : Prop :=
  l t = c t+576 ∧ c t = r t+32 ∧ r t = d t+496 ∧ d t = a t+96 ∧ a t = t+80

/-- Incoming link, callback PC, saved pointers and copy arguments at every
boundary. Each private stack and each import's scratch file can differ. -/
structure Path (t : Nat) (m : Data) (scratch : Nat → Words) where
  x : Frame
  arg : Data
  y : Frame
  z : Frame
  w : Frame
  enter : catchEntry t m scratch = some x
  caught : Catching t m x
  setup : toTry x (scratch rustTryPC) = some arg
  normal : arg.reg 0 = doCallPC
  data : arg.reg 1 = c t+72
  panic : arg.reg 2 = doCatchPC
  parent : arg.reg 29 = c t+560
  ret : arg.reg 30 = catchingPC+112
  call : tryEntry t arg scratch = some y
  tried : Trying t arg y
  dst : y.reg 8 = doCallPC
  handler : y.slot 8 = doCatchPC
  body : callEntry t (toCall y (scratch doCallPC)) scratch = some z
  called : Calling t (toCall y (scratch doCallPC)) z
  inner : shimEntry t (toShim z (scratch shimPC)) scratch = some w
  wrapped : Shimming t (toShim z (scratch shimPC)) w
  transfer : z.moves ++ w.moves = callbackMoves t
  calls : Edges
  frames : stackSizes t

def Path.entry {t m scratch} (p : Path t m scratch) :=
  toThunk p.w (scratch DispatchCapture.thunkPC)

theorem path (t : Nat) (m : Data) (scratch : Nat → Words) (ptr : m.reg 0 = l t+288) :
    Nonempty (Path t m scratch) := by
  obtain ⟨x,hx,cx⟩ := catching_ok t m scratch ptr
  let arg := put (put (seed x.toData (scratch rustTryPC) (x.reg 29) (catchingPC+112))
                    0 doCallPC) 2 doCatchPC
  have first : toTry x (scratch rustTryPC) = some arg := by
    unfold toTry
    rw [addresses.1,addresses.2]
    rfl
  obtain ⟨y,hy,cy⟩ := trying_ok t arg scratch
  obtain ⟨z,hz,cz⟩ := calling_ok t (toCall y (scratch doCallPC)) scratch
  obtain ⟨w,hw,cw⟩ := shimming_ok t (toShim z (scratch shimPC)) scratch
  refine ⟨⟨x,arg,y,z,w,hx,cx,first,rfl,cx.data,rfl,cx.fp,rfl,hy,cy,cy.invoke,
    cy.cleanup,hz,cz,hw,cw,?_,edges,⟨rfl,rfl,rfl,rfl,rfl⟩⟩⟩
  have yp : (toCall y (scratch doCallPC)).reg 0 = c t+72 := cy.argument.trans cx.data
  have zp : (toShim z (scratch shimPC)).reg 0 = d t+56 := cz.argument
  rw [cz.moves,cw.moves,yp,zp]
  rfl

variable {t : Nat} {m : Data} {scratch : Nat → Words}

theorem entry (p : Path t m scratch) :
    p.entry.reg 0 = u t ∧ p.entry.reg 8 = out t ∧ p.entry.reg 29 = a t+80 ∧
    p.entry.reg 30 = shimPC+52 :=
  ⟨p.wrapped.argument,p.wrapped.result.trans p.called.result,p.wrapped.fp,rfl⟩

theorem copied (p : Path t m scratch) (v : Bytes) :
    applyMoves (p.z.moves ++ p.w.moves) (applyMoves p.x.moves v) = forward t v := by
  rw [p.transfer,p.caught.moves]
  rfl

theorem preserved (v : Bytes) (t i : Nat) (bound : i+8 ≤ 48) :
    word (forward t v) (u t+i) = word v (l t+288+i) := by
  simp only [forward,applyMoves,callbackMoves,catchMoves]
  rw [word_copy _ (u t) (d t+56) 48 i (by unfold u a d; omega) bound,
      word_copy _ (d t+56) (c t+72) 48 i (by unfold d c; omega) bound,
      word_copy _ (c t+72) (c t+192) 48 i (by omega) bound,
      word_copy _ (c t+192) (c t+496) 48 i (by omega) bound,
      word_copy _ (c t+496) (l t+288) 48 i (by unfold c l; omega) bound]

theorem outside (v : Bytes) (t k : Nat) (high : l t ≤ k) :
    word (forward t v) k = word v k := by
  simp only [forward,applyMoves,callbackMoves,catchMoves]
  unfold u a d c
  unfold l at high
  repeat rw [word_copy_other _ _ _ _ _ (by omega)]

#print axioms addresses
#print axioms edges
#print axioms path
#print axioms entry
#print axioms copied
#print axioms preserved
#print axioms outside

end Fastpq.Security.DispatchTransit
