import FastpqDeployStrictCompare

/-! Four deployed sites load packed values and branch directly on the
same four-comparison sequence as the final CSET. Each B.EQ uses its
own PC and carries a forward imm19 displacement. -/
namespace Fastpq.Security.DeployCompareBranches
open GuardSave (CPU Bank)
open StrictField (Fp)
open WideStack (Stack get)
open DeployStrictCompare (Op decode address install flags step runWith)
set_option maxRecDepth 10000
set_option maxHeartbeats 95000

inductive Site where
  | delta | y | primary | negative
  deriving DecidableEq, Repr

def text : Site → List Nat
  | .delta | .y => DeployWords.strict
  | .primary | .negative => DeployWords.root

def entry : Site → Nat
  | .delta | .y => DeployWords.strictEntry
  | .primary | .negative => DeployWords.rootEntry

def index : Site → Nat
  | .delta => 95
  | .y => 111
  | .primary => 31
  | .negative => 80

def target : Site → Nat
  | .delta | .y => 492
  | .primary => 91
  | .negative => 97

def fp : Site → Nat
  | .delta | .y => 800
  | .primary | .negative => 208

def left : Site → Nat
  | .delta | .y => 624
  | .primary => 160
  | .negative => 128

def right : Site → Nat
  | .delta | .y => 336
  | .primary => 80
  | .negative => 160

def body (k : Site) : List Op :=
  let pairs : List Op := match k with
  | .delta | .y =>
    [.ldp 8 9 29 (-176),.ldp 10 11 31 336,.ldp 12 13 29 (-160),.ldp 14 15 31 352]
  | .primary =>
    [.ldp 8 9 29 (-48),.ldp 10 11 31 80,.ldp 12 13 29 (-32),.ldp 14 15 31 96]
  | .negative =>
    [.ldp 8 9 29 (-80),.ldp 10 11 29 (-48),.ldp 12 13 29 (-64),.ldp 14 15 29 (-32)]
  pairs ++ [.cmp 8 10,.ccmp 9 11,.ccmp 12 14,.ccmp 13 15]

/-- Only B.EQ with a nonnegative displacement is supported. -/
def branch (w : Nat) : Option Nat :=
  if w/2^23 = 0x54000000/2^23 ∧ w%32 = 0 then some (4*(w/32%2^19)) else none

def slice (k : Site) := ((text k).drop (index k)).take 8
def jump (k : Site) := (text k)[index k+8]?.bind branch
def distance (k : Site) := 4*(target k - (index k+8))
def pc (k : Site) (slide i : Nat) := slide+entry k+4*i
def next (k : Site) (slide : Nat) (equal : Bool) :=
  pc k slide (if equal then target k else index k + 9)

theorem sites (k : Site) :
    (slice k).mapM decode = some (body k) ∧ jump k = some (distance k) := by
  cases k <;> exact ⟨rfl,rfl⟩

def jumped (t : CPU × Bool) (delta : Nat) : CPU :=
  ⟨t.1.sp,t.1.pc + (if t.2 then delta else 4),t.1.reg,t.1.mem⟩

def run (k : Site) (s : CPU) : Option CPU :=
  (runWith s false (slice k)).bind fun t => (jump k).map (jumped t)

def loaded (s : CPU) (p q : Nat) : CPU × Bool :=
  let r := install s.reg s.mem p q (p+16) (q+16)
  (⟨s.sp,s.pc+32,r,s.mem⟩,flags s.mem p q (p+16) (q+16))

