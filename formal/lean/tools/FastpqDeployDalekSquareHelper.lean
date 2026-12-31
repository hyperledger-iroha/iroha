import FastpqDeployDalekSquare
import FastpqDeployDalekMemory

/-! Dalek powLast at 0x1000d625c. Words 0–4 spill X20/X19 and
load five little-endian words via X0. Words 85–89 publish the result
via X8 and restore the saved pair. Source and destination can alias:
both must be separate from the sixteen bytes reserved below SP. -/
namespace Fastpq.Security.DeployDalekSquareHelper
open DeployDalekMachine (Mem State load store size half access)
open DeployDalekDecode (reg decode)
open DeployDalekMachine (op double single sext)
open DeployDalekCalls (before squares block noneLeft next repeatBody)
open DeployDalekSquare (limbs iterate)
open DeployDalekMemory (outside storeSize loadedWidth)
open StrictField (Limbs B Loose value)
set_option maxRecDepth 24000
set_option maxHeartbeats 1000000

structure Bounds (s : State) : Prop where
  width : s.g.size = 32
  stack : 16 ≤ s.sp
  sp : s.sp < size
  room : s.sp ≤ s.mem.size
  src : s.x 0+40 ≤ size
  dst : s.x 8+40 ≤ size
  space : s.x 8+40 ≤ s.mem.size
  input : s.x 0+40 ≤ s.sp-16 ∨ s.sp ≤ s.x 0
  output : s.x 8+40 ≤ s.sp-16 ∨ s.sp ≤ s.x 8
  x19 : s.x 19 < size
  x20 : s.x 20 < size

structure Read (m : Mem) (p : Nat) (x : Limbs) : Prop where
  a : load m p 8 = (x.a,true)
  b : load m (p+8) 8 = (x.b,true)
  c : load m (p+16) 8 = (x.c,true)
  d : load m (p+24) 8 = (x.d,true)
  e : load m (p+32) 8 = (x.e,true)

def saved (s : State) :=
  let p := s.sp-16
  store (store s.mem p 8 (s.x 20)) (p+8) 8 (s.x 19)

def publish (m : Mem) (p : Nat) (x : Limbs) :=
  let a := store m p 8 x.a
  let b := store a (p+8) 8 x.b
  let c := store b (p+16) 8 x.c
  let d := store c (p+24) 8 x.d
  store d (p+32) 8 x.e

structure Result (s : State) (x : Limbs) (n : Nat) (t : State) : Prop where
  width : t.g.size = 32
  ok : t.ok = (s.ok && n ≤ 100)
  sp : t.sp = s.sp
  kept : ∀ i, 18 ≤ i → i ≤ 30 → t.raw i = s.raw i
  ptr : t.x 8 = s.x 8
  q : t.q = s.q
  mem : t.mem = publish (saved s) (s.x 8) (iterate x n)
  reg : limbs t = iterate x n
  out : Read t.mem (s.x 8) (iterate x n)
  loose : Loose (iterate x n)
  field : value (iterate x n) = SignatureInput.squares (value x) n

private theorem small {x : Limbs} (b : Loose x) :
    x.a < size ∧ x.b < size ∧ x.c < size ∧ x.d < size ∧ x.e < size := by
  simp only [Loose,StrictField.Bound,B,size] at *
  omega

theorem written (m : Mem) (p : Nat) (x : Limbs) (room : p+40 ≤ m.size)
    (b : Loose x) : Read (publish m p x) p x := by
  obtain ⟨a,b,c,d,e⟩ := small b
  unfold publish
  constructor
  all_goals
    repeat rw [outside _ _ _ _ _ _ (by omega)]
    apply loadedWidth
    · try simp only [storeSize]
      omega
    · change _ < size;assumption

theorem publishOutside (m : Mem) (p : Nat) (x : Limbs) (q : Nat)
    (sep : p+40 ≤ q ∨ q+8 ≤ p) : load (publish m p x) q 8 = load m q 8 := by
  unfold publish
  repeat rw [outside _ _ _ _ _ _ (by omega)]

