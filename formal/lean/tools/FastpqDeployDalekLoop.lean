import FastpqDeployDalekCalls

/-! The 79 instructions from powLast word 5 through SUBS W1 at word
83, followed by B.NE at 84. The trace starts before the arithmetic
and stops at word 85. Control depends only on the low 32 bits of X1.
The interpreter checks a bound of 100. The eight linked call sites
load positive counts within that bound. The loop proof covers every
positive W1 value. -/
namespace Fastpq.Security.DeployDalekLoop
open DeployDalekMachine (State half size op)
open DeployDalekDecode (Op decode reg)
open DeployDalekWords (powLast powLastEntry)
open DeployDalekCalls (before body block next noneLeft repeatBody)
set_option maxRecDepth 24000
set_option maxHeartbeats 600000

def pc (i : Nat) := powLastEntry+4*i
def rows := ((powLast.drop 5).take 78).zipIdx
def prefixState (s : State) :=
  block noneLeft (pc 5) ((powLast.drop 5).take 78) s

/-- Only register operations occur before SUBS. The output pointer
X8, factor X9, counter X1 and registers X21–X31 are not destinations. -/
def plain (kind : Op) : Bool :=
  match kind with
  | .timesAdd | .timesHi | .adds | .add | .adc | .inc | .mask51 | .extract => true
  | _ => false

def quiet (w : Nat) :=
  let dest := reg w 0
  plain (decode w) && dest != 1 && dest != 8 && dest != 9 && dest < 21

theorem checked : rows.all (fun wi => quiet wi.1) = true ∧ rows.length = 78 ∧
    ((powLast.drop 5).take 79).zipIdx = rows ++ [(0x71000421,78)] ∧
    powLast[83]! = 0x71000421 ∧ decode powLast[83]! = .countdown ∧
    powLast[84]! = 0x54fff621 ∧ decode powLast[84]! = .again := by
  exact ⟨by decide +kernel,rfl,rfl,rfl,rfl,rfl,rfl⟩

def Frame (s t : State) :=
  t.g.size = s.g.size ∧ t.ok = s.ok ∧ t.mem = s.mem ∧ t.q = s.q ∧
  (∀ i, i = 8 ∨ i = 9 ∨ 21 ≤ i → t.raw i = s.raw i)

theorem Frame.id (s : State) : Frame s s := ⟨rfl,rfl,rfl,rfl,fun _ _ => rfl⟩

theorem Frame.trans {s t u : State} (h : Frame s t) (k : Frame t u) : Frame s u :=
  ⟨k.1.trans h.1,k.2.1.trans h.2.1,k.2.2.1.trans h.2.2.1,
    k.2.2.2.1.trans h.2.2.2.1,fun i b => (k.2.2.2.2 i b).trans (h.2.2.2.2 i b)⟩

theorem Frame.sp {s t : State} (h : Frame s t) : t.sp = s.sp :=
  h.2.2.2.2 31 (by decide)

private theorem put (s : State) (i v : Nat) (a : i ≠ 8) (b : i ≠ 9) (c : i < 21) :
    Frame s (s.put i v) := by
  simp only [State.put,show i ≠ 31 by omega,↓reduceIte,State.base,Frame,
    Array.size_setIfInBounds,true_and]
  intro j h
  simp only [State.raw,Array.getElem?_setIfInBounds_ne (show i ≠ j by omega)]

private theorem other (s : State) (i v : Nat) (ne : i ≠ 1) :
    (s.put i v).x 1 = s.x 1 := by
  unfold State.put
  split
  · rfl
  · simp only [State.base,State.x,State.raw,Array.getElem?_setIfInBounds_ne ne]

private theorem step (p w : Nat) (s : State) (h : quiet w = true) :
    Frame s (next noneLeft p w s) ∧ (next noneLeft p w s).x 1 = s.x 1 := by
  simp only [quiet,Bool.and_eq_true,bne_iff_ne,decide_eq_true_eq] at h
  obtain ⟨⟨⟨⟨kind,ne⟩,a⟩,b⟩,c⟩ := h
  have good (v : Nat) : Frame s (s.put (reg w 0) v) ∧ (s.put (reg w 0) v).x 1 = s.x 1 :=
    ⟨put _ _ _ a b c,other _ _ _ ne⟩
  unfold next
  generalize decode w = k at kind ⊢
  cases k <;> try cases kind
  all_goals
    simp only [op]
    first
    | exact good _
    | exact ⟨(good _).1,(good _).2⟩

