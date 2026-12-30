import FastpqDeployGuardWords
import FastpqGuardSave
import FastpqGuardCompare

/-! The deployed strict predicate's final comparison. Signed LDP offsets
address two packed byte strings in the same stack frame. CMP overwrites
the incoming flags. Only Z is read by the subsequent CCMP and CSET
instructions. B at word 491 skips the false-result store at 492. -/
namespace Fastpq.Security.DeployStrictCompare
open GuardSave (CPU Bank set)
open WideStack (Stack get)
open StrictField (Fp)
open ReturnSave (load)
open ChallengeStack (word)
open DeployWords (strictEntry)
set_option maxRecDepth 8192
set_option maxHeartbeats 95000

inductive Op where
  | ldp (d e base : Nat) (offset : Int)
  | cmp (l r : Nat)
  | ccmp (l r : Nat)
  | cset (d : Nat)
  | branch (offset : Int)
  deriving DecidableEq, Repr

def signed (raw modulus scale : Nat) : Int :=
  if raw < modulus/2 then Int.ofNat (raw*scale)
  else -Int.ofNat ((modulus-raw)*scale)

def address (base : Nat) : Int → Nat
  | .ofNat n => base+n
  | .negSucc n => base-(n+1)

/-- Non-writeback integer LDP, CMP Xn,Xm (no shift), CCMP Xn,Xm,#0,EQ,
CSINC Wd,WZR,WZR,NE and immediate B. Reject unsupported operand modes. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let e := w/1024%32
  let m := w/65536%32
  if w/2^22 = 0xa9400000/2^22 ∧ d < 31 ∧ e < 31 ∧ d ≠ e then
    some (.ldp d e n (signed (w/32768%128) 128 8))
  else if w/2^21 = 0xeb000000/2^21 ∧ w/1024%64 = 0 ∧ d = 31 ∧ n < 31 ∧ m < 31 then
    some (.cmp n m)
  else if w/2^21 = 0xfa400000/2^21 ∧ w/1024%64 = 0 ∧ d = 0 ∧ n < 31 ∧ m < 31 then
    some (.ccmp n m)
  else if w/32 = 0x1a9f17e0/32 ∧ d < 31 then some (.cset d)
  else if w/2^26 = 5 then some (.branch (signed (w%2^26) (2^26) 4))
  else none

def words := (DeployWords.strict.drop 482).take 10

def body : List Op :=
  [.ldp 8 9 29 (-128),.ldp 10 11 31 336,.ldp 12 13 29 (-112),.ldp 14 15 31 352,
    .cmp 8 10,.ccmp 9 11,.ccmp 12 14,.ccmp 13 15,.cset 0,.branch 8]

theorem sites : words.mapM decode = some body := by rfl

/-- The Z bit from SUBS XZR,Xn,Xm, including modular u64 subtraction. -/
def zero (a b : UInt64) := (a-b == 0)
def conditional (z : Bool) (a b : UInt64) := if z then zero a b else false
def result (z : Bool) : UInt64 := if z then 1 else 0

theorem zero_eq (a b : UInt64) : zero a b = (a == b) := by
  rw [Bool.eq_iff_iff,zero,beq_iff_eq,beq_iff_eq]
  constructor
  · intro eq
    exact (UInt64.sub_add_cancel a b).symm.trans (by rw [eq,UInt64.zero_add])
  · rintro rfl
    exact UInt64.sub_self _

theorem conditional_eq (z : Bool) (a b : UInt64) :
    conditional z a b = BorrowedKey.ccmp z a b := by
  rw [conditional,zero_eq,BorrowedKey.ccmp]
  cases z <;> rfl

/-- Keep only Z alongside the byte-addressed CPU. A non-taken CCMP
loads NZCV=0. CSET writes a zero-extended word. -/
def step (state : CPU × Bool) (op : Op) : CPU × Bool :=
  let s := state.1
  let z := state.2
  let t := {s with pc := s.pc+4}
  match op with
  | .ldp d e n off =>
    let p := address (if n = 31 then s.sp else (s.reg n).toNat) off
    let row := load s.mem p
    ({t with reg := set (set s.reg d row.1) e row.2},z)
  | .cmp n m => (t,zero (s.reg n) (s.reg m))
  | .ccmp n m => (t,conditional z (s.reg n) (s.reg m))
  | .cset d => ({t with reg := set s.reg d (result z)},z)
  | .branch off => ({s with pc := address s.pc off},z)

def runWith (s : CPU) (z : Bool) (ws : List Nat) : Option (CPU × Bool) :=
  (ws.mapM decode).map fun ops => ops.foldl step (s,z)

def run (s : CPU) : Option CPU := (runWith s false words).map Prod.fst

def install (r : Bank) (m : Stack) (a b c d : Nat) : Bank :=
  let u := set (set r 8 (word m a)) 9 (word m (a+8))
  let v := set (set u 10 (word m b)) 11 (word m (b+8))
  let w := set (set v 12 (word m c)) 13 (word m (c+8))
  set (set w 14 (word m d)) 15 (word m (d+8))