private theorem keepRead (m : Mem) (p q v : Nat) (x : Limbs)
    (sep : q+40 ≤ p ∨ p+8 ≤ q) (h : Read m q x) : Read (store m p 8 v) q x := by
  exact ⟨(outside m p 8 v q 8 (by omega)).trans h.a,
    (outside m p 8 v (q+8) 8 (by omega)).trans h.b,
    (outside m p 8 v (q+16) 8 (by omega)).trans h.c,
    (outside m p 8 v (q+24) 8 (by omega)).trans h.d,
    (outside m p 8 v (q+32) 8 (by omega)).trans h.e⟩

theorem incoming (s : State) (x : Limbs) (bounds : Bounds s) (h : Read s.mem (s.x 0) x) :
    Read (saved s) (s.x 0) x := by
  have sep := bounds.input
  have sp := bounds.stack
  have u := keepRead s.mem (s.sp-16) (s.x 0) (s.x 20) x (by omega) h
  exact keepRead _ (s.sp-16+8) (s.x 0) (s.x 19) x (by omega) u

private theorem spill (s : State) (x : Limbs) (b : Bounds s) :
    let m := publish (saved s) (s.x 8) x
    load m (s.sp-16) 8 = (s.x 20,true) ∧
    load m (s.sp-16+8) 8 = (s.x 19,true) := by
  have sep := b.output
  have sp := b.stack
  have room := b.room
  dsimp only
  rw [publishOutside _ _ _ _ (by omega),publishOutside _ _ _ _ (by omega)]
  unfold saved
  constructor
  · rw [outside _ _ _ _ _ _ (by omega)]
    exact loadedWidth _ _ _ _ (by omega) b.x20
  · exact loadedWidth _ _ _ _ (by rw [storeSize];omega) b.x19

-- Normalize the exact entry and exit blocks into register and memory
-- operations. LDP/STP take their base from the pre-instruction state.
private def set (s : State) (i v : Nat) : State := {s with g := s.g.setIfInBounds i v}

private def push (s : State) : State :=
  let p := (s.sp+(size-2)*8)%size
  ((access (access s false p 8 20) false (p+8) 8 19).base 31 p)

private def readPair (s : State) (off i j : Nat) :=
  let p := (s.raw 0+off)%size
  access (access s true p 8 i) true (p+8) 8 j

private def loadBlock (s : State) :=
  let a := readPair s 0 13 12
  let b := readPair a 16 10 11
  let c := b.put 9 19
  access c true ((c.raw 0+32)%size) 8 14

private def entry (s : State) := loadBlock (push s)

private def writePair (s : State) (off i j : Nat) :=
  let p := (s.raw 8+off)%size
  access (access s false p 8 i) false (p+8) 8 j

private def outputs (s : State) :=
  let a := writePair s 0 13 12
  let b := writePair a 16 10 11
  access b false ((b.raw 8+32)%size) 8 14

private def restore (s : State) :=
  (access (access s true s.sp 8 20) true (s.sp+8) 8 19).base 31 ((s.sp+16)%size)

private def last (s : State) := block noneLeft (DeployDalekLoop.pc 85)
  (DeployDalekWords.powLast.drop 85) s

private theorem e0 (p : Nat) (t : State) : next noneLeft p 0xa9bf4ff4 t = push t := by
  simp only [next,show decode 0xa9bf4ff4 = .pair 8 from rfl,
    op,
    show reg 0xa9bf4ff4 0 = 20 from rfl,
    double,
    show reg 0xa9bf4ff4 5 = 31 from rfl,
    show (0xa9bf4ff4 : Nat).testBit 22 = false by decide +kernel,
    show reg 0xa9bf4ff4 10 = 19 from rfl,
    show ((0xa9bf4ff4 : Nat) >>> 23)%4 = 3 from rfl,
    show sext (((0xa9bf4ff4 : Nat) >>> 15)%128) 7 * 8 = (size-2)*8 from rfl,
    Nat.reduceEqDiff,
    ↓reduceIte,
    State.sp,
    push]
