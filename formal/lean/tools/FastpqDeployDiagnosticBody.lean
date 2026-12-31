import FastpqDeployValidatorDecision
import FastpqGuardStatus

/-! Validator 27–63. The two Dalek calls use the existing normal-return
effects on byte memory. The intervening canonical check runs the deployed
callee. Track the option tag, point bytes, status and saved registers.
TODO: relate the responses computed on the two private frames to the
callee writes in the same memory as the validator. -/
namespace Fastpq.Security.DeployDiagnosticBody
open GuardSave (CPU set)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DeployWords (validate validateEntry canonicalEntry decompressEntry smallOrderEntry oneEntry)
open GuardBuffer (Effects Keeps unpack tag flag)
open DeployStrictExit (selected)
set_option maxRecDepth 16384
set_option maxHeartbeats 350000

def pc (slide i : Nat) := slide+validateEntry+4*i
def target (slide i : Nat) := GuardControl.target (pc slide i) validate[i]!
def code : List Nat :=
  GuardCopy.body.take 4 ++ [0x960fb306] ++ GuardCopy.body.drop 5 ++
    [0x94000206,0x36000160,0x910003e0,0x960fb406,0x7100001f,0x52800088,
     0x9a881500,0x14000006,0x52800020,0x14000004,0x52800040,0x14000002,0x52800060]

def Linked (slide : Nat) :=
  (validate.drop 27).take 37 = code ∧ target slide 31 = slide+decompressEntry ∧
    target slide 51 = slide+canonicalEntry ∧ target slide 54 = slide+smallOrderEntry

instance (slide : Nat) : Decidable (Linked slide) := by unfold Linked; infer_instance

theorem sites (slide : Nat) : Linked slide := by
  refine ⟨rfl,?_,?_,?_⟩
  all_goals
    simp only [target,GuardControl.target,pc,validateEntry,decompressEntry,canonicalEntry,
      smallOrderEntry,show validate[31]! = 0x960fb306 from rfl,
      show validate[51]! = 0x94000206 from rfl,show validate[54]! = 0x960fb406 from rfl]
    split <;> omega

def imm (i : Nat) := (validate[i]! / 32 % 65536).toUInt64
def done (slide : Nat) (s : CPU) (x : UInt64) :=
  {s with pc := pc slide 64, reg := set s.reg 0 x}

def measure (e : Effects) (slide : Nat) (s : CPU) :=
  let w := GuardTrace.test e GuardDalek.small s.sp s.mem
  let k := imm 56
  let b := set (set s.reg 30 (pc slide 55).toUInt64) 8 k
  done slide {s with reg := b, mem := GuardBuffer.localBytes e s.sp 54 s.mem}
    (if w = 0 then k+1 else k)

def finish (e : Effects) (slide : Nat) (s : CPU) :=
  if s.pc = pc slide 52 then
    if (s.reg 0).toNat%2 = 0 then some (done slide s (imm 63))
    else some (measure e slide s)
  else none

def args (slide : Nat) (s : CPU) : CPU :=
  ⟨s.sp,target slide 51,set (set s.reg 0 (s.reg 19)) 30 (pc slide 52).toUInt64,
    GuardMove.move s.mem s.sp⟩

def point (e : Effects) (slide : Nat) (s : CPU) :=
  let d := unpack e s.sp (s.reg 19).toNat s.mem
  let x := tag s.sp d
  let t := {s with mem := d,reg := set (set s.reg 30 (pc slide 32).toUInt64) 8 x}
  if x = 0 then some (done slide t (imm 61))
  else (DeployCanonical.run slide (args slide t)).bind (finish e slide)

def run (e : Effects) (slide : Nat) (s : CPU) :=
  if Linked slide then
    if s.pc = pc slide 59 then some (done slide s (imm 59))
    else if s.pc = pc slide 27 ∧ (s.reg 29).toNat = s.sp+384 then
      point e slide s
    else none
  else none

structure Exit (slide : Nat) (s t : CPU) (x : UInt64) : Prop where
  at64 : t.pc = pc slide 64
  stack : t.sp = s.sp
  value : t.reg 0 = x
  regs : ∀ i, 19 ≤ i → i ≤ 29 → t.reg i = s.reg i
  mem : Keeps s.sp s.mem t.mem

theorem ended (slide : Nat) (s : CPU) (k : UInt64) :
    Exit slide s (done slide s k) k := by
  refine ⟨rfl,rfl,rfl,?_,fun _ _ => rfl⟩
  intro i lo _
  simp only [done,GuardSave.set,show i ≠ 0 by omega,↓reduceIte]

