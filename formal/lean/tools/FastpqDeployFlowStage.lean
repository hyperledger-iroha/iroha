import FastpqDeployFileSession

/-! The deployed validator stages the external key at FP−48. Execute
the paired vector transfers on the caller's memory and fetch each
instruction from that memory, including the three words after the store.
Translate the actual SP, FP, arguments and return address only when
entering the decompressor's local machine. -/
namespace Fastpq.Security.DeployFlowStage
open DeployMapped (Placement Argument)
open DeployDiagnosticBody (pc)
open DeployDalekCaller (Volatile frame snapshot stagedBank beginCall)
open DeployDalekCalls (top)
open DeployWords (validate validateEntry decompressEntry)
open DeployFile (fetch Ready)
open DecoderRefinement (little writeLE)
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
set_option maxRecDepth 20000
set_option maxHeartbeats 175000

structure Machine where
  cpu : CPU
  vol : Volatile

def lane (m : Stack) (i : Nat) := little (get m i 16)

def pair (a : CPU) (v : Volatile) : Volatile :=
  let p := (a.reg 19).toNat
  { v with
    vectors := (v.vectors.setIfInBounds 0 (lane a.mem p)).setIfInBounds 1 (lane a.mem (p+16))
    width := by simp only [Array.size_setIfInBounds,v.width] }

def spill (a : CPU) (v : Volatile) : Stack :=
  let p := (a.reg 29).toNat-48
  put (put a.mem p (writeLE 16 (v.vectors[0]?.getD 0))) (p+16) (writeLE 16 (v.vectors[1]?.getD 0))

/-- The four fixed register forms and signed branch displacement in
the call sequence. Only perform a load or store if its full range fits. -/
def applyWord (w : Nat) (a : CPU) (v : Volatile) : Option Machine :=
  let b := { a with pc := a.pc+4 }
  if w = 0xad400660 then
    if (a.reg 19).toNat+32 ≤ 2^64 then some ⟨b,pair a v⟩ else none
  else if w = 0xad3e87a0 then
    if 48 ≤ (a.reg 29).toNat then some ⟨{ b with mem := spill a v },v⟩ else none
  else if w = 0x9102a3e8 then some ⟨{ b with reg := set a.reg 8 (a.sp+168).toUInt64 },v⟩
  else if w = 0xd100c3a0 then some ⟨{ b with reg := set a.reg 0 (a.reg 29-48) },v⟩
  else if w / 2^26 = 37 then
    some ⟨{ b with pc := GuardControl.target a.pc w, reg := set a.reg 30 b.pc.toUInt64 },v⟩
  else none

def step (slide : Nat) (t : Machine) :=
  (fetch t.cpu.mem slide t.cpu.pc).bind fun w => applyWord w t.cpu t.vol

def run (slide : Nat) (a : CPU) (v : Volatile) :=
  (List.range 5).foldlM (fun t _ => step slide t) (Machine.mk a v)

def regs (slide : Nat) (a : CPU) :=
  set (set (set a.reg 8 (a.sp+168).toUInt64) 0 (a.reg 29-48)) 30 (pc slide 32).toUInt64

def invoked (slide : Nat) (a : CPU) (v : Volatile) : Machine :=
  ⟨⟨a.sp,slide+decompressEntry,regs slide a,GuardCopy.stage a.mem a.sp (a.reg 19).toNat⟩,pair a v⟩

variable {disk m : Stack} {sp slide : Nat} {a : CPU} {k : Bytes}

theorem halves (a : CPU) (v : Volatile) :
    let p := (a.reg 19).toNat
    (pair a v).vectors[0]?.getD 0 = lane a.mem p ∧
    (pair a v).vectors[1]?.getD 0 = lane a.mem (p+16) ∧
    ∀ i, 2 ≤ i → (pair a v).vectors[i]? = v.vectors[i]? := by
  refine ⟨?_,?_,fun i hi => ?_⟩
  all_goals simp [pair,v.width]
  simp only [Array.getElem?_setIfInBounds_ne (by omega : 1 ≠ i),
    Array.getElem?_setIfInBounds_ne (by omega : 0 ≠ i)]

theorem stored (a : CPU) (v : Volatile) (fp : (a.reg 29).toNat = a.sp+384) :
    spill a (pair a v) = GuardCopy.stage a.mem a.sp (a.reg 19).toNat := by
  have pack (p : Nat) : writeLE 16 (lane a.mem p) = get a.mem p 16 := by
    have eq := (CompactFields.write_little (get a.mem p 16)).1
    rw [KeyStoreOps.width] at eq
    exact eq
  rw [spill,fp,(halves a v).1,(halves a v).2.1,pack,pack]
  rfl