private theorem e1 (p : Nat) (t : State) : next noneLeft p 0xa940300d t = readPair t 0 13 12 := by
  simp only [next,show decode 0xa940300d = .pair 8 from rfl,
    op,
    show reg 0xa940300d 0 = 13 from rfl,
    double,
    show reg 0xa940300d 5 = 0 from rfl,
    show (0xa940300d : Nat).testBit 22 = true by decide +kernel,
    show reg 0xa940300d 10 = 12 from rfl,
    show ((0xa940300d : Nat) >>> 23)%4 = 2 from rfl,
    show sext (((0xa940300d : Nat) >>> 15)%128) 7 * 8 = 0 from rfl,
    Nat.reduceEqDiff,
    ↓reduceIte,
    readPair]
private theorem e2 (p : Nat) (t : State) : next noneLeft p 0xa9412c0a t = readPair t 16 10 11 := by
  simp only [next,show decode 0xa9412c0a = .pair 8 from rfl,
    op,
    show reg 0xa9412c0a 0 = 10 from rfl,
    double,
    show reg 0xa9412c0a 5 = 0 from rfl,
    show (0xa9412c0a : Nat).testBit 22 = true by decide +kernel,
    show reg 0xa9412c0a 10 = 11 from rfl,
    show ((0xa9412c0a : Nat) >>> 23)%4 = 2 from rfl,
    show sext (((0xa9412c0a : Nat) >>> 15)%128) 7 * 8 = 16 from rfl,
    Nat.reduceEqDiff,
    ↓reduceIte,
    readPair]
private theorem e3 (p : Nat) (t : State) : next noneLeft p 0x52800269 t = t.put 9 19 := by
  simp only [next,show decode 0x52800269 = .literal from rfl,
    op,
    show reg 0x52800269 0 = 9 from rfl]
  rfl
private theorem e4 (p : Nat) (t : State) : next noneLeft p 0xf940100e t = access t true ((t.raw 0+32)%size) 8 14 := by
  simp only [next,show decode 0xf940100e = .loadStore 8 false from rfl,
    op,
    show reg 0xf940100e 0 = 14 from rfl,
    single,
    show reg 0xf940100e 5 = 0 from rfl,
    show (0xf940100e : Nat).testBit 22 = true by decide +kernel,
    show ((0xf940100e : Nat) >>> 10)%4096 * 8 = 32 from rfl,
    Bool.false_eq_true,
    ↓reduceIte]
private theorem e85 (p : Nat) (t : State) : next noneLeft p 0xa900310d t = writePair t 0 13 12 := by
  simp only [next,show decode 0xa900310d = .pair 8 from rfl,
    op,
    show reg 0xa900310d 0 = 13 from rfl,
    double,
    show reg 0xa900310d 5 = 8 from rfl,
    show (0xa900310d : Nat).testBit 22 = false by decide +kernel,
    show reg 0xa900310d 10 = 12 from rfl,
    show ((0xa900310d : Nat) >>> 23)%4 = 2 from rfl,
    show sext (((0xa900310d : Nat) >>> 15)%128) 7 * 8 = 0 from rfl,
    Nat.reduceEqDiff,
    ↓reduceIte,
    writePair]
private theorem e86 (p : Nat) (t : State) : next noneLeft p 0xa9012d0a t = writePair t 16 10 11 := by
  simp only [next,show decode 0xa9012d0a = .pair 8 from rfl,
    op,
    show reg 0xa9012d0a 0 = 10 from rfl,
    double,
    show reg 0xa9012d0a 5 = 8 from rfl,
    show (0xa9012d0a : Nat).testBit 22 = false by decide +kernel,
    show reg 0xa9012d0a 10 = 11 from rfl,
    show ((0xa9012d0a : Nat) >>> 23)%4 = 2 from rfl,
    show sext (((0xa9012d0a : Nat) >>> 15)%128) 7 * 8 = 16 from rfl,
    Nat.reduceEqDiff,
    ↓reduceIte,
    writePair]
private theorem e87 (p : Nat) (t : State) : next noneLeft p 0xf900110e t = access t false ((t.raw 8+32)%size) 8 14 := by
  simp only [next,show decode 0xf900110e = .loadStore 8 false from rfl,
    op,
    show reg 0xf900110e 0 = 14 from rfl,
    single,
    show reg 0xf900110e 5 = 8 from rfl,
    show (0xf900110e : Nat).testBit 22 = false by decide +kernel,
    show ((0xf900110e : Nat) >>> 10)%4096 * 8 = 32 from rfl,
    Bool.false_eq_true,
    ↓reduceIte]
