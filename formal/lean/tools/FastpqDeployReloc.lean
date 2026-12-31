import FastpqGroupLink
import FastpqGuardControl

/-! Instruction correspondence for the deployed verifier and its SHA-512
update routine. Each fix records a word index, the reference word and the
word in the daemon. Check both instructions of every PC-relative pair,
including the scale and destination of each vector load. -/
namespace Fastpq.Security.DeployReloc
open GuardControl (target address validLiteral)
set_option maxRecDepth 32768
set_option maxHeartbeats 4600000

def entry := 0x100253d68
def updateEntry := 0x10024e954

abbrev Fix := Nat × Nat × Nat

def bodyFixes : List Fix := [
  (13,0x900037e3,0xd009a203),(14,0x91174063,0x91300063),
  (59,0x900037e8,0xd009a208),(60,0x3dc16500,0x3dc2f900),
  (61,0x900037e8,0xd0099ec8),(62,0x3dc16901,0x3dc3a901),
  (64,0x900037e8,0xd0099ec8),(65,0x3dc16d00,0x3dc3ad00),
  (66,0x900037e8,0xd0099ec8),(67,0x3dc17101,0x3dc3b101),
  (73,0x97ffe7d3,0x97ffeab2),(77,0x97ffe7cf,0x97ffeaae),(81,0x97ffe7cb,0x97ffeaaa),
  (441,0x900037ee,0xb009a20e),(442,0x912601ce,0x9130c1ce),
  (870,0x900037ee,0xb009a20e),(871,0x912601ce,0x9130c1ce)]

def updateFixes : List Fix := [
  (27,0x940ae291,0x95e70dbb),(45,0x94002f13,0x94002c34),(56,0x94002f08,0x94002c29),
  (64,0x940ae26c,0x95e70d96),(72,0x94002ef8,0x94002c19),
  (88,0xf0005043,0xf00bba03),(89,0x911f6063,0x91028063),(92,0x940ae0d7,0x95e6c969)]

def relocate (ws : List Nat) (fs : List Fix) :=
  fs.foldl (fun xs f => xs.set f.1 f.2.2) ws

def normalize (ws : List Nat) (fs : List Fix) :=
  fs.foldl (fun xs f => xs.set f.1 f.2.1) ws

def body := relocate GroupLink.body bodyFixes
def update := relocate ContextUpdate.text updateFixes

theorem sizes : body.length = 5822 ∧ update.length = 93 := by decide +kernel

theorem widths : (∀ w ∈ body, w < 2^32) ∧ (∀ w ∈ update, w < 2^32) := by
  have ok : body.all (fun w => decide (w < 2^32)) = true := by decide +kernel
  exact ⟨fun w hw => of_decide_eq_true (List.all_eq_true.mp ok _ hw),by decide +kernel⟩

theorem restored : normalize body bodyFixes = GroupLink.body ∧
    normalize update updateFixes = ContextUpdate.text := by
  exact ⟨rfl,rfl⟩

private theorem unchanged (ws : List Nat) (fs : List Fix) (i : Nat)
    (outside : i ∉ fs.map Prod.fst) : (relocate ws fs)[i]? = ws[i]? := by
  induction fs generalizing ws with
  | nil => rfl
  | cons f fs ih =>
    simp only [List.map_cons,List.mem_cons,not_or] at outside
    exact (ih _ outside.2).trans (List.getElem?_set_ne (Ne.symm outside.1))

/-- Word index, offset scale and the two addresses before sliding. -/
abbrev Pair := Nat × Nat × Nat × Nat

def bodyPairs : List Pair := [
  (13,1,ScalarLink.target,0x113695c00),
  (59,16,ChallengeLink.iv,0x113695be0),(61,16,ChallengeLink.iv+16,0x11362dea0),
  (64,16,ChallengeLink.iv+32,0x11362deb0),(66,16,ChallengeLink.iv+48,0x11362dec0),
  (441,1,GroupText.table,0x113695c30),(870,1,GroupText.table,0x113695c30)]

def updatePairs : List Pair := [(88,1,0x1018997d8,0x1179910a0)]

/-- Word index and reference and deployed targets of a BL. -/
abbrev Call := Nat × Nat × Nat

def bodyCalls : List Call := [73,77,81].map fun i => (i,ContextUpdate.entry,updateEntry)