theorem operands (k : Site) (s : CPU) (sp : Nat) (z : Bool) (stk : s.sp = sp)
    (frame : (s.reg 29).toNat = sp+fp k) :
    runWith s z (slice k) = some (loaded s (sp+left k) (sp+right k)) := by
  rw [runWith,(sites k).1]
  cases k <;>
    simp only [body,List.cons_append,List.nil_append,Option.map_some,
      List.foldl_cons,List.foldl_nil,step,loaded,flags,install,ReturnSave.load,
      GuardSave.set,Nat.reduceEqDiff,↓reduceIte,address,stk,frame,fp,left,right,
      show (-176 : Int) = .negSucc 175 by rfl,show (-160 : Int) = .negSucc 159 by rfl,
      show (-Int.ofNat 80) = .negSucc 79 by rfl,show (-64 : Int) = .negSucc 63 by rfl,
      show (-48 : Int) = .negSucc 47 by rfl,show (-32 : Int) = .negSucc 31 by rfl,
      show (336 : Int) = .ofNat 336 by rfl,show (352 : Int) = .ofNat 352 by rfl,
      show (80 : Int) = .ofNat 80 by rfl,show (96 : Int) = .ofNat 96 by rfl,
      Nat.add_assoc,Nat.reduceAdd,show sp+800-176 = sp+624 by omega,
      show sp+800-160 = sp+640 by omega,show sp+208-48 = sp+160 by omega,
      show sp+208-32 = sp+176 by omega,show sp+208-80 = sp+128 by omega,
      show sp+208-64 = sp+144 by omega]

theorem position (k : Site) (slide : Nat) (equal : Bool) :
    pc k slide (index k) + 32 + (if equal then distance k else 4) = next k slide equal := by
  cases k <;> cases equal <;> rfl

theorem kept (s : CPU) (p q i : Nat) (hi : 16 ≤ i) :
    (loaded s p q).1.reg i = s.reg i := by
  simp only [loaded,install,GuardSave.set,↓reduceIte,
    show i ≠ 8 by omega,show i ≠ 9 by omega,show i ≠ 10 by omega,show i ≠ 11 by omega,
    show i ≠ 12 by omega,show i ≠ 13 by omega,show i ≠ 14 by omega,show i ≠ 15 by omega]

private theorem move (s : CPU) (u : CPU × Bool) (d : Nat)
    (stk : u.1.sp = s.sp) (mem : u.1.mem = s.mem)
    (reg : ∀ i, 16 ≤ i → u.1.reg i = s.reg i) :
    let v := jumped u d
    v.sp = s.sp ∧ v.mem = s.mem ∧ (∀ i, 16 ≤ i → v.reg i = s.reg i) :=
  ⟨stk,mem,reg⟩

theorem preserved (s : CPU) (p q d : Nat) :
    let u := jumped (loaded s p q) d
    u.sp = s.sp ∧ u.mem = s.mem ∧ (∀ i, 16 ≤ i → u.reg i = s.reg i) := by
  exact move s (loaded s p q) d rfl rfl (kept s p q)

theorem compared (k : Site) (s : CPU) (sp slide : Nat) (x y : Fp)
    (pos : s.pc = pc k slide (index k)) (stk : s.sp = sp)
    (frame : (s.reg 29).toNat = sp+fp k)
    (a : get s.mem (sp+left k) 32 = GuardPack.run x)
    (b : get s.mem (sp+right k) 32 = GuardPack.run y) :
    ∃ t, run k s = some t ∧ t.pc = next k slide (GuardCompare.run x y) ∧
      t.sp = sp ∧ t.mem = s.mem ∧ (∀ i, 16 ≤ i → t.reg i = s.reg i) := by
  let t := loaded s (sp+left k) (sp+right k)
  let v := jumped t (distance k)
  refine ⟨v,?_,?_,?_⟩
  · simp only [run,operands k s sp false stk frame,(sites k).2,Option.bind_some,Option.map_some,v,t]
  · have eq := DeployStrictCompare.flag_words s.mem (sp+left k) (sp+right k)
    rw [a,b] at eq
    simp only [v,jumped,t,loaded,pos,eq]
    exact position k slide _
  · have h := preserved s (sp+left k) (sp+right k) (distance k)
    exact ⟨h.1.trans stk,h.2⟩

#print axioms sites
#print axioms operands
#print axioms position
#print axioms kept
#print axioms preserved
#print axioms compared
end Fastpq.Security.DeployCompareBranches