private theorem e88 (p : Nat) (t : State) : next noneLeft p 0xa8c14ff4 t = restore t := by
  simp only [next,show decode 0xa8c14ff4 = .pair 8 from rfl,
    op,
    show reg 0xa8c14ff4 0 = 20 from rfl,
    double,
    show reg 0xa8c14ff4 5 = 31 from rfl,
    show (0xa8c14ff4 : Nat).testBit 22 = true by decide +kernel,
    show reg 0xa8c14ff4 10 = 19 from rfl,
    show ((0xa8c14ff4 : Nat) >>> 23)%4 = 1 from rfl,
    show sext (((0xa8c14ff4 : Nat) >>> 15)%128) 7 * 8 = 16 from rfl,
    Nat.reduceEqDiff,
    ↓reduceIte,
    State.sp,
    restore]
private theorem e89 (p : Nat) (t : State) : next noneLeft p 0xd65f03c0 t = t := by
  simp only [next,show decode 0xd65f03c0 = .ret from rfl]

private theorem machine (s : State) :
    before s = entry s ∧ last s = restore (outputs s) := by
  have f : (DeployDalekWords.powLast.take 5).zipIdx =
      [(0xa9bf4ff4,0),(0xa940300d,1),(0xa9412c0a,2),(0x52800269,3),(0xf940100e,4)] := rfl
  have g : (DeployDalekWords.powLast.drop 85).zipIdx =
      [(0xa900310d,0),(0xa9012d0a,1),(0xf900110e,2),(0xa8c14ff4,3),(0xd65f03c0,4)] := rfl
  constructor
  · simp only [before,block,f,List.foldl_cons,List.foldl_nil,e0,e1,e2,e3,e4,entry,loadBlock]
  · simp only [last,block,g,List.foldl_cons,List.foldl_nil,e85,e86,e87,e88,e89,outputs]

private theorem setSize (s : State) (i v : Nat) : (set s i v).g.size = s.g.size :=
  Array.size_setIfInBounds

private theorem setOther (s : State) (i v j : Nat) (ne : i ≠ j) :
    (set s i v).raw j = s.raw j := by
  simp only [set,State.raw,Array.getElem?_setIfInBounds_ne ne]

private theorem setSelf (s : State) (i v : Nat) (width : s.g.size = 32) (lt : i < 32) :
    (set s i v).raw i = v := by
  simp only [set,State.raw,Array.getElem?_setIfInBounds_self,
    show i < s.g.size by rw [width];exact lt,↓reduceIte,Option.getD_some]

private theorem put (s : State) (i v : Nat) (lt : i < 31) (ok : v < size) :
    s.put i v = set s i v := by
  simp only [State.put,show i ≠ 31 by omega,↓reduceIte,State.base,Nat.mod_eq_of_lt ok,set]

private theorem storeOp (s : State) (p i : Nat) (room : p+8 ≤ s.mem.size) :
    access s false p 8 i = {s with mem := store s.mem p 8 (s.x i)} := by
  simp only [access,Bool.false_eq_true,Nat.reduceEqDiff,↓reduceIte,room,decide_true,Bool.and_true]

private theorem loadOp (s : State) (p i v : Nat) (lt : i < 31) (ok : v < size)
    (rd : load s.mem p 8 = (v,true)) : access s true p 8 i = set s i v := by
  simp only [access,rd,Nat.reduceEqDiff,↓reduceIte,put _ _ _ lt ok,State.check,Bool.and_true]

private theorem pushed (s : State) (b : Bounds s) :
    push s = set {s with mem := saved s} 31 (s.sp-16) := by
  have stack := b.stack
  have room := b.room
  have small := b.sp
  have pos : (s.sp+(size-2)*8)%size = s.sp-16 := by unfold size at *;omega
  have lo : s.sp-16 < size := by omega
  have a := storeOp s (s.sp-16) 20 (by omega)
  have f := storeOp ({s with mem := store s.mem (s.sp-16) 8 (s.x 20)}) (s.sp-16+8)
    19 (by simp only [storeSize];omega)
  have z (m : Mem) : ({s with mem := m} : State).x 19 = s.x 19 := rfl
  simp only [push,pos,a,f,z,State.base,Nat.mod_eq_of_lt lo,set,saved]