def Stable (m : Stack) (sp : Nat) (s : Stack) :=
  ∀ i, i < sp-1360 ∨ sp+1216 ≤ i → s i = m i

theorem writeStable {s : Stack} (mem : Stable m sp s) {ptr : Nat} :
    Stable m sp (GuardCopy.stage s (sp+816) ptr) := by
  rw [(GuardCopy.arguments ..).2.2.1]
  intro i hi
  exact (WideStack.outside _ _ _ _ (by rw [KeyStoreOps.width];omega)).trans (mem i hi)

theorem instruction (h : Ready disk slide m) (p : Placement sp slide)
    {s : Stack} (mem : Stable m sp s) (i : Nat) (hi : i < validate.length) :
    fetch s slide (pc slide i) = some validate[i] := by
  have eq := h.executable validateEntry validate (by decide) i hi
  have same : get s (pc slide i) 4 = get m (pc slide i) 4 := by
    apply List.map_congr_left
    intro j hj
    have := List.mem_range.mp hj
    have := p.apart
    rw [show validate.length = 68 by rfl] at hi
    exact mem _ (by unfold pc validateEntry;omega)
  unfold fetch
  rw [same]
  exact eq

theorem five {t u w x y z : Machine} (a : step slide t = some u)
    (b : step slide u = some w) (c : step slide w = some x)
    (d : step slide x = some y) (e : step slide y = some z) :
    (List.range 5).foldlM (fun q _ => step slide q) t = some z := by
  simp only [show List.range 5 = [0,1,2,3,4] from rfl,List.foldlM_cons,
    a,b,c,d,e,Option.bind_eq_bind,Option.bind_some]
  rfl

theorem word {v : Volatile} {w : Nat}
    (eq : fetch a.mem slide a.pc = some w) :
    step slide ⟨a,v⟩ = applyWord w a v := by
  simp only [step,eq,Option.bind_some]

theorem executed (h : Ready disk slide m) (p : Placement sp slide)
    (pos : a.pc = pc slide 27) (stk : a.sp = sp+816)
    (mem : Stable m sp a.mem) (fp : (a.reg 29).toNat = a.sp+384)
    (fits : (a.reg 19).toNat+32 ≤ 2^64) (v : Volatile) :
    run slide a v = some (invoked slide a v) := by
  let q := pair a v
  let buf := GuardCopy.stage a.mem a.sp (a.reg 19).toNat
  let b : CPU := {a with pc := pc slide 28}
  let c : CPU := {a with pc := pc slide 29,mem := buf}
  let d : CPU := {c with pc := pc slide 30,reg := set a.reg 8 (a.sp+168).toUInt64}
  let e : CPU := {d with pc := pc slide 31,reg := set d.reg 0 (a.reg 29-48)}
  have eq : Stable m sp buf := by rw [show buf = GuardCopy.stage a.mem (sp+816) _ by rw [← stk]];exact writeStable mem
  have s₁ : step slide ⟨a,v⟩ = some ⟨b,q⟩ := by
    have f : fetch a.mem slide a.pc = some 0xad400660 := by
      rw [pos];exact instruction h p mem 27 (by decide)
    have next : a.pc + 4 = pc slide 28 := by rw [pos];rfl
    rw [word f]
    simp only [applyWord,fits,next,↓reduceIte]
    rfl
  have s₂ : step slide ⟨b,q⟩ = some ⟨c,q⟩ := by
    have f : fetch b.mem slide b.pc = some 0xad3e87a0 := instruction h p mem 28 (by decide)
    have fit : 48 ≤ (b.reg 29).toNat := by change 48 ≤ (a.reg 29).toNat;omega
    have out : spill b q = buf := stored a v fp
    rw [word f]
    simp only [applyWord,fit,out,Nat.reduceEqDiff,↓reduceIte]
    rfl
  have s₃ : step slide ⟨c,q⟩ = some ⟨d,q⟩ := by
    have f : fetch c.mem slide c.pc = some 0x9102a3e8 := instruction h p eq 29 (by decide)
    rw [word f]; rfl
  have s₄ : step slide ⟨d,q⟩ = some ⟨e,q⟩ := by
    have f : fetch d.mem slide d.pc = some 0xd100c3a0 := instruction h p eq 30 (by decide)
    rw [word f]; rfl
  have s₅ : step slide ⟨e,q⟩ = some (invoked slide a v) := by
    have f : fetch e.mem slide e.pc = some 0x960fb306 := instruction h p eq 31 (by decide)
    have dest : GuardControl.target e.pc 0x960fb306 = slide+decompressEntry :=
      (DeployDiagnosticBody.sites slide).2.1
    rw [word f]
    simp only [applyWord,dest,Nat.reduceEqDiff,↓reduceIte,show 0x960fb306 / 2^26 = 37 by decide]
    rfl
  exact five s₁ s₂ s₃ s₄ s₅

