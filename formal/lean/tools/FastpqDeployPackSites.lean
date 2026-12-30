import FastpqDeployStrictTail

/-! Instructions 475–481 of the arm64 node's strict check.
The right operand comes from a page-relative literal in the image.
The low twelve bits come from ADD, independently of the stack address. -/
namespace Fastpq.Security.DeployPackSites
open StrictField (Fp)
open GuardSave (Bank CPU set)
open WideStack (Stack get)
open DeployStrictTail (pc)
open DeployWords (strict strictEntry unitEntry toBytesEntry)
open GuardPowerBytes (repr)
set_option maxRecDepth 24576
set_option maxHeartbeats 180000

/-- Bounds shared by the two serializer calls. A slide preserves the
in-page address. The literal is outside the entire stack workspace. -/
structure Layout (sp slide : Nat) : Prop where
  low : 512 ≤ sp
  room : sp+816 < 2^64
  aligned : slide%4096 = 0
  valid : slide+unitEntry+40 ≤ 2^64
  sep : slide+unitEntry+40 ≤ sp-512 ∨ sp+816 ≤ slide+unitEntry

theorem Layout.code {sp slide} (h : Layout sp slide) :
    slide+DeployWords.productEntry+520 < 2^64 ∧ slide+toBytesEntry+420 ≤ 2^64 ∧
    pc slide 501 < 2^64 := by
  have v := h.valid
  unfold unitEntry at v
  unfold pc strictEntry toBytesEntry DeployWords.productEntry
  omega

def Mapped (slide : Nat) (s : Stack) : Prop := get s (slide+unitEntry) 40 = DeployWords.unit

theorem literal : DeployWords.unit = GuardPre.bytes GuardConstants.unit := by rfl

theorem Mapped.read {slide s} (h : Mapped slide s) :
    GuardPre.read s (slide+unitEntry) = some GuardConstants.unit := by
  rw [GuardPre.read,h,literal,GuardPre.roundtrip]

theorem Mapped.preserved {slide sp s t} (h : Mapped slide s) (a : Layout sp slide)
    (eq : ∀ i, i < sp-512 ∨ sp+720 ≤ i → t i = s i) : Mapped slide t := by
  refine Eq.trans ?_ h
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  have := a.sep
  exact eq _ (by omega)

inductive Op where
  | call (op : GuardPowerCaller.Op)
  | adrp (d delta : Nat)
  | add (d n k : Nat)

/-- Only the nonnegative ADRP form occurs here. ADD is 64-bit, unshifted.
The range checks exclude writing SP or reading it as an integer register. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  if w/2^31 = 1 ∧ w/2^24%32 = 16 ∧ w/2^23%2 = 0 ∧ d < 31 then
    some (.adrp d (w/2^29%4+4*(w/32%2^19)))
  else if w/2^22 = 0x244 ∧ d < 31 ∧ n < 31 then some (.add d n (w/1024%4096))
  else (GuardPowerCaller.decode w).map Op.call

def step (s : CPU) : Op → CPU
  | .call op => GuardPowerCaller.step s op
  | .adrp d k => {s with pc := s.pc+4,reg := set s.reg d ((s.pc/4096+k)*4096).toUInt64}
  | .add d n k => {s with pc := s.pc+4,reg := set s.reg d (s.reg n+k.toUInt64)}

def code (i n : Nat) := ((strict.drop i).take n).mapM decode
def issue (i n : Nat) (s : CPU) := (code i n).map fun ops => ops.foldl step s

theorem sites :
    code 475 3 = some [.call (.sub 0 128),.call (.sub 1 216),.call (.bl (4*0x45aa))] ∧
    code 478 4 = some [.adrp 1 50614,.add 1 1 2400,.call (.add 0 336),
      .call (.bl (4*0x45a6))] := ⟨rfl,rfl⟩

theorem pages (slide : Nat) (aligned : slide%4096 = 0) :
    (pc slide 478/4096+50614)*4096+2400 = slide+unitEntry := by
  unfold pc strictEntry unitEntry
  omega

def args (r : Bank) (d p link : Nat) :=
  set (set (set r 0 d.toUInt64) 1 p.toUInt64) 30 link.toUInt64

theorem pointers (r : Bank) (d p link : Nat) (a : d < 2^64) (b : p < 2^64) (c : link < 2^64) :
    (args r d p link 0).toNat = d ∧ (args r d p link 1).toNat = p ∧
    (args r d p link 30).toNat = link ∧ GuardPowerSteps.Kept r (args r d p link) := by
  refine ⟨repr a,repr b,repr c,?_⟩
  intro i hi ne
  simp only [args,GuardSave.set,ne,show i ≠ 0 by omega,show i ≠ 1 by omega,↓reduceIte]

theorem first (t : CPU) (sp slide : Nat) (stk : t.sp = sp) (pos : t.pc = pc slide 475)
    (fp : t.reg 29 = (sp+800).toUInt64) :
    issue 475 3 t =
      some ⟨sp,slide+toBytesEntry,args t.reg (sp+672) (sp+584) (pc slide 478),t.mem⟩ := by
  rw [issue,sites.1]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardPowerCaller.step,
    GuardSave.step,GuardPowerFrame.subStep,stk,pos]
  have k (v) : set t.reg 0 v 29 = (sp+800).toUInt64 := fp
  rw [k,fp,DeployStrictTail.sub (sp+672) 128,DeployStrictTail.sub (sp+584) 216]
  simp only [args,pc,strictEntry,toBytesEntry,Nat.add_assoc]

theorem replace (r : Bank) (a b d link : UInt64) :
    set (set (set (set r 1 a) 1 b) 0 d) 30 link =
      set (set (set r 0 d) 1 b) 30 link := by
  funext i
  simp only [GuardSave.set]
  split <;> first | rfl | split <;> first | rfl | split <;> first | rfl | omega

theorem second (t : CPU) (sp slide : Nat) (stk : t.sp = sp) (pos : t.pc = pc slide 478)
    (aligned : slide%4096 = 0) :
    issue 478 4 t =
      some ⟨sp,slide+toBytesEntry,args t.reg (sp+336) (slide+unitEntry) (pc slide 482),t.mem⟩ := by
  rw [issue,sites.2]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardPowerCaller.step,
    GuardSave.step,stk,pos,show (0:Nat) ≠ 31 by decide,↓reduceIte]
  have k (v) : set t.reg 1 v 1 = v := rfl
  have v : ((pc slide 478/4096+50614)*4096).toUInt64 + (2400 : Nat).toUInt64 =
      (slide+unitEntry).toUInt64 := by
    rw [← pages slide aligned]
    exact (UInt64.ofNat_add _ _).symm
  rw [k,v,replace]
  simp only [args,pc,strictEntry,toBytesEntry,Nat.add_assoc]

#print axioms literal
#print axioms sites
#print axioms first
#print axioms second
end Fastpq.Security.DeployPackSites
