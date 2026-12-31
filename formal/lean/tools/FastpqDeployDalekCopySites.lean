import FastpqDeployDalekCopy

/-! Validator words 32–33 and 52–54. The Dalek arithmetic decoder
does not dispatch the validator's CBZ X8 and TBZ W0,#0. Resolve those
two branch forms here and use the existing machine for LDR and ADD. -/
namespace Fastpq.Security.DeployDalekCopy
open DeployDalekMachine (State size load sext)
open DeployDalekMemory (loadValue)
open DeployDalekCalls (top tag next noneLeft)
open DeployDalekReturn (sized other changed)
open DeployWords (validate validateEntry smallOrderEntry)
set_option maxHeartbeats 400000
set_option maxRecDepth 14000

def site (i : Nat) := validateEntry+4*i
def tagged (s : State) := next noneLeft (site 32) validate[32]! s

def cbz (pc w : Nat) (s : State) : Option Nat :=
  if w >>> 24 = 0xb4 then
    some (if s.x (w%32) = 0 then (pc+sext ((w >>> 5)%2^19) 19*4)%size else (pc+4)%size)
  else none

def tbz (pc w : Nat) (s : State) : Option Nat :=
  if w >>> 24 = 0x36 then
    some (if (s.x (w%32)).testBit ((w >>> 19)%32) then (pc+4)%size
      else (pc+sext ((w >>> 5)%2^14) 14*4)%size)
  else none

def afterTag (s : State) := cbz (site 33) validate[33]! (tagged s)
def afterCanonical (s : State) := tbz (site 52) validate[52]! s

theorem tagWidth (s : State) : tag s < size := by
  have b := (CompactFields.write_little (DeployDalekMachine.bytes s.mem (top+168) 8)).2
  rw [width] at b
  rw [tag,loadValue]
  exact b

theorem tagLoaded (s : State) (sp : s.sp = top)
    (init : (load s.mem (top+168) 8).2 = true) : tagged s = s.base 8 (tag s) := by
  have eq : tagged s = DeployDalekMachine.access s true ((s.sp+168)%size) 8 8 := by
    have dec : DeployDalekDecode.decode validate[32]! = .loadStore 8 false := rfl
    rw [tagged,next,dec]
    change DeployDalekMachine.single s validate[32]! 8 false = _
    unfold DeployDalekMachine.single
    simp only [Bool.false_eq_true,↓reduceIte,
      show DeployDalekDecode.reg validate[32]! 5 = 31 from rfl,
      show DeployDalekDecode.reg validate[32]! 0 = 8 from rfl,
      show (validate[32]! >>> 10)%4096*8 = 168 from rfl,
      show (validate[32]!).testBit 22 = true from rfl,State.sp]
  rw [eq,sp,Nat.mod_eq_of_lt (by decide : top+168 < size)]
  simp [DeployDalekMachine.access,init,State.check,State.put,tag]

theorem tagRoute (s : State) (sp : s.sp = top) (g : s.g.size = 32)
    (init : (load s.mem (top+168) 8).2 = true) :
    afterTag s = some (if tag s = 0 then site 61 else site 34) := by
  have val : (tagged s).x 8 = tag s := by
    rw [tagLoaded _ sp init]
    exact (changed s 8 _ (by omega)).trans (Nat.mod_eq_of_lt (tagWidth s))
  simp only [afterTag,cbz,show validate[33]! >>> 24 = 0xb4 from rfl,↓reduceIte,
    show validate[33]!%32 = 8 from rfl,val,
    show (site 33+sext ((validate[33]! >>> 5)%2^19) 19*4)%size = site 61 from rfl,
    show (site 33+4)%size = site 34 from rfl]

theorem canonicalRoute (s : State) :
    afterCanonical s = some (if (s.x 0).testBit 0 then site 53 else site 63) := by
  simp only [afterCanonical,tbz,show validate[52]! >>> 24 = 0x36 from rfl,↓reduceIte,
    show validate[52]!%32 = 0 from rfl,show (validate[52]! >>> 19)%32 = 0 from rfl,
    show (site 52+sext ((validate[52]! >>> 5)%2^14) 14*4)%size = site 63 from rfl,
    show (site 52+4)%size = site 53 from rfl]

def link (i : Nat) (s : State) :=
  if validate[i]! >>> 26 == 37 then s.put 30 (site i+4) else s

def pointEntry (s : State) := link 54 (next noneLeft (site 53) validate[53]! s)

theorem pointWord : DeployDalekDecode.decode validate[54]! = .bl ∧
    validate[54]! >>> 26 = 37 ∧
    GuardControl.target (site 54) validate[54]! = smallOrderEntry := ⟨rfl,rfl,rfl⟩

theorem pointSetup (s : State) (sp : s.sp = top) :
    pointEntry s = (s.base 0 top).put 30 (site 55) := by
  have mov : next noneLeft (site 53) validate[53]! s = s.base 0 s.sp := by rfl
  simp only [pointEntry,link,mov,sp,pointWord.2.1,beq_self_eq_true,↓reduceIte,
    show site 54+4 = site 55 from rfl]

structure Point (s t : State) : Prop where
  ok : t.ok = s.ok
  sp : t.sp = top
  g : t.g.size = 32
  q : t.q = s.q
  mem : t.mem = s.mem
  x0 : t.x 0 = top
  lr : t.x 30 = site 55
  same : ∀ i, i ≠ 0 → i ≠ 30 → t.raw i = s.raw i
  c : t.c = s.c
  z : t.z = s.z
  bounded : Bounded s → Bounded t

theorem point (s : State) (sp : s.sp = top) (g : s.g.size = 32) :
    Point s (pointEntry s) := by
  rw [pointSetup _ sp]
  have count : (s.base 0 top).g.size = 32 := (sized s 0 top).trans g
  have same (i : Nat) (h : i ≠ 30) :=
    other (s.base 0 top) 30 i (site 55) (Ne.symm h)
  refine ⟨rfl,(same 31 (by decide)).trans ((other s 0 31 top (by decide)).trans sp),
    (sized (s.base 0 top) 30 (site 55)).trans count,rfl,rfl,?_,?_,?_,rfl,rfl,
    fun h => (h.base 0 top).put 30 (site 55)⟩
  · exact (same 0 (by decide)).trans ((changed s 0 top (by omega)).trans (by rfl))
  · exact (changed (s.base 0 top) 30 (site 55) (by omega)).trans (by rfl)
  · exact fun i a b => (same i b).trans (other s 0 i top (Ne.symm a))

#print axioms tagLoaded
#print axioms tagRoute
#print axioms canonicalRoute
#print axioms point
end Fastpq.Security.DeployDalekCopy