def localRegs (slide : Nat) (b : CPU) : Bank := fun i =>
  if i = 0 ∨ i = 8 ∨ i = 29 then ((b.reg i).toNat - (b.sp-top)).toUInt64
  else if i = 30 then ((b.reg i).toNat - slide).toUInt64
  else if i = 31 then (b.sp - (b.sp-top)).toUInt64
  else b.reg i

def normalize (slide : Nat) (t : Machine) :=
  frame (localRegs slide t.cpu) (snapshot t.cpu) t.vol.vectors t.vol.c t.vol.z

structure AtEntry (slide : Nat) (a : CPU) (v : Volatile) (t : Machine) : Prop where
  destination : t.cpu.pc = slide+decompressEntry
  link : (t.cpu.reg 30).toNat = pc slide 32
  sp : t.cpu.sp = a.sp
  input : (t.cpu.reg 0).toNat = a.sp+336
  result : (t.cpu.reg 8).toNat = a.sp+168
  saved : ∀ i, i ≠ 0 → i ≠ 8 → i ≠ 30 → t.cpu.reg i = a.reg i
  memory : t.cpu.mem = put a.mem (a.sp+336) (get a.mem (a.reg 19).toNat 32)
  vectors : t.vol = pair a v
  lo : t.vol.vectors[0]?.getD 0 = lane a.mem (a.reg 19).toNat
  hi : t.vol.vectors[1]?.getD 0 = lane a.mem ((a.reg 19).toNat+16)
  same : ∀ i, 2 ≤ i → t.vol.vectors[i]? = v.vectors[i]?
  localState : normalize slide t = beginCall a (pair a v).vectors v.c v.z

theorem entered (p : Placement sp slide) (stk : a.sp = sp+816)
    (fp : (a.reg 29).toNat = a.sp+384) (v : Volatile) :
    AtEntry slide a v (invoked slide a v) := by
  have low : top ≤ a.sp := by have := p.low;unfold top;omega
  have r₀ : (regs slide a 0).toNat = a.sp+336 := by
    change (a.reg 29-48).toNat = _
    rw [UInt64.toNat_sub,fp]
    change (2^64 - 48 + (a.sp+384))%2^64 = _
    have := p.high
    omega
  have r₈ : (regs slide a 8).toNat = a.sp+168 := GuardPowerBytes.repr (by have := p.high;omega)
  have r₃₀ : (regs slide a 30).toNat = pc slide 32 := by
    have := p.fits
    exact GuardPowerBytes.repr (by unfold pc validateEntry;omega)
  have saved (i : Nat) (a₀ : i ≠ 0) (a₈ : i ≠ 8) (a₃₀ : i ≠ 30) : regs slide a i = a.reg i := by
    simp only [regs,GuardSave.set,a₀,a₈,a₃₀,↓reduceIte]
  have bank : localRegs slide (invoked slide a v).cpu = stagedBank a.reg := by
    funext i
    have at29 : (regs slide a 29).toNat = a.sp+384 := by
      rw [saved 29 (by decide) (by decide) (by decide),fp]
    by_cases bit : i = 0 ∨ i = 8 ∨ i = 29 ∨ i = 30 ∨ i = 31
    · rcases bit with rfl|rfl|rfl|rfl|rfl
      all_goals simp only [localRegs,invoked,stagedBank,Nat.reduceEqDiff,or_true,true_or,or_self,
          ↓reduceIte,r₀,r₈,r₃₀,at29]
      all_goals apply congrArg Nat.toUInt64
      all_goals try unfold DeployDalekCopy.site pc
      all_goals omega
    · simp only [not_or] at bit
      simp only [localRegs,invoked,stagedBank,bit.1,bit.2.1,bit.2.2.1,bit.2.2.2.1,bit.2.2.2.2,
        saved i bit.1 bit.2.1 bit.2.2.2.1,or_self,↓reduceIte]
  exact ⟨rfl,r₃₀,rfl,r₀,r₈,saved,(GuardCopy.arguments ..).2.2.1,rfl,(halves a v).1,
    (halves a v).2.1,(halves a v).2.2,by rw [normalize,bank];rfl⟩


#print axioms halves
#print axioms stored
#print axioms writeStable
#print axioms instruction
#print axioms five
#print axioms word
#print axioms executed
#print axioms entered
end Fastpq.Security.DeployFlowStage
