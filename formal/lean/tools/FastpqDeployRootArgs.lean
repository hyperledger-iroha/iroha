import FastpqGuardPowerCopy
import FastpqGuardLeafSite

/-! Root words 13 to 24 of the linked image. The first three words
form the product arguments. On return, four words copy the product
to SP+80. The final four pass two stack pointers and a count of one
to the square helper. Callee effects belong to the enclosing run. -/
namespace Fastpq.Security.DeployRootArgs
open GuardSave (Bank CPU set)
open WideStack (Stack get put)
open GuardLeafSite (Op)
open DeployWords (root rootEntry productEntry squareNEntry)
open ChallengeStack (word)
set_option maxRecDepth 16384
set_option maxHeartbeats 500000

def mulPC (slide : Nat) := slide+rootEntry+4*16
def mulResume (slide : Nat) := slide+rootEntry+4*17
def sqPC (slide : Nat) := slide+rootEntry+4*24
def sqResume (slide : Nat) := slide+rootEntry+4*25

def mulOps : List Op := [.stack 8 0,.stack 0 40,.mov 1 20]
def sqOps : List Op := [.stack 0 40,.stack 1 80,.imm 2 1]

def copyCode := (root.drop 17).take 4
def copyPlan : GuardPowerCopy.Plan :=
  ⟨.plus 31 0,.plus 31 80,.plus 31 32,.plus 31 112⟩

structure Instructions : Prop where
  mul : GuardLeafSite.decode root .candidate = some (mulOps,0x94008fb3)
  movement : GuardPowerCopy.decode copyCode = some copyPlan
  square : GuardLeafSite.decode root .square = some (sqOps,0x940044cc)

theorem sites : Instructions := ⟨rfl,rfl,rfl⟩

theorem links (slide : Nat) :
    mulPC slide = slide+0x107cef674 ∧ mulResume slide = slide+0x107cef678 ∧
    sqPC slide = slide+0x107cef694 ∧ sqResume slide = slide+0x107cef698 ∧
    GuardControl.target (mulPC slide) 0x94008fb3 = slide+productEntry ∧
    GuardControl.target (sqPC slide) 0x940044cc = slide+squareNEntry := by
  simp only [mulPC,mulResume,sqPC,sqResume,Nat.add_assoc]
  rw [GuardControl.shifted slide (rootEntry+4*16) 0x94008fb3 (by decide),
    GuardControl.shifted slide (rootEntry+4*24) 0x940044cc (by decide)]
  exact ⟨rfl,rfl,rfl,rfl,rfl,rfl⟩

/-- Only these register forms are needed. Caller SP is already absolute.
The immediate comes from MOVZ W2 and therefore zero-extends. -/
def setup (sp : Nat) (r : Bank) : Op → Option Bank
  | .stack d n => some (set r d (sp+n).toUInt64)
  | .mov d i => some (set r d (r i))
  | .imm d n => some (set r d n.toUInt64)
  | _ => none

def issue (s : Stack) (sp slide : Nat) (r : Bank) (site : GuardLeafSite.Site) : Option CPU := do
  let (ops,w) ← GuardLeafSite.decode root site
  let t ← ops.foldlM (setup sp) r
  let pc := slide+rootEntry+4*GuardLeafSite.index site
  return ⟨sp,GuardControl.target pc w,set t 30 (pc+4).toUInt64,s⟩

def mulCall (s : Stack) (sp slide : Nat) (r : Bank) := issue s sp slide r .candidate
def sqCall (s : Stack) (sp slide : Nat) (r : Bank) := issue s sp slide r .square

def mulArgs (r : Bank) (sp slide : Nat) : Bank :=
  let a := set (set r 8 sp.toUInt64) 0 (sp+40).toUInt64
  set (set a 1 (r 20)) 30 (mulResume slide).toUInt64

def sqArgs (r : Bank) (sp slide : Nat) : Bank :=
  let a := set (set r 0 (sp+40).toUInt64) 1 (sp+80).toUInt64
  set (set a 2 1) 30 (sqResume slide).toUInt64

theorem product (s : Stack) (sp slide : Nat) (r : Bank) :
    mulCall s sp slide r = some ⟨sp,slide+productEntry,mulArgs r sp slide,s⟩ := by
  rw [mulCall,issue,sites.mul,← (links slide).2.2.2.2.1]
  rfl