private theorem many (p : Nat) (s : State) (xs : List (Nat × Nat))
    (h : xs.all (fun wi => quiet wi.1) = true) :
    let t := xs.foldl (fun q (w,i) => next noneLeft (p+4*i) w q) s
    Frame s t ∧ t.x 1 = s.x 1 := by
  induction xs generalizing s with
  | nil => exact ⟨Frame.id _,rfl⟩
  | cons wi xs ih =>
    obtain ⟨w,i⟩ := wi
    simp only [List.all_cons,Bool.and_eq_true] at h
    obtain ⟨a,b⟩ := step (p+4*i) w s h.1
    obtain ⟨c,d⟩ := ih _ h.2
    exact ⟨a.trans c,d.trans b⟩

theorem preserved (s : State) :
    Frame s (prefixState s) ∧ (prefixState s).x 1 = s.x 1 :=
  many (pc 5) s rows checked.1

def subs (s : State) :=
  let x := s.x 1%half
  {(s.put 1 ((x+half-1)%half)) with z := x == 1,c := x != 0}

theorem countdown (s : State) : body s = subs (prefixState s) := by
  rw [body,block,checked.2.2.1,List.foldl_append,List.foldl_cons,List.foldl_nil]
  rfl

private theorem stepFlags (u : State) (n : Nat) (w : u.g.size = 32)
    (h : u.x 1%half = n+1) :
    Frame u (subs u) ∧ (subs u).x 1 = n ∧ (subs u).z = (n == 0) ∧ (subs u).c = true := by
  have lt := Nat.mod_lt (u.x 1) (by decide : 0 < half)
  rw [h] at lt
  have dec : (n+1+half-1)%half = n := by unfold half at *;omega
  have small : n < size := by unfold size; unfold half at lt;omega
  have pass : (n+1 != 0) = true := by simp
  have test : (n+1 == 1) = (n == 0) := by simp
  simp only [subs,h,dec,pass,test,and_true]
  refine ⟨put u 1 n (by decide) (by decide) (by decide),?_⟩
  simp only [State.put,State.base,State.x,State.raw,Nat.reduceEqDiff,↓reduceIte,
    Array.getElem?_setIfInBounds_self,w,Nat.reduceLT,Option.getD_some,Nat.mod_eq_of_lt small]

theorem flags (s : State) (n : Nat) (width : s.g.size = 32)
    (count : s.x 1%half = n+1) :
    Frame s (body s) ∧ (body s).x 1 = n ∧ (body s).z = (n == 0) ∧ (body s).c = true := by
  obtain ⟨keep,eq⟩ := preserved s
  rw [countdown]
  have h : (prefixState s).x 1%half = n+1 := (congrArg (·%half) eq).trans count
  have f := stepFlags _ _ (keep.1.trans width) h
  exact ⟨keep.trans f.1,f.2⟩

/-- B.cond has a signed imm19 in units of four bytes. B.NE branches
when the preceding subtraction produced a nonzero result. -/
def destination (p w : Nat) :=
  let imm := (w >>> 5)%2^19
  if imm < 2^18 then p + 4*imm else p + 4*imm - 2^21

def branch (z : Bool) :=
  if z then pc 84+4 else destination (pc 84) powLast[84]!

theorem edges : powLast[84]!%16 = 1 ∧ branch false = pc 5 ∧ branch true = pc 85 ∧ pc 5 ≠ pc 85 :=
  ⟨rfl,rfl,rfl,by decide⟩

/-- Each iteration executes the 78 arithmetic instructions, SUBS, then
the B.NE from the image. Neither the counter nor a fuel test is an input
to the choice of edge. -/
inductive Trace : State → Nat → State → Prop where
  | exit {s : State} (stop : branch (body s).z = pc 85) : Trace s 1 (body s)
  | back {s t : State} {n : Nat} (jump : branch (body s).z = pc 5)
      (rest : Trace (body s) n t) : Trace s (n+1) t

theorem Trace.unique {s t u : State} {n m : Nat} (h : Trace s n t) (g : Trace s m u) :
    n = m ∧ t = u := by
  induction h generalizing m u with
  | exit stop =>
    cases g with
    | exit => exact ⟨rfl,rfl⟩
    | back jump _ => exact False.elim (edges.2.2.2 (jump.symm.trans stop))
  | back jump _ ih =>
    cases g with
    | exit stop => exact False.elim (edges.2.2.2 (jump.symm.trans stop))
    | back _ rest =>
      have v := ih rest
      exact ⟨congrArg (·+1) v.1,v.2⟩

