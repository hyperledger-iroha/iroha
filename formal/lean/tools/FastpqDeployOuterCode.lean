import FastpqDeployFlowCaller

/-! At the caller's successful result branch MOVZ W8 and STRB emit
the one-byte discriminant through X19. Read the next CBZ in the changed
memory, using X23 as a 64-bit register and a signed word displacement. -/
namespace Fastpq.Security.DeployFlow.Outer
open GuardSave (CPU Bank set Op)
open WideStack (Stack put get)
open DeployFile (instructions)
open DeployConsumer (Image)
open DeployVerify (contents readCode)
set_option maxHeartbeats 800000
set_option maxRecDepth 26000

def entry : Nat := 0x101996448
def writeCode : List Nat := [0x52801fe8,0x39000268]
def testCode : List Nat := [0xb4ffebb7]
def callCode : List Nat := [0xaa1503e0,0x9589ef06]
def exitCode : List Nat :=
  [0xa9567bfd,0xa9554ff4,0xa95457f6,0xa9535ff8,0xa9526ffc,0x9105c3ff,0xd65f03c0]

def check (disk : Stack) :=
  Caller.check disk && contents disk entry writeCode &&
    contents disk 0x101996450 testCode && contents disk 0x101996454 callCode &&
    contents disk 0x1019961c4 exitCode

def callOps : List Op := [.mov 0 21,.call 0x627bc18]
def exitOps : List Op :=
  [.ldp 29 30 352,.ldp 20 19 336,.ldp 22 21 320,.ldp 24 23 304,
   .ldp 28 27 288,.addSP 31 368,.ret 30]

theorem decoded : callCode.mapM GuardSave.decode = some callOps ∧
    exitCode.mapM GuardSave.decode = some exitOps := ⟨rfl,rfl⟩

variable {s h : Nat} {disk m : Stack} {a : CPU}

theorem base (ok : check disk = true) : Caller.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1

theorem fetched (ok : check disk = true) (img : Image disk m h s) :
    instructions m s (s+entry) 2 = some writeCode ∧
    instructions m s (s+0x101996450) 1 = some testCode ∧
    instructions m s (s+0x101996454) 2 = some callCode ∧
    instructions m s (s+0x1019961c4) 7 = some exitCode := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

/-- Unshifted MOVZ Wd, then STRB Wd,[Xn,#imm12] with a register base. -/
def emit (a : CPU) (mov str : Nat) : Option CPU :=
  let d := mov%32
  let n := str/32%32
  let r := set a.reg d (mov/32%65536).toUInt64
  let dst := (r n).toNat + str/1024%4096
  if mov/2^21 = 0x52800000/2^21 ∧ d < 31 ∧ str/2^22 = 0x39000000/2^22 ∧
      str%32 = d ∧ n < 31 ∧ dst < 2^64 then
    some ⟨a.sp,a.pc+8,r,put a.mem dst [(r d).toUInt8]⟩
  else none

def store (s : Nat) (a : CPU) : Option CPU := do
  let [mov,str] ← instructions a.mem s a.pc 2 | none
  emit a mov str

def written (a : CPU) : CPU :=
  ⟨a.sp,a.pc+8,set a.reg 8 255,put a.mem (a.reg 19).toNat [255]⟩

/-- The flag reports whether CBZ took the branch. -/
def cbz (a : CPU) (w : Nat) : Option (Bool × CPU) :=
  let rt := w%32
  if w/2^24 = 0xb4 ∧ rt < 31 then
    let dst := (a.pc+4*DeployDalekMachine.sext (w/32%2^19) 19)%2^64
    let take := decide (a.reg rt = 0)
    some (take,{a with pc := if take then dst else (a.pc+4)%2^64})
  else none

def route (s : Nat) (a : CPU) : Option (Bool × CPU) := do
  let [w] ← instructions a.mem s a.pc 1 | none
  cbz a w

theorem store_eq (ok : check disk = true) (img : Image disk a.mem h s)
    (pos : a.pc = s+entry) : store s a = some (written a) := by
  unfold store
  rw [pos,(fetched ok img).1]
  change emit a 0x52801fe8 0x39000268 = _
  unfold emit
  dsimp only
  split
  · rfl
  · rename_i no
    exact (no ⟨rfl,by decide,rfl,rfl,by decide,(a.reg 19).toNat_lt⟩).elim

theorem route_eq (ok : check disk = true) (img : Image disk a.mem h s)
    (pos : a.pc = s+0x101996450) :
    route s a = some (decide (a.reg 23 = 0),
      {a with pc := if a.reg 23 = 0 then s+0x1019961c4 else s+0x101996454}) := by
  unfold route
  rw [pos,(fetched ok img).2.1]
  change some (decide (a.reg 23 = 0),
    {a with pc := if decide (a.reg 23 = 0) then
      (a.pc+4*(2^64-163))%2^64 else (a.pc+4)%2^64}) = _
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have jump : (a.pc+4*(2^64-163))%2^64 = s+0x1019961c4 := by omega
  have fall : (a.pc+4)%2^64 = s+0x101996454 := by omega
  simp only [jump,fall,decide_eq_true_eq]

#print axioms decoded
#print axioms base
#print axioms fetched
#print axioms store_eq
#print axioms route_eq
end Fastpq.Security.DeployFlow.Outer