private def placed (s : State) (x : Limbs) :=
  let p := set (set s 13 x.a) 12 x.b
  let q := set (set p 10 x.c) 11 x.d
  set (set q 9 19) 14 x.e

private theorem loaded (t : State) (x : Limbs) (src : t.raw 0+40 ≤ size)
    (arg : Read t.mem (t.raw 0) x) (wide : Loose x) :
    loadBlock t = placed t x := by
  obtain ⟨a,b,c,d,e⟩ := small wide
  obtain ⟨f,g,h,i,j⟩ := arg
  have a0 : (t.raw 0+0)%size = t.raw 0 := Nat.mod_eq_of_lt (by omega)
  have a1 : (t.raw 0+16)%size = t.raw 0+16 := Nat.mod_eq_of_lt (by omega)
  have a2 : (t.raw 0+32)%size = t.raw 0+32 := Nat.mod_eq_of_lt (by omega)
  have other (s : State) (i v : Nat) (h : i ≠ 0) := setOther s i v 0 h
  let u := set (set t 13 x.a) 12 x.b
  let v := set (set u 10 x.c) 11 x.d
  have r0 := loadOp t (t.raw 0) 13 x.a (by decide) a f
  have r1 := loadOp (set t 13 x.a) (t.raw 0+8) 12 x.b (by decide) b g
  have r2 := loadOp u (t.raw 0+16) 10 x.c (by decide) c h
  have r3 := loadOp (set u 10 x.c) (t.raw 0+16+8) 11 x.d (by decide) d i
  have r4 := loadOp (set v 9 19) (t.raw 0+32) 14 x.e (by decide) e j
  simp only [u,v] at r2 r3 r4
  simp only [loadBlock,readPair,placed,other _ 12 _ (by decide),other _ 13 _ (by decide),
    other _ 9 _ (by decide),other _ 11 _ (by decide),other _ 10 _ (by decide),
    a0,a1,a2,r0,r1,r2,r3,r4,put _ 9 19 (by decide) (by decide)]

private theorem remem (s : State) (m : Mem) (i : Nat) :
    ({s with mem := m} : State).raw i = s.raw i := rfl

def initial (s : State) (x : Limbs) := placed (set {s with mem := saved s} 31 (s.sp-16)) x

private theorem installed (s : State) (m : Mem) (x : Limbs) (src : s.x 0 + 40 ≤ size)
    (arg : Read m (s.x 0) x) (wide : Loose x) :
    let t := set {s with mem := m} 31 (s.sp-16)
    loadBlock t = placed t x := by
  let t := set {s with mem := m} 31 (s.sp-16)
  have u : t.raw 0 = s.x 0 :=
    (setOther _ _ _ 0 (by decide : 31 ≠ 0)).trans (remem s m 0)
  apply loaded t x _ _ wide
  · rw [u];exact src
  · rw [u];exact arg

theorem setup (s : State) (x : Limbs) (b : Bounds s) (arg : Read s.mem (s.x 0) x)
    (wide : Loose x) : before s = initial s x :=
  (machine s).1.trans ((congrArg loadBlock (pushed s b)).trans
    (installed s (saved s) x b.src (incoming s x b arg) wide))

private theorem rawSet (s : State) (i v j : Nat) (w : s.g.size = 32) (lt : i < 32) :
    (set s i v).raw j = if i = j then v else s.raw j := by
  by_cases h : i = j
  · subst j
    simp only [↓reduceIte,setSelf _ _ _ w lt]
  · simp only [h,↓reduceIte,setOther _ _ _ _ h]

private theorem flags (s : State) (i v : Nat) :
    (set s i v).ok = s.ok ∧ (set s i v).mem = s.mem ∧ (set s i v).q = s.q := ⟨rfl,rfl,rfl⟩