theorem measured (e : Effects) (slide : Nat) (s : CPU) :
    Exit slide s (measure e slide s)
      (if GuardTrace.test e GuardDalek.small s.sp s.mem = 0 then 5 else 4) := by
  refine ⟨rfl,rfl,rfl,?_,GuardBuffer.scratch e s.sp 54 s.mem⟩
  intro i lo hi
  simp only [measure,done,GuardSave.set,show i ≠ 0 by omega,show i ≠ 30 by omega,
    show i ≠ 8 by omega,↓reduceIte]

theorem Exit.before {slide : Nat} {s t u : CPU} {x : UInt64} (h : Exit slide t u x)
    (sp : t.sp = s.sp) (reg : ∀ i, 19 ≤ i → i ≤ 29 → t.reg i = s.reg i)
    (mem : Keeps s.sp s.mem t.mem) : Exit slide s u x :=
  ⟨h.at64,h.stack.trans sp,h.value,fun i lo hi => (h.regs i lo hi).trans (reg i lo hi),
    mem.thenKept (by rw [← sp];exact h.mem)⟩

theorem finished (e : Effects) (slide : Nat) (s : CPU) (b : Bool)
    (pos : s.pc = pc slide 52) (val : s.reg 0 = (if b then 1 else 0)) :
    ∃ t, finish e slide s = some t ∧ Exit slide s t
      (if !b then 3 else if GuardTrace.test e GuardDalek.small s.sp s.mem = 0 then 5 else 4) := by
  rw [finish,selected pos,val]
  cases b with
  | false => exact ⟨_,rfl,ended slide s (imm 63)⟩
  | true => exact ⟨_,rfl,measured e slide s⟩

structure Input (slide : Nat) (s : CPU) (key : Bytes) : Prop where
  fp : (s.reg 29).toNat = s.sp+384
  low : 2176 ≤ s.sp
  pages : slide%4096 = 0
  link : pc slide 52 < 2^64
  fits : (s.reg 19).toNat+32 ≤ 2^64
  sep : (s.reg 19).toNat+32 ≤ s.sp-2176 ∨ s.sp+368 ≤ (s.reg 19).toNat
  away : slide+oneEntry+16 ≤ s.sp-2176 ∨ s.sp+368 ≤ slide+oneEntry
  img : get s.mem (slide+oneEntry) 16 = DeployWords.one
  got : get s.mem (s.reg 19).toNat 32 = key

def verdict (e : Effects) (key : Bytes) : UInt64 :=
  if !GuardCanonical.run key then 3 else if GuardStatus.small e key = 0 then 5 else 4

def takePoint (e : Effects) (slide : Nat) (s : CPU) :=
  let d := unpack e s.sp (s.reg 19).toNat s.mem
  let x := tag s.sp d
  args slide {s with mem := d,reg := set (set s.reg 30 (pc slide 32).toUInt64) 8 x}

theorem moved (e : Effects) (slide : Nat) (s : CPU) :
    (takePoint e slide s).mem =
      GuardCopy.copy (unpack e s.sp (s.reg 19).toNat s.mem) s.sp e.vectors :=
  GuardMove.exact_move ..

theorem conserved (e : Effects) (slide : Nat) (s : CPU) :
    Keeps s.sp s.mem (takePoint e slide s).mem := by
  rw [moved]
  exact (GuardBuffer.footprint e s.sp _ s.mem).thenKept fun i hi =>
    GuardCopy.preserved _ _ _ _ (by omega)

theorem measuredPoint (e : Effects) (slide : Nat) (s t : CPU) (key : Bytes)
    (got : get s.mem (s.reg 19).toNat 32 = key)
    (nz : tag s.sp (unpack e s.sp (s.reg 19).toNat s.mem) ≠ 0)
    (kept : ∀ i, s.sp ≤ i → t.mem i = (takePoint e slide s).mem i) :
    GuardTrace.test e GuardDalek.small s.sp t.mem = GuardStatus.small e key := by
  have eq : get t.mem s.sp 160 =
      get (GuardBuffer.canonical e s.sp (unpack e s.sp (s.reg 19).toNat s.mem)) s.sp 160 := by
    unfold GuardBuffer.canonical
    rw [GuardBuffer.localBytes,ReturnSave.clear _ _ _ _ _ _ (Or.inr (Nat.le_refl _))]
    rw [← moved e slide s]
    apply List.map_congr_left
    exact fun i _ => kept _ (by omega)
  simp only [GuardTrace.test,eq,GuardBuffer.coordinates _ _ _ _ nz,got,GuardDalek.small_eq,GuardStatus.small]


variable {slide : Nat} {s : CPU} {key : Bytes}