def flags (m : Stack) (a b c d : Nat) :=
  let z := zero (word m a) (word m b)
  let z := conditional z (word m (a+8)) (word m (b+8))
  let z := conditional z (word m c) (word m d)
  conditional z (word m (c+8)) (word m (d+8))

def finish (s : CPU) (a b c d : Nat) : CPU × Bool :=
  let r := install s.reg s.mem a b c d
  let z := flags s.mem a b c d
  (⟨s.sp,s.pc+44,set r 0 (result z),s.mem⟩,z)

theorem executed (s : CPU) (z : Bool) :
    runWith s z words = some (finish s ((s.reg 29).toNat-128) (s.sp+336)
      ((s.reg 29).toNat-112) (s.sp+352)) := by
  rw [runWith,sites]
  simp only [body,Option.map_some,List.foldl_cons,List.foldl_nil,step,finish,flags,
    install,ReturnSave.load,GuardSave.set,Nat.reduceEqDiff,↓reduceIte,address,
    show (-128 : Int) = .negSucc 127 by rfl,show (-112 : Int) = .negSucc 111 by rfl,
    show (336 : Int) = .ofNat 336 by rfl,show (352 : Int) = .ofNat 352 by rfl,
    show (8 : Int) = .ofNat 8 by rfl,Nat.add_assoc,Nat.reduceAdd]

theorem read32 (m : Stack) (p : Nat) :
    ScalarWords.load 4 (get m p 32) = [word m p,word m (p+8),word m (p+16),word m (p+24)] :=
  rfl

theorem flag_words (m : Stack) (p q : Nat) :
    flags m p q (p+16) (q+16) =
      GuardCompare.chain (ScalarWords.load 4 (get m p 32)) (ScalarWords.load 4 (get m q 32)) := by
  simp only [flags,conditional_eq,zero_eq,read32,GuardCompare.chain]

theorem flag_bytes (m : Stack) (p q : Nat) :
    flags m p q (p+16) (q+16) = (get m p 32 == get m q 32) := by
  rw [flag_words]
  exact GuardCompare.equal_bytes _ _ (by simp [WideStack.get]) (by simp [WideStack.get])

theorem kept (s : CPU) (a b c d : Nat) (i : Nat) (h : 16 ≤ i) :
    (finish s a b c d).1.reg i = s.reg i := by
  simp only [finish,install,GuardSave.set,↓reduceIte,
    show i ≠ 0 by omega,show i ≠ 8 by omega,show i ≠ 9 by omega,
    show i ≠ 10 by omega,show i ≠ 11 by omega,show i ≠ 12 by omega,
    show i ≠ 13 by omega,show i ≠ 14 by omega,show i ≠ 15 by omega]

theorem decision (s : CPU) (p q : Nat) :
    (finish s p q (p+16) (q+16)).1.reg 0 =
      result (GuardCompare.chain (ScalarWords.load 4 (get s.mem p 32))
        (ScalarWords.load 4 (get s.mem q 32))) := by
  simp only [finish,GuardSave.set,↓reduceIte,flag_words]

theorem offsets (s : CPU) (sp : Nat) (stk : s.sp = sp) (fp : (s.reg 29).toNat = sp+800)
    (z : Bool) :
    runWith s z words = some (finish s (sp+672) (sp+336) (sp+688) (sp+352)) := by
  rw [executed,fp,stk,show sp+800-128 = sp+672 by omega,show sp+800-112 = sp+688 by omega]

theorem compared (s : CPU) (sp slide : Nat) (x y : Fp)
    (pos : s.pc = slide+strictEntry+4*482) (stk : s.sp = sp)
    (fp : (s.reg 29).toNat = sp+800)
    (a : get s.mem (sp+672) 32 = GuardPack.run x)
    (b : get s.mem (sp+336) 32 = GuardPack.run y) :
    ∃ t, run s = some t ∧ t.pc = slide+strictEntry+4*493 ∧ t.sp = sp ∧ t.mem = s.mem ∧
      (∀ i, 19 ≤ i → t.reg i = s.reg i) ∧
      t.reg 0 = (if GuardCompare.run x y then 1 else 0) := by
  let t := finish s (sp+672) (sp+336) (sp+688) (sp+352)
  refine ⟨t.1,?_,?_,stk,rfl,fun i hi => kept _ _ _ _ _ i (by omega),?_⟩
  · rw [run,offsets s sp stk fp]
    rfl
  · change s.pc+44 = _
    rw [pos]
  · have h := decision s (sp+672) (sp+336)
    rw [a,b] at h
    exact h

#print axioms sites
#print axioms zero_eq
#print axioms conditional_eq
#print axioms executed
#print axioms read32
#print axioms flag_words
#print axioms flag_bytes
#print axioms kept
#print axioms offsets
#print axioms decision
#print axioms compared
end Fastpq.Security.DeployStrictCompare