structure Live (s t : State) (x : Limbs) (ok : Bool) : Prop where
  width : t.g.size = 32
  sp : t.sp = s.sp-16
  ptr : t.x 8 = s.x 8
  kept : ∀ i, i = 18 ∨ 21 ≤ i → i ≤ 30 → t.raw i = s.raw i
  mem : t.mem = saved s
  q : t.q = s.q
  status : t.ok = ok
  reg : limbs t = x

private theorem initView (s : State) (x : Limbs) (w : s.g.size = 32) :
    Live s (initial s x) x s.ok ∧ (initial s x).x 9 = 19 ∧ (initial s x).x 1 = s.x 1 := by
  have adr := remem s (saved s)
  have wd : ({s with mem := saved s} : State).g.size = 32 := w
  have same (m : Mem) :
      let t := placed (set {s with mem := m} 31 (s.sp-16)) x
      t.mem = m ∧ t.q = s.q ∧ t.ok = s.ok := by simp only [placed,set,and_self]
  have f := same (saved s)
  refine ⟨⟨?_,?_,?_,?_,f.1,f.2.1,f.2.2,?_⟩,?_,?_⟩
  · simp only [initial,placed,setSize,wd]
  · simp (disch := simp [setSize,wd]) only [initial,placed,State.sp,rawSet,↓reduceIte,Nat.reduceEqDiff]
  · simp (disch := simp [setSize,wd]) only [initial,placed,State.x,rawSet,↓reduceIte,Nat.reduceEqDiff,adr]
  · intro i h hi
    simp (disch := omega) only [initial,placed,setOther,adr]
  · simp (disch := simp [setSize,wd]) only [initial,placed,limbs,DeployDalekSquare.input,
      DeployDalekSquare.view,State.x,rawSet,↓reduceIte,Nat.reduceEqDiff]
  · simp (disch := simp [setSize,wd]) only [initial,placed,State.x,rawSet,↓reduceIte,Nat.reduceEqDiff]
  · simp (disch := simp [setSize,wd]) only [initial,placed,State.x,rawSet,↓reduceIte,Nat.reduceEqDiff,adr]

private theorem checked {s t : State} {x : Limbs} {ok : Bool} (a : Live s t x ok) (b : Bool) :
    Live s (t.check b) x (ok && b) := by
  exact ⟨a.width,a.sp,a.ptr,a.kept,a.mem,a.q,congrArg (· && b) a.status,a.reg⟩

private theorem after (s t : State) (x : Limbs) (n : Nat) (ok : Bool) (a : Live s t x ok)
    (factor : t.x 9 = 19) (h : Loose x) (count : t.x 1%half = n) (pos : 0 < n) :
    DeployDalekLoop.Trace t n (repeatBody n t) ∧
    Live s (repeatBody n t) (iterate x n) ok := by
  have b : Loose (limbs t) := by rw [a.reg];exact h
  obtain ⟨tr,exit,platform,eq,_⟩ := DeployDalekSquare.linked t n a.width factor b count pos
  have k := exit.frame
  have ptr : (repeatBody n t).x 8 = t.x 8 := k.2.2.2.2 8 (by decide)
  refine ⟨tr,k.1.trans a.width,k.sp.trans a.sp,ptr.trans a.ptr,?_,k.2.2.1.trans a.mem,
    k.2.2.2.1.trans a.q,k.2.1.trans a.status,eq.trans (congrArg (fun u => iterate u n) a.reg)⟩
  intro i hi up
  apply Eq.trans _ (a.kept i hi up)
  rcases hi with rfl | hi
  · exact platform
  · exact k.2.2.2.2 i (Or.inr (Or.inr hi))

