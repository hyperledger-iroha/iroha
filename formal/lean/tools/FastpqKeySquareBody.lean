import FastpqGroupBlocks
import FastpqGroupPointBase

/-! Register loop in Graviola's arm64 public-key decoder. The two LDPs
execute once. Each pass takes X2..X5 as input and overwrites the same
four registers with a weakly reduced square. -/
namespace Fastpq.Security.KeySquareBody
open GroupOps (Op State ALU read put arm stepWith)
open GroupScan (Field zero unpack)
open GroupWords (Fits)
open GroupPointBase (Tight val)
open SignatureInput (prime square squares)
set_option maxRecDepth 32768
set_option maxHeartbeats 1000000

def limbs (s : State) : Field := ((read s 2,read s 3),(read s 4,read s 5))

def loads : List Op := [.load 6 3 false false,.load 4 5 false true]

def enter (s : State) (x : Field) :=
  let t := loads.foldl (GroupOps.step x zero) s
  put t 2 (read t 6)

theorem initial (s : State) (x : Field) :
    limbs (enter s x) = x ∧ read (enter s x) 0 = read s 0 ∧
    read (enter s x) 1 = read s 1 := ⟨rfl,rfl,rfl⟩

/-- The square macro normally loads a second pair after the first product.
Here all four input words are already live. The last carry chain targets
X2..X5 in place of the macro's X8..X11 and two stores. -/
def diagonal : List Op :=
  (GroupBlocks.squareRows.drop 1).take 2 ++ GroupBlocks.squareRows.drop 4

def tail : List Op := GroupBlocks.squareTail.take 21 ++
  [.adds 2 8 7,.adcs 3 9 4,.adcs 4 10 13,.adc 5 11 31]

def body := diagonal ++ tail

def iteration (s : State) := body.foldl (GroupOps.step (limbs s) zero) s

private theorem putBack (s : State) (i : Nat) : put s i (s.r i) = s := by
  have eq : (fun j => if j = i then s.r i else s.r j) = s.r := by
    funext j
    split
    · subst j; rfl
    · rfl
  unfold put
  rw [eq]

private theorem noLoad (s : State) (a : Field) (u : ALU) (d e : Nat) (hi : Bool)
    (r : (if hi then a.2 else a.1) = (s.r d,s.r e)) :
    stepWith u a zero s (.load d e false hi) = s := by
  simp only [stepWith,Bool.false_eq_true,↓reduceIte,r,putBack]

private theorem rowFlow (u : ALU) (s : State) :
    diagonal.foldl (stepWith u (limbs s) zero) s =
      GroupBlocks.squareRows.foldl (stepWith u (limbs s) zero) s := by
  let x := limbs s
  let advance := stepWith u x zero
  let tailRows := GroupBlocks.squareRows.drop 4
  let t := advance (advance s (.mul 9 2 3)) (.umulh 10 2 3)
  have l := noLoad s x u 2 3 false rfl
  have h := noLoad t x u 4 5 true rfl
  change tailRows.foldl advance t = tailRows.foldl advance
    (advance (advance (advance (advance s (.load 2 3 false false))
      (.mul 9 2 3)) (.umulh 10 2 3)) (.load 4 5 false true))
  unfold advance
  rw [l,h]

private theorem tailFlow (u : ALU) (s : State) (x : Field) :
    limbs (tail.foldl (stepWith u x zero) s) =
      (GroupBlocks.squareTail.foldl (stepWith u x zero) s).out := by
  have endRows (t : State) :
      limbs ([Op.adds 2 8 7,.adcs 3 9 4,.adcs 4 10 13,.adc 5 11 31].foldl
        (stepWith u x zero) t) =
      ([Op.adds 8 8 7,.adcs 9 9 4,.adcs 10 10 13,.adc 11 11 31,
        .store 8 9 false,.store 10 11 true].foldl (stepWith u x zero) t).out := by rfl
  exact endRows ((GroupBlocks.squareTail.take 21).foldl (stepWith u x zero) s)

private theorem preserve (u : ALU) (s : State) (x : Field) :
    let t := body.foldl (stepWith u x zero) s
    read t 0 = read s 0 ∧ read t 1 = read s 1 := ⟨rfl,rfl⟩