def updateCalls : List Call := [
  (27,ContextUpdate.copyEntry,0x107c120ac),(45,CompressCode.entry,0x100259ad8),
  (56,CompressCode.entry,0x100259ad8),(64,ContextUpdate.copyEntry,0x107c120ac),
  (72,CompressCode.entry,0x100259ad8),(92,0x101146738,0x107c01068)]

/-- Every edited word must be a named address operand. The masks keep
all opcode and register bits while excluding only the two immediates. -/
def checked (old pc : Nat) (src dst : List Nat) (fs : List Fix)
    (pairs : List Pair) (calls : List Call) : Bool :=
  (fs.all fun (i,x,y) => src[i]? == some x && dst[i]? == some y && x != y &&
    ((pairs.any fun a => a.1 == i || a.1+1 == i) || calls.any fun a => a.1 == i)) &&
  (pairs.all fun (i,k,a,b) =>
    (src[i]! &&& 0x9f00001f) == (dst[i]! &&& 0x9f00001f) &&
    (src[i+1]! &&& 0xffc003ff) == (dst[i+1]! &&& 0xffc003ff) &&
    validLiteral old src i k a && validLiteral pc dst i k b) &&
  (calls.all fun (i,a,b) =>
    src[i]!/2^26 == 37 && dst[i]!/2^26 == 37 &&
    target (old+4*i) src[i]! == a && target (pc+4*i) dst[i]! == b)

structure Correspondence (slide old pc : Nat) (src dst : List Nat) (fs : List Fix)
    (pairs : List Pair) (calls : List Call) : Prop where
  untouched : ∀ i, i ∉ fs.map Prod.fst → dst[i]? = src[i]?
  fields : checked old pc src dst fs pairs calls = true
  addresses : ∀ p ∈ pairs,
    address slide old src p.1 p.2.1 = slide+p.2.2.1 ∧
    address slide pc dst p.1 p.2.1 = slide+p.2.2.2
  branches : ∀ c ∈ calls,
    target (slide+old+4*c.1) src[c.1]! = slide+c.2.1 ∧
    target (slide+pc+4*c.1) dst[c.1]! = slide+c.2.2

private theorem slid {slide pc i k a : Nat} {ws : List Nat}
    (page : slide % 16384 = 0) (ok : validLiteral pc ws i k a = true) :
    address slide pc ws i k = slide+a := by
  have base := beq_iff_eq.mp (Bool.and_eq_true _ _ |>.mp ok).2
  rw [← base]
  simp only [address]
  omega

private theorem correspondence {slide old pc : Nat} {src : List Nat} {fs : List Fix}
    {pairs : List Pair} {calls : List Call} (page : slide % 16384 = 0)
    (start : 2^28 ≤ old ∧ 2^28 ≤ pc)
    (ok : checked old pc src (relocate src fs) fs pairs calls = true) :
    Correspondence slide old pc src (relocate src fs) fs pairs calls := by
  refine ⟨unchanged src fs,ok,?_,?_⟩
  · intro p hp
    have read := List.all_eq_true.mp (Bool.and_eq_true _ _ |>.mp
      (Bool.and_eq_true _ _ |>.mp ok).1).2 p hp
    rcases p with ⟨i,k,a,b⟩
    simp only [Bool.and_eq_true] at read
    exact ⟨slid page read.1.2,slid page read.2⟩
  · intro c hc
    have jump := List.all_eq_true.mp (Bool.and_eq_true _ _ |>.mp ok).2 c hc
    rcases c with ⟨i,a,b⟩
    simp only [Bool.and_eq_true,beq_iff_eq] at jump
    rw [Nat.add_assoc slide old,Nat.add_assoc slide pc,
        GuardControl.shifted slide (old+4*i) _ (by omega),
        GuardControl.shifted slide (pc+4*i) _ (by omega),
        jump.1.2,jump.2]
    exact ⟨rfl,rfl⟩

def Resolved (slide : Nat) : Prop :=
  Correspondence slide ScalarLink.entry entry GroupLink.body body bodyFixes bodyPairs bodyCalls ∧
  Correspondence slide ContextUpdate.entry updateEntry ContextUpdate.text update
    updateFixes updatePairs updateCalls

theorem resolved {slide : Nat} (page : slide % 16384 = 0) : Resolved slide := by
  exact ⟨correspondence page (by decide) (by decide +kernel),
    correspondence page (by decide) (by decide +kernel)⟩

#print axioms sizes
#print axioms widths
#print axioms restored
#print axioms resolved
end Fastpq.Security.DeployReloc
