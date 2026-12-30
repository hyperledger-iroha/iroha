import FastpqDeployFlowBound

/-! The validator tests bit zero of the canonical result. A clear bit
branches directly to word 63. A set bit places the caller's SP in X0
and links to the small-order test. Translate SP, X0 and X30 to local
coordinates only after the physical branch has set the link register. -/
namespace Fastpq.Security.DeployPhysicalPoint
open DeployDalekCaller (Volatile frame frameRead frameWidth snapshot resume resumed)
open DeployDalekCalls (top)
open DeployDalekCopy (site pointEntry)
open DeployDalekMachine (State sext size)
open DeployDiagnosticBody (pc)
open DeployFile (fetch Ready)
open DeployMapped (Placement)
open DeployWords (validate validateEntry smallOrderEntry)
open GuardSave (CPU Bank set)
open WideStack (Stack)
set_option maxRecDepth 3300
set_option maxHeartbeats 360000

/-- TBZ Wt,#bit,disp. The flag records whether execution fell through. -/
def branch (b : CPU) (w : Nat) : Option (CPU × Bool) :=
  if w >>> 24 = 0x36 then
    let t := w % 32
    let x := if t = 31 then 0 else (b.reg t).toNat
    let pass := x.testBit ((w >>> 19)%32)
    let delta := if pass then 4 else sext ((w >>> 5)%2^14) 14 * 4
    some ({b with pc := (b.pc+delta)%size},pass)
  else none

def link (slide : Nat) (a : CPU) : Option CPU :=
  (fetch a.mem slide a.pc).bind fun w =>
    if w / 2^26 = 37 then
      some {a with pc := GuardControl.target a.pc w,reg := set a.reg 30 (a.pc+4).toUInt64}
    else none

def call (slide : Nat) (a : CPU) : Option CPU :=
  (fetch a.mem slide a.pc).bind fun w =>
    if w = 0x910003e0 then link slide (GuardSave.step a (.addSP 0 0)) else none

def run (slide : Nat) (b : CPU) : Option CPU :=
  ((fetch b.mem slide b.pc).bind (branch b)).bind fun z =>
    if z.2 then call slide z.1 else some z.1

def registers (slide : Nat) (c : CPU) : Bank := fun i =>
  if i = 0 then ((c.reg 0).toNat - (c.sp-top)).toUInt64
  else if i = 30 then ((c.reg 30).toNat - slide).toUInt64
  else if i = 31 then (c.sp - (c.sp-top)).toUInt64
  else c.reg i

def normalize (slide : Nat) (c : CPU) (v : Volatile) :=
  frame (registers slide c) (snapshot c) v.vectors v.c v.z

def invoked (slide : Nat) (b : CPU) : CPU :=
  {b with pc := slide+smallOrderEntry, reg := set (set b.reg 0 b.sp.toUInt64) 30 (pc slide 55).toUInt64}

structure Result (slide : Nat) (b c : CPU) (v : Volatile) : Prop where
  mem : c.mem = b.mem
  stack : c.sp = b.sp
  saved : ∀ i, i ≠ 0 → i ≠ 30 → c.reg i = b.reg i
  even : (b.reg 0).toNat.testBit 0 = false → c = {b with pc := pc slide 63}
  odd : (b.reg 0).toNat.testBit 0 = true →
    c.pc = slide+smallOrderEntry ∧ c.reg 0 = b.sp.toUInt64 ∧ c.reg 30 = (pc slide 55).toUInt64 ∧
      normalize slide c v = pointEntry (resume b v)

variable {disk : Stack} {b : CPU} {sp slide : Nat}

theorem routed (h : Ready disk slide b.mem) (p : Placement sp slide)
    (pos : b.pc = pc slide 52) :
    (fetch b.mem slide b.pc).bind (branch b) =
      some ({b with pc := if (b.reg 0).toNat.testBit 0 then pc slide 53 else pc slide 63},
        (b.reg 0).toNat.testBit 0) := by
  have f : fetch b.mem slide b.pc = some 0x36000160 := by
    rw [pos];exact h.executable validateEntry validate (by decide) 52 (by decide)
  rw [f,Option.bind_some]
  change some ({b with pc := (b.pc + (if (b.reg 0).toNat.testBit 0 then 4 else 44))%size},
    (b.reg 0).toNat.testBit 0) = _
  have := p.fits
  rw [pos]
  cases (b.reg 0).toNat.testBit 0 <;> simp only [Bool.false_eq_true,↓reduceIte]
  · rw [Nat.mod_eq_of_lt (by unfold pc validateEntry size;omega)]
    rfl
  · rw [Nat.mod_eq_of_lt (by unfold pc validateEntry size;omega)]
    rfl

def moved (slide : Nat) (b : CPU) : CPU :=
  {b with pc := pc slide 54,reg := set b.reg 0 b.sp.toUInt64}

theorem moving {a : CPU} (f : fetch a.mem slide a.pc = some 0x910003e0) :
    call slide a = link slide (GuardSave.step a (.addSP 0 0)) := by
  rw [call,f,Option.bind_some,DeployStrictExit.selected rfl]

theorem advanced (b : CPU) (slide : Nat) :
    GuardSave.step {b with pc := pc slide 53} (.addSP 0 0) = moved slide b := rfl