theorem routing (s : State) :
    limbs (iteration s) = GroupReduce.reduce false (GroupSquare.square (limbs s)) ∧
      read (iteration s) 0 = read s 0 ∧ read (iteration s) 1 = read s 1 := by
  let x := limbs s
  let d := diagonal.foldl (GroupOps.step x zero) s
  refine ⟨?_,preserve arm s x⟩
  unfold iteration body
  rw [List.foldl_append]
  have y : GroupBlocks.wideSquare d = GroupSquare.square x :=
    (congrArg GroupBlocks.wideSquare (rowFlow arm s)).trans (GroupBlocks.diagonal_eq s x zero)
  exact (tailFlow arm d x).trans ((GroupBlocks.square_tail d x zero).trans (congrArg _ y))

theorem squared (s : State) (h : Fits (limbs s)) :
    Tight (limbs (iteration s)) ∧ val (limbs (iteration s)) = square (val (limbs s)) := by
  rw [(routing s).1]
  obtain ⟨fit,lt,e⟩ := GroupReduce.weak (GroupSquare.correct (limbs s) h)
  exact ⟨⟨fit,lt⟩,e.trans (Nat.mul_mod _ _ _)⟩


/-- SUBS overwrites X1. Its zero result controls B.NE at word 494. -/
def tick (s : State) :=
  let t := iteration s
  GroupOps.flags t 1 (WideLimbs.sbcs (read t 1) 1 1)

private theorem subOne (n : Nat) (bound : n+1 < 2^64) :
    (WideLimbs.sbcs (n+1) 1 1).1 = n := by
  have e : n+1+(2^64-1-1)+1 = n+2^64 := by omega
  change (n+1+(2^64-1-1)+1) % 2^64 = n
  rw [e,Nat.add_mod_right,Nat.mod_eq_of_lt (by omega)]

private theorem dec (s : State) (w : Nat × Nat) :
    let t := GroupOps.flags s 1 w
    limbs t = limbs s ∧ read t 0 = read s 0 ∧ read t 1 = w.1 :=
  ⟨rfl,rfl,rfl⟩

theorem decrement (s : State) (n : Nat) (init : read s 1 = n+1) (bound : n+1 < 2^64) :
    limbs (tick s) = limbs (iteration s) ∧ read (tick s) 0 = read s 0 ∧ read (tick s) 1 = n := by
  obtain ⟨a,b,c⟩ := dec (iteration s) (WideLimbs.sbcs (read (iteration s) 1) 1 1)
  refine ⟨a,b.trans (routing s).2.1,c.trans ?_⟩
  rw [(routing s).2.2,init,subOne n bound]

/-- Fuel bounds execution. Only a zero SUBS result reaches the final
reduction. Short fuel yields no output. -/
def loop (s : State) : Nat → Option State
  | 0 => none
  | k+1 =>
    let t := tick s
    if read t 1 = 0 then some t else loop t k

theorem shift (x n : Nat) : squares (square x) n = squares x (n+1) := by
  induction n with
  | zero =>
    rw [squares,squares,squares,square,SignatureInput.mul,Nat.mod_mod,square,SignatureInput.mul,← Nat.mul_mod]
  | succ n ih =>
    rw [squares,ih]
    rfl

theorem loop_eq (s : State) (n : Nat) (init : read s 1 = n+1)
    (bound : n+1 < 2^64) (fit : Fits (limbs s)) :
    ∃ t, loop s (n+1) = some t ∧ read t 1 = 0 ∧ read t 0 = read s 0 ∧
      Tight (limbs t) ∧ val (limbs t) = squares (val (limbs s)) (n+1) := by
  induction n generalizing s with
  | zero =>
    obtain ⟨l,r,c⟩ := decrement s 0 init bound
    obtain ⟨tight,y⟩ := squared s fit
    refine ⟨tick s,?_,c,r,by rw [l]; exact tight,?_⟩
    · simp only [loop,c,↓reduceIte]
    · rw [l,y,← shift,squares]
      exact (Nat.mod_mod _ _).symm
  | succ n ih =>
    obtain ⟨l,r,c⟩ := decrement s (n+1) init bound
    obtain ⟨tight,y⟩ := squared s fit
    obtain ⟨t,ok,done,dst,lim,v⟩ := ih (tick s) c (by omega) (l.symm ▸ tight.1)
    refine ⟨t,?_,done,dst.trans r,lim,?_⟩
    · simp only [loop,c,Nat.succ_ne_zero,↓reduceIte] at ok ⊢
      exact ok
    · rw [v,l,y,shift]

end Fastpq.Security.KeySquareBody