theorem loop (s : State) (x : Limbs) (n : Nat) (bounds : Bounds s)
    (arg : Read s.mem (s.x 0) x) (loose : Loose x)
    (count : s.x 1%half = n) (pos : 0 < n) :
    DeployDalekLoop.Trace (DeployDalekLoop.start s) n (DeployDalekLoop.finish s) ∧
    Live s (DeployDalekLoop.finish s) (iterate x n) (s.ok && n ≤ 100) := by
  have u := initView s x bounds.width
  have initial : Live s (before s) x s.ok ∧ (before s).x 9 = 19 ∧ (before s).x 1 = s.x 1 := by
    rw [setup s x bounds arg loose]
    exact u
  have r := checked initial.1 (decide (n ≤ 100))
  have g : (n != 0 && n ≤ 100) = decide (n ≤ 100) := by simp [show n ≠ 0 by omega]
  have y : DeployDalekLoop.start s = (before s).check (decide (n ≤ 100)) := by
    simp only [DeployDalekLoop.start,count,g]
  have wd (t : State) (b : Bool) (i : Nat) : (t.check b).x i = t.x i := rfl
  have fac : (DeployDalekLoop.start s).x 9 = 19 := by rw [y,wd,initial.2.1]
  have num : (DeployDalekLoop.start s).x 1%half = n := by rw [y,wd,initial.2.2,count]
  have a : Live s (DeployDalekLoop.start s) x (s.ok && n ≤ 100) := by rw [y];exact r
  rw [DeployDalekLoop.finish,count]
  exact after _ _ x _ _ a fac loose num pos

private theorem memReg (s : State) (m : Mem) (i : Nat) :
    ({s with mem := m} : State).x i = s.x i := rfl

private theorem outputsEq (s : State) (dst : s.x 8 + 40 ≤ size) (room : s.x 8+40 ≤ s.mem.size) :
    outputs s = {s with mem := publish s.mem (s.x 8) (limbs s)} := by
  have addr : s.raw 8 + 40 ≤ size := dst
  have a : (s.raw 8+0)%size = s.x 8 := Nat.mod_eq_of_lt (by omega)
  have b : (s.raw 8+16)%size = s.x 8+16 := Nat.mod_eq_of_lt (by omega)
  have c : (s.raw 8+32)%size = s.x 8+32 := Nat.mod_eq_of_lt (by omega)
  have d : s.x 8+16+8 = s.x 8+24 := by omega
  simp (disch := first | omega | (simp only [storeSize];omega)) only
    [outputs,writePair,a,b,c,d,storeOp,remem,memReg,publish,limbs,DeployDalekSquare.input,
      DeployDalekSquare.view]

private def restored (s : State) (a b : Nat) :=
  set (set (set s 20 a) 19 b) 31 (s.sp+16)

private theorem restoreEq (s : State) (a b : Nat) (small : s.sp+16 < size)
    (ha : a < size) (hb : b < size) (ra : load s.mem s.sp 8 = (a,true))
    (rb : load s.mem (s.sp+8) 8 = (b,true)) :
    restore s = restored s a b := by
  have u := loadOp s s.sp 20 a (by decide) ha ra
  have v := loadOp (set s 20 a) (s.sp+8) 19 b (by decide) hb rb
  simp only [restore,u,v,Nat.mod_eq_of_lt small,State.base,restored]
  rfl

private theorem capacity (s : State) : (saved s).size = s.mem.size := by
  simp only [saved,storeSize]

private theorem matchPublished {m l : Mem} {p q : Nat} {x y : Limbs}
    (hm : m = l) (hp : p = q) (hx : x = y) :
    publish m p x = publish l q y := by
  subst l q y
  rfl

private theorem closed (s t : State) (x : Limbs) (ok : Bool) (b : Bounds s)
    (a : Live s t x ok) :
    last t = restored {t with mem := publish (saved s) (s.x 8) x} (s.x 20) (s.x 19) := by
  have dst : t.x 8+40 ≤ size := by rw [a.ptr];exact b.dst
  have room : t.x 8+40 ≤ t.mem.size := by rw [a.ptr,a.mem,capacity];exact b.space
  have same : publish t.mem (t.x 8) (limbs t) = publish (saved s) (s.x 8) x :=
    matchPublished a.mem a.ptr a.reg
  have out := (outputsEq t dst room).trans
    (congrArg (fun m => {t with mem := m}) same)
  have pos : t.sp+16 < size := by
    rw [a.sp,Nat.sub_add_cancel b.stack]
    exact b.sp
  have back (m : Mem) (h : load m (s.sp-16) 8 = (s.x 20,true) ∧
      load m (s.sp-16+8) 8 = (s.x 19,true)) :
      restore {t with mem := m} = restored {t with mem := m} (s.x 20) (s.x 19) := by
    have ra : load m t.sp 8 = (s.x 20,true) := by rw [a.sp];exact h.1
    have rb : load m (t.sp+8) 8 = (s.x 19,true) := by rw [a.sp];exact h.2
    exact restoreEq _ _ _ pos b.x20 b.x19 ra rb
  exact (machine t).2.trans ((congrArg restore out).trans (back _ (spill s x b)))