theorem canonical (e : Effects) (h : Input slide s key) (w : key.length = 32)
    (nz : tag s.sp (unpack e s.sp (s.reg 19).toNat s.mem) ≠ 0) :
    ∃ t, ((DeployCanonical.run slide (takePoint e slide s)).bind (finish e slide)) = some t ∧
      Exit slide s t (verdict e key) := by
  let a := takePoint e slide s
  have ma := conserved e slide s
  have low := h.low
  have away := h.away
  have ret : (a.reg 30).toNat = pc slide 52 := GuardPowerBytes.repr h.link
  obtain ⟨b,hb,sp,pos,val,regs,mem⟩ := DeployCanonical.executed slide a key w
    (sites slide).2.2.1 (show 32 ≤ s.sp by omega) h.fits h.pages
    (show slide+oneEntry+16 ≤ s.sp-32 ∨ s.sp ≤ slide+oneEntry by omega)
    ((GuardBuffer.slice ma _ _ h.away).trans h.img)
    ((GuardBuffer.slice ma _ _ h.sep).trans h.got)
  change b.sp = s.sp at sp
  change ∀ i, i < s.sp-32 ∨ s.sp ≤ i → b.mem i = a.mem i at mem
  obtain ⟨c,hc,res⟩ := finished e slide b _ (pos.trans ret) val
  rw [sp,measuredPoint e slide s b key h.got nz (fun i hi => mem i (.inr hi))] at res
  refine ⟨c,by rw [hb,Option.bind_some,hc],res.before sp ?_ ?_⟩
  · intro i lo hi
    rw [regs i lo]
    simp only [a,takePoint,args,GuardSave.set,show i ≠ 0 by omega,show i ≠ 30 by omega,
      show i ≠ 8 by omega,↓reduceIte]
  · exact ma.thenKept (fun i hi => mem i (by omega))

def tagOf (e : Effects) (sp : Nat) (k : Bytes) := GuardDalekStore.tag (GuardBuffer.flag e sp k)

theorem nonzero (e : Effects) (h : Input slide s key) (w : key.length = 32) :
    ∃ t, point e slide s = some t ∧
      Exit slide s t (if tagOf e s.sp key = 0 then 2 else verdict e key) := by
  let d := unpack e s.sp (s.reg 19).toNat s.mem
  have eq : tag s.sp d = tagOf e s.sp key := (GuardBuffer.loaded e s.sp _ s.mem).trans
    (congrArg (tagOf e s.sp) h.got)
  rw [← eq]
  by_cases z : tag s.sp d = 0
  · let a := {s with mem := d,reg := set (set s.reg 30 (pc slide 32).toUInt64) 8 (tag s.sp d)}
    refine ⟨done slide a 2,?_,?_⟩
    · simp only [point,show tag s.sp (unpack e s.sp (s.reg 19).toNat s.mem) = 0 from z,↓reduceIte]
      change some (done slide {s with mem := d,reg := set (set s.reg 30 (pc slide 32).toUInt64) 8 0}
        (imm 61)) = _
      unfold a
      rw [z]; rfl
    · rw [selected z]
      refine (ended slide a 2).before rfl ?_ (GuardBuffer.footprint e s.sp (s.reg 19).toNat s.mem)
      intro i lo hi
      simp only [a,GuardSave.set,show i ≠ 30 by omega,show i ≠ 8 by omega,↓reduceIte]
  · simp only [z,↓reduceIte]
    unfold point
    simp only [show tag s.sp (unpack e s.sp (s.reg 19).toNat s.mem) ≠ 0 from z,↓reduceIte]
    exact canonical e h w z


theorem executed (e : Effects) (h : Input slide s key) (w : key.length = 32)
    (pos : s.pc = pc slide (if key.all (· == 0) then 59 else 27)) :
    ∃ t, run e slide s = some t ∧ Exit slide s t
      (GuardDecision.status false (key.all (· == 0)) (tagOf e s.sp key)
        (GuardCanonical.run key) (GuardStatus.small e key)) := by
  rw [run,selected (sites slide)]
  cases z : key.all (· == 0) with
  | true =>
    rw [z] at pos
    rw [selected (show s.pc = pc slide 59 from pos)]
    exact ⟨_,rfl,ended slide s (imm 59)⟩
  | false =>
    rw [z] at pos
    have start : s.pc = pc slide 27 := pos
    simp only [↓reduceIte,start,h.fp,and_self,show pc slide 27 ≠ pc slide 59 by unfold pc;omega]
    exact nonzero e h w

#print axioms sites
#print axioms finished
#print axioms moved
#print axioms measuredPoint
#print axioms canonical
#print axioms nonzero
#print axioms executed
end Fastpq.Security.DeployDiagnosticBody