theorem movedTo (h : Ready disk slide b.mem) :
    call slide {b with pc := pc slide 53} = link slide (moved slide b) := by
  have f : fetch b.mem slide (pc slide 53) = some 0x910003e0 :=
    h.executable validateEntry validate (by decide) 53 (by decide)
  rw [moving (a:={b with pc := pc slide 53}) f,advanced]

theorem destination (slide : Nat) :
    GuardControl.target (pc slide 54) 0x960fb406 = slide+smallOrderEntry := by
  have hk : 0x960fb406%2^26 = 0x20fb406 := by decide
  simp only [GuardControl.target,hk,show ¬0x20fb406 < 2^25 by decide,↓reduceIte]
  unfold pc validateEntry smallOrderEntry
  omega

theorem called (h : Ready disk slide b.mem) :
    call slide {b with pc := pc slide 53} = some (invoked slide b) := by
  have g : fetch b.mem slide (pc slide 54) = some 0x960fb406 :=
    h.executable validateEntry validate (by decide) 54 (by decide)
  have eq : pc slide 54+4 = pc slide 55 := by unfold pc;omega
  rw [movedTo h]
  simp only [link,moved,g,Option.bind_some,destination,eq,
    show 0x960fb406 / 2^26 = 37 by decide,↓reduceIte]
  rfl

theorem states {s t : State} (reg : s.g = t.g) (q : s.q = t.q)
    (m : s.mem = t.mem) (c : s.c = t.c) (z : s.z = t.z) (ok : s.ok = t.ok) : s = t := by
  cases s; cases t
  rw [State.mk.injEq]
  exact ⟨reg,q,m,c,z,ok⟩

theorem normalized (p : Placement sp slide) (stk : b.sp = sp+816) (v : Volatile) :
    normalize slide (invoked slide b) v = pointEntry (resume b v) := by
  have lo : top ≤ b.sp := by have := p.low;unfold top;omega
  have arg : b.sp.toUInt64.toNat = b.sp := GuardPowerBytes.repr (by have := p.high;omega)
  have link : (pc slide 55).toUInt64.toNat = pc slide 55 :=
    GuardPowerBytes.repr (by have := p.fits; unfold pc validateEntry; omega)
  have loc : pc slide 55 - slide = site 55 := by unfold pc site;omega
  have addr : b.sp - (b.sp-top) = top := by omega
  have en := (resumed b v).1
  have point := DeployDalekCopy.point _ en.sp en.width
  let s := normalize slide (invoked slide b) v
  let t := pointEntry (resume b v)
  have sw : s.g.size = 32 := frameWidth ..
  have tw : t.g.size = 32 := point.g
  have eq : s.g = t.g := by
    apply Array.ext (sw.trans tw.symm)
    intro i hi hj
    have eq' : s.raw i = t.raw i := by
      rw [show s.raw i = (registers slide (invoked slide b) i).toNat from
        frameRead i (by omega)]
      by_cases special : i = 0 ∨ i = 30 ∨ i = 31
      · rcases special with rfl | rfl | rfl
        · change ((b.sp.toUInt64.toNat - (b.sp-top)).toUInt64).toNat = t.x 0
          rw [arg,addr,point.x0]
          rfl
        · change ((pc slide 55).toUInt64.toNat - slide).toUInt64.toNat = t.x 30
          rw [link,loc,point.lr]
          rfl
        · change (b.sp - (b.sp-top)).toUInt64.toNat = t.sp
          rw [addr,point.sp]
          rfl
      · simp only [not_or] at special
        obtain ⟨a,d,f⟩ := special
        rw [show t.raw i = (resume b v).raw i from point.same i a d]
        simp only [registers,invoked,GuardSave.set,a,d,f,↓reduceIte]
        rw [resume,DeployDalekReturn.other _ _ _ _ (Ne.symm f),frameRead i (by omega)]
    simp only [State.raw,Array.getElem?_eq_getElem hi,Array.getElem?_eq_getElem hj,
      Option.getD_some] at eq'
    exact eq'
  refine states eq point.q.symm ?_ point.c.symm point.z.symm point.ok.symm
  rw [show t.mem = (resume b v).mem from point.mem]
  simp only [normalize,frame,snapshot,invoked,resume,State.base]

theorem executed (h : Ready disk slide b.mem) (p : Placement sp slide)
    (stk : b.sp = sp+816) (pos : b.pc = pc slide 52) (v : Volatile) :
    ∃ c, run slide b = some c ∧ Result slide b c v := by
  rw [run,routed h p pos,Option.bind_some]
  cases bit : (b.reg 0).toNat.testBit 0 with
  | false =>
    exact ⟨_,rfl,rfl,rfl,fun _ _ _ => rfl,fun _ => rfl,fun q => by rw [bit] at q;cases q⟩
  | true =>
    refine ⟨_,called h,rfl,rfl,?_,(fun q => by rw [bit] at q;cases q),
      fun _ => ⟨rfl,rfl,rfl,normalized p stk v⟩⟩
    intro i ne diff
    simp only [invoked,GuardSave.set,ne,diff,↓reduceIte]

#print axioms routed
#print axioms moving
#print axioms advanced
#print axioms movedTo
#print axioms destination
#print axioms called
#print axioms states
#print axioms normalized
#print axioms executed
end Fastpq.Security.DeployPhysicalPoint