private theorem resumed (s t : State) (x : Limbs) (n : Nat) (m : Mem) (b : Bounds s)
    (a : Live s t (iterate x n) (s.ok && n ≤ 100)) (loose : Loose x)
    (eq : m = publish (saved s) (s.x 8) (iterate x n)) :
    Result s x n (restored {t with mem := m} (s.x 20) (s.x 19)) := by
  let v := {t with mem := m}
  let z := restored v (s.x 20) (s.x 19)
  have w : v.g.size = 32 := a.width
  have sp : v.sp+16 = s.sp := by
    change t.sp + 16 = _
    rw [a.sp,Nat.sub_add_cancel b.stack]
  have sz : z.g.size = 32 := by simp only [z,restored,setSize,w]
  have mw : z.mem = m := by simp only [z,restored,set,v]
  have status : z.ok = t.ok := by simp only [z,restored,set,v]
  have vec : z.q = t.q := by simp only [z,restored,set,v]
  have back : z.raw 31 = v.sp+16 :=
    setSelf _ _ _ (by simp only [setSize,w]) (by decide)
  have regs (i : Nat) (r : i ≠ 31) (u : i ≠ 19) (f : i ≠ 20) :
      z.raw i = t.raw i := by
    simp only [z,restored,setOther _ 31 _ _ (Ne.symm r),
      setOther _ 19 _ _ (Ne.symm u),setOther _ 20 _ _ (Ne.symm f)]
    exact remem t m i
  have ret : ∀ i, 18 ≤ i → i ≤ 30 → z.raw i = s.raw i := by
    intro i lo hi
    by_cases p : i = 19
    · subst i
      simp (disch := simp [setSize,w]) only
        [z,restored,rawSet,State.x,Nat.reduceEqDiff,↓reduceIte]
    by_cases q : i = 20
    · subst i
      simp (disch := simp [setSize,w]) only
        [z,restored,rawSet,State.x,Nat.reduceEqDiff,↓reduceIte]
    exact (regs i (by omega) p q).trans (a.kept i (by omega) hi)
  have ptr : z.x 8 = t.x 8 := regs _ (by decide) (by decide) (by decide)
  have coord : limbs z = limbs t := by
    simp (disch := decide) only [limbs,DeployDalekSquare.input,DeployDalekSquare.view,
      State.x,Nat.reduceEqDiff,↓reduceIte,regs]
  have math := DeployDalekSquare.field x n loose
  have room : s.x 8 + 40 ≤ (saved s).size := by rw [capacity];exact b.space
  have out : Read z.mem (s.x 8) (iterate x n) := by
    rw [mw,eq]
    exact written _ _ _ room math.1
  exact ⟨sz,status.trans a.status,back.trans sp,ret,ptr.trans a.ptr,vec.trans a.q,
    mw.trans eq,coord.trans a.reg,out,math.1,math.2⟩

theorem helper (s : State) (x : Limbs) (n : Nat) (bounds : Bounds s)
    (arg : Read s.mem (s.x 0) x) (loose : Loose x)
    (count : s.x 1%half = n) (pos : 0 < n) : Result s x n (squares s) := by
  have a := (loop s x n bounds arg loose count pos).2
  have h : squares s = last (DeployDalekLoop.finish s) := DeployDalekLoop.squares s
  rw [h,closed _ _ _ _ bounds a]
  exact resumed s _ x n _ bounds a loose rfl

#print axioms written
#print axioms incoming
#print axioms machine
#print axioms setup
#print axioms loop
#print axioms helper
end Fastpq.Security.DeployDalekSquareHelper