structure Exit (s t : State) : Prop where
  frame : Frame s t
  done : t.x 1 = 0
  zero : t.z = true
  carry : t.c = true

private theorem validCheck (s : State) : s.check (s.z == s.z) = s := by
  simp [State.check]

theorem unroll (s : State) (n : Nat) (z : (body s).z = (n == 0)) :
    repeatBody (n+1) s = repeatBody n (body s) := by
  rw [repeatBody]
  change repeatBody n ((body s).check ((body s).z == (n == 0))) = _
  rw [← z,validCheck]

private theorem positive (s : State) (n : Nat) (width : s.g.size = 32)
    (count : s.x 1%half = n+1) :
    Trace s (n+1) (repeatBody (n+1) s) ∧ Exit s (repeatBody (n+1) s) := by
  induction n generalizing s with
  | zero =>
    obtain ⟨k,x,z,c⟩ := flags s 0 width count
    rw [unroll s 0 z,repeatBody]
    have bit : (body s).z = true := z
    exact ⟨.exit ((congrArg branch bit).trans edges.2.2.1),⟨k,x,bit,c⟩⟩
  | succ n ih =>
    obtain ⟨k,x,z,_⟩ := flags s (n+1) width count
    rw [unroll s (n+1) z]
    have bit : (body s).z = false := z
    have small : n+1 < half := by
      have := Nat.mod_lt (s.x 1) (by decide : 0 < half)
      omega
    have e : (body s).x 1%half = n+1 := (congrArg (·%half) x).trans (Nat.mod_eq_of_lt small)
    obtain ⟨g,h⟩ := ih (body s) (k.1.trans width) e
    exact ⟨.back ((congrArg branch bit).trans edges.2.1) g,
      ⟨k.trans h.frame,h.done,h.zero,h.carry⟩⟩

theorem executed (s : State) (n : Nat) (width : s.g.size = 32)
    (count : s.x 1%half = n) (pos : 0 < n) :
    Trace s n (repeatBody n s) ∧ Exit s (repeatBody n s) := by
  cases n with
  | zero => omega
  | succ n => exact positive s n width count

theorem exactTrace {s t : State} {n m : Nat} (width : s.g.size = 32)
    (count : s.x 1%half = n) (pos : 0 < n) :
    Trace s m t ↔ m = n ∧ t = repeatBody n s := by
  have h := (executed s n width count pos).1
  constructor
  · exact fun g => g.unique h
  · rintro ⟨rfl,rfl⟩
    exact h

theorem unchanged (s : State) (n : Nat) (width : s.g.size = 32)
    (count : s.x 1%half = n) :
    (repeatBody n s).ok = s.ok := by
  cases n with
  | zero => rfl
  | succ n => exact (positive s n width count).2.frame.2.1

private def Same (s t : State) := t.g.size = s.g.size ∧ t.x 1 = s.x 1
private theorem Same.trans {s t u : State} (f : Same s t) (g : Same t u) : Same s u :=
  ⟨g.1.trans f.1,g.2.trans f.2⟩

open DeployDalekMachine (double access single)

private theorem base (s : State) (i v : Nat) (ne : i ≠ 1) :
    Same s (s.base i v) := by
  simp only [Same,State.base,State.x,State.raw,Array.size_setIfInBounds,
    Array.getElem?_setIfInBounds_ne ne,and_self]

private theorem onlyMemory (s : State) (m : DeployDalekMachine.Mem) (ok : Bool) :
    Same s {s with mem := m,ok := ok} := ⟨rfl,rfl⟩

private theorem writeOne (s : State) (i p : Nat) : Same s (access s false p 8 i) := by
  simp only [access,Bool.false_eq_true,↓reduceIte]
  exact onlyMemory s _ _

private theorem storePair (s : State) (p w : Nat) (decoded : decode w = .pair 8)
    (st : w.testBit 22 = false) (mode : (w >>> 23)%4 = 3)
    (a : reg w 5 ≠ 1) : Same s (next noneLeft p w s) := by
  simp only [next,decoded,op,double,st,mode,Nat.reduceEqDiff,↓reduceIte]
  apply Same.trans _ (base _ _ _ a)
  apply Same.trans _ (writeOne _ _ _)
  exact writeOne _ _ _