theorem square (s : Stack) (sp slide : Nat) (r : Bank) :
    sqCall s sp slide r = some ⟨sp,slide+squareNEntry,sqArgs r sp slide,s⟩ := by
  rw [sqCall,issue,sites.square,← (links slide).2.2.2.2.2]
  rfl

def copy (s : Stack) (sp slide : Nat) (r : Bank) : Option CPU :=
  (GuardPowerCopy.decode copyCode).map (GuardPowerCopy.execute ⟨sp,mulResume slide,r,s⟩)

theorem copied (s : Stack) (sp slide : Nat) (r : Bank) :
    copy s sp slide r = some ⟨sp,slide+rootEntry+4*21,set r 8 (word s (sp+32)),
      put s (sp+80) (get s sp 40)⟩ := by
  have effect := GuardPowerCopy.memory s sp (sp+80) (.inl (by omega))
  rw [copy,sites.movement]
  simp only [Option.map_some,GuardPowerCopy.execute,copyPlan,GuardPowerCopy.atAddr,
    GuardPowerCopy.base,↓reduceIte,Nat.add_zero]
  rw [effect.2,effect.1]
  rfl

theorem copiedField (s : Stack) (sp slide : Nat) (r : Bank) :
    copy s sp slide r = some ⟨sp,mulResume slide+16,set r 8 (word s (sp+32)),
      GuardPre.copy s (sp+80) sp⟩ := by
  rw [GuardPre.transferred _ _ _ (.inl (by omega))]
  exact copied s sp slide r

private theorem exactAddr (x : Nat) (h : x < 2^64) : x.toUInt64.toNat = x := by
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h]

theorem mulPointers (r : Bank) (sp slide : Nat) (room : sp+224 < 2^64)
    (valid : slide+productEntry < 2^64) :
    (mulArgs r sp slide 0).toNat = sp+40 ∧ mulArgs r sp slide 1 = r 20 ∧
    (mulArgs r sp slide 8).toNat = sp ∧ (mulArgs r sp slide 30).toNat = mulResume slide ∧
    ∀ i, 19 ≤ i → i ≠ 30 → mulArgs r sp slide i = r i := by
  refine ⟨exactAddr (sp+40) (by omega),rfl,exactAddr sp (by omega),exactAddr (mulResume slide) ?_,?_⟩
  · unfold mulResume DeployWords.rootEntry; unfold DeployWords.productEntry at valid; omega
  · intro i hi ne
    simp only [mulArgs,GuardSave.set,show i ≠ 0 by omega,show i ≠ 1 by omega,
      show i ≠ 8 by omega,ne,↓reduceIte]

theorem sqPointers (r : Bank) (sp slide : Nat) (room : sp+224 < 2^64)
    (valid : slide+productEntry < 2^64) :
    (sqArgs r sp slide 0).toNat = sp+40 ∧ (sqArgs r sp slide 1).toNat = sp+80 ∧
    sqArgs r sp slide 2 = 1 ∧ (sqArgs r sp slide 30).toNat = sqResume slide ∧
    ∀ i, 19 ≤ i → i ≠ 30 → sqArgs r sp slide i = r i := by
  refine ⟨exactAddr (sp+40) (by omega),exactAddr (sp+80) (by omega),rfl,exactAddr (sqResume slide) ?_,?_⟩
  · unfold sqResume DeployWords.rootEntry; unfold DeployWords.productEntry at valid; omega
  · intro i hi ne
    simp only [sqArgs,GuardSave.set,show i ≠ 0 by omega,show i ≠ 1 by omega,
      show i ≠ 2 by omega,ne,↓reduceIte]

theorem ranges (sp slide : Nat) (room : sp+224 < 2^64)
    (valid : slide+productEntry < 2^64) :
    sp+80+40 ≤ sp+192 ∧ sp+192 < 2^64 ∧ mulPC slide+4 = mulResume slide ∧
    mulResume slide+16 = slide+rootEntry+4*21 ∧ slide+rootEntry+4*21+12 = sqPC slide ∧
    sqPC slide+4 = sqResume slide ∧ sqResume slide < slide+squareNEntry ∧
    slide+squareNEntry < 2^64 := by
  unfold mulPC mulResume sqPC sqResume DeployWords.rootEntry DeployWords.squareNEntry
  unfold DeployWords.productEntry at valid
  omega

#print axioms sites
#print axioms links
#print axioms product
#print axioms square
#print axioms copied
#print axioms copiedField
#print axioms mulPointers
#print axioms sqPointers
#print axioms ranges
end Fastpq.Security.DeployRootArgs