private theorem readOne (s : State) (i p : Nat) (ne : i ≠ 1) :
    Same s (access s true p 8 i) := by
  simp only [Same,access,Nat.reduceEqDiff,↓reduceIte,State.put,State.check,State.base]
  split <;> simp only [Array.size_setIfInBounds,State.x,State.raw,
    Array.getElem?_setIfInBounds_ne ne,and_self]

private theorem readPair (s : State) (p : Nat) (i j : Nat) (a : i ≠ 1) (b : j ≠ 1) :
    Same s (access (access s true p 8 i) true (p+8) 8 j) :=
  (readOne s i p a).trans (readOne _ j _ b)

private theorem loadPair (s : State) (p w : Nat) (decoded : decode w = .pair 8)
    (ld : w.testBit 22 = true) (mode : (w >>> 23)%4 = 2)
    (a : reg w 0 ≠ 1) (b : reg w 10 ≠ 1) :
    Same s (next noneLeft p w s) := by
  simp only [next,decoded,op,double,ld,mode,Nat.reduceEqDiff,↓reduceIte]
  exact readPair s _ _ _ a b

private theorem factor (s : State) : Same s (next noneLeft (pc 3) 0x52800269 s) := by
  simp only [next,show decode 0x52800269 = .literal from rfl,op,
    show reg 0x52800269 0 = 9 from rfl,State.put,Nat.reduceEqDiff,↓reduceIte]
  exact base _ _ _ (by decide)

private theorem lastLoad (s : State) : Same s (next noneLeft (pc 4) 0xf940100e s) := by
  simp only [next,show decode 0xf940100e = .loadStore 8 false from rfl,op,single,
    show (0xf940100e : Nat).testBit 22 = true by decide +kernel,show reg 0xf940100e 0 = 14 from rfl]
  exact readOne s 14 _ (by decide)

theorem entered (s : State) :
    (before s).g.size = s.g.size ∧ (before s).x 1 = s.x 1 := by
  have hd : (powLast.take 5).zipIdx = [(0xa9bf4ff4,0),(0xa940300d,1),
      (0xa9412c0a,2),(0x52800269,3),(0xf940100e,4)] := rfl
  rw [before,block,hd]
  have q := (storePair s (pc 0) 0xa9bf4ff4 rfl (by decide) rfl (by decide)).trans (loadPair _ (pc 1) 0xa940300d rfl (by decide +kernel)
    rfl (by decide) (by decide))
  have z := q.trans (loadPair _ (pc 2) 0xa9412c0a rfl (by decide +kernel)
    rfl (by decide) (by decide))
  exact (z.trans (factor _)).trans (lastLoad _)

/-- The bound check models only the enclosing function's execution
guard. A failed setup remains failed through the arithmetic loop. -/
def start (s : State) :=
  let n := s.x 1%half
  (before s).check (n != 0 && n ≤ 100)

def finish (s : State) := repeatBody (s.x 1%half) (start s)

private theorem checking (s : State) (b : Bool) :
    Same s (s.check b) ∧ (s.check b).ok = (s.ok && b) := ⟨⟨rfl,rfl⟩,rfl⟩

private theorem initial (s : State) :
    Same s (start s) ∧ (start s).ok = ((before s).ok && (s.x 1%half != 0 && s.x 1%half ≤ 100)) := by
  have h := checking (before s) (s.x 1%half != 0 && s.x 1%half ≤ 100)
  exact ⟨Same.trans (entered s) h.1,h.2⟩

theorem loop (s : State) (width : s.g.size = 32) (pos : 0 < s.x 1%half) :
    Trace (start s) (s.x 1%half) (finish s) ∧ Exit (start s) (finish s) := by
  have h := (initial s).1
  exact executed (start s) (s.x 1%half) (h.1.trans width) (congrArg (·%half) h.2) pos

theorem checkedStatus (s : State) (width : s.g.size = 32) :
    (finish s).ok = ((before s).ok && (s.x 1%half != 0 && s.x 1%half ≤ 100)) := by
  have h := (initial s).1
  exact (unchanged (start s) (s.x 1%half) (h.1.trans width) (congrArg (·%half) h.2)).trans
    (initial s).2

theorem squares (s : State) :
    DeployDalekCalls.squares s = block noneLeft (pc 85) (powLast.drop 85) (finish s) := rfl

#print axioms checked
#print axioms preserved
#print axioms countdown
#print axioms flags
#print axioms edges
#print axioms executed
#print axioms exactTrace
#print axioms unchanged
#print axioms entered
#print axioms loop
#print axioms checkedStatus
#print axioms squares
end Fastpq.Security.DeployDalekLoop
