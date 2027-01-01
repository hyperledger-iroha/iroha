import FastpqDeployScalarChunks

/-! Scalar admission from the promoted modulus and the inline comparison.
Run the assembled template up to its output label. Interpret the scalar
wrapper using the generated block graph. Calling the chunk conversion
preserves both its result and any refusal. -/
namespace Fastpq.Security.DeployScalar
open NoritoProof (Bytes)
open ScalarWords (load value flags sbcs)
open ScalarMachine (CPU run split)
open ScalarLink (linked)
open DecoderRefinement (little)
set_option maxRecDepth 22000
set_option maxHeartbeats 600000

theorem assembled : assemble template = some ((linked.drop 18).take 33) := by decide +kernel

theorem order_words : promoted = ScalarWords.modulus := by rfl

/-- The initial PC counts from the start of the inline template. X0
and X2 receive the operand lengths. X1 and X3 identify the two lists. -/
def inlineRun (ws : List Nat) (a b : Nat) (xs ys : List UInt64) : Option Nat := do
  let r ← run ws xs ys {pc := 0, m := a, n := b} 31
  guard (r.pc = ws.length)
  return r.m

def compareLimbs (a b : Nat) (xs ys : List UInt64) : Option Nat := do
  let ws ← assemble template
  inlineRun ws a b xs ys

def loop (i : Nat) (c : Bool) (x y : UInt64) : CPU :=
  {pc := if i = 4 then 10 else 4, n := 4-i, i, c, x5 := x, x6 := y}

def regs (r : CPU) := (r.pc,r.m,r.n,r.i)

def terminal (xs ys : List UInt64) :=
  (run ((linked.drop 18).take 33) xs ys {pc := 0, m := 4, n := 4} 31).map regs

theorem templateTrace (a b c d e f g h : UInt64) :
    compareLimbs 4 4 [a,b,c,d] [e,f,g,h] =
    some (!flags true [a,b,c,d] [e,f,g,h]).toNat ∧
    terminal [a,b,c,d] [e,f,g,h] =
      some (33,(!flags true [a,b,c,d] [e,f,g,h]).toNat,0,4) := by
  let xs := [a,b,c,d]
  let ys := [e,f,g,h]
  let ws := (linked.drop 18).take 33
  have init : run ws xs ys {pc := 0, m := 4, n := 4} 4 = some (loop 0 true 0 0) := by rfl
  have r0 : run ws xs ys (loop 0 true 0 0) 6 =
      some (loop 1 (sbcs true a e) a e) := by rfl
  have r1 (k : Bool) : run ws xs ys (loop 1 k a e) 6 =
      some (loop 2 (sbcs k b f) b f) := by rfl
  have r2 (k : Bool) : run ws xs ys (loop 2 k b f) 6 =
      some (loop 3 (sbcs k c g) c g) := by rfl
  have r3 (k : Bool) : run ws xs ys (loop 3 k c g) 6 =
      some (loop 4 (sbcs k d h) d h) := by rfl
  rw [compareLimbs,assembled]
  change inlineRun ws 4 4 xs ys = _ ∧ terminal xs ys = _
  rw [inlineRun,terminal]
  rw [split _ _ _ _ 4 27,init,Option.bind_some,split _ _ _ _ 6 21,r0,Option.bind_some,
      split _ _ _ _ 6 15,r1,Option.bind_some,split _ _ _ _ 6 9,r2,Option.bind_some,
      split _ _ _ _ 6 3,r3,Option.bind_some]
  exact ⟨rfl,rfl⟩

theorem compares (bs : Bytes) (size : bs.length = 32) :
    compareLimbs 4 4 (load 4 bs) promoted = some (decide (little bs < SignatureInput.order)).toNat ∧
    terminal (load 4 bs) promoted =
      some (33,(decide (little bs < SignatureInput.order)).toNat,0,4) := by
  rw [← ScalarWords.canonical bs size,order_words]
  unfold ScalarWords.reduced
  suffices h : ∀ u, List.length u = 4 →
      compareLimbs 4 4 u ScalarWords.modulus =
        some (!flags true u ScalarWords.modulus).toNat ∧
        terminal u ScalarWords.modulus =
          some (33,(!flags true u ScalarWords.modulus).toNat,0,4) by
    exact h _ (ScalarWords.count ..)
  intro u len
  obtain _|⟨a,_|⟨b,_|⟨c,_|⟨d,_|⟨e,t⟩⟩⟩⟩⟩ := u <;>
    simp only [List.length_cons,List.length_nil] at len
  all_goals first | omega | exact templateTrace ..

namespace Wrapper

inductive Val where
  | dead
  | uninit
  | input (bs : Bytes)
  | limbs (xs : List UInt64)
  | array (i : Nat)
  | slice (source : Option Nat)
  | raw (source : Option Nat)
  | ptr (source : Option Nat)
  | word (w : Nat)
  | test (b : Bool)
  | scalar (s : Nat)
  | result (s : Option Nat)

/-- An assignment shadows the previous value of a local. A move
leaves live, uninitialized storage. Both dead and uninitialized
storage fail any instruction requiring a value. -/
abbrev Store := List (Nat × Val)
def read (f : Store) (i : Nat) := (f.lookup i).getD .dead

def write (f : Store) (i : Nat) (v : Val) : Option Store :=
  match read f i with
  | .dead => none
  | _ => some ((i,v)::f)

def op (f : Store) : ScalarOp → Option Store
  | .live i =>
    match read f i with
    | .dead => some ((i,.uninit)::f)
    | _ => none
  | .dead i => write f i .dead
  | .borrow i j => do
    let .limbs _ := read f j | none
    write f i (.array j)
  | .unsize i j => do
    let .array n := read f j | none
    write f i (.slice (some n))
  | .order i => write f i (.slice none)
  | .raw i j => do
    let .slice n := read f j | none
    write f i (.raw n)
  | .cast i j => do
    let .raw n := read f j | none
    write f i (.ptr n)
  | .ne i j k => do
    let .word n := read f j | none
    write ((j,.uninit)::f) i (.test (n != k))
  | .wrap i j => do
    let .limbs xs := read f j | none
    write f i (.scalar (value xs))
  | .someScalar i j => do
    let .scalar n := read f j | none
    write f i (.result (some n))
  | .noneScalar i => write f i (.result none)

def deref (f : Store) (i : Nat) : Option (List UInt64) :=
  match read f i with
  | .ptr none => some promoted
  | .ptr (some j) =>
    match read f j with
    | .limbs xs => some xs
    | _ => none
  | _ => none

abbrev Reply := Option (Option Nat)

def finish (f : Store) : Reply := do
  let .result s := read f 0 | none
  guard ((List.range 11).all fun i => match read f (i+2) with | .dead => true | _ => false)
  return s

def leave (next : Nat → Store → Reply) (f : Store) : ScalarEnd → Reply
  | .convert d i n true => do
    let .input bs := read f i | none
    let xs ← chunks bs
    next n (← write ((i,.uninit)::f) d (.limbs xs))
  | .compare a i b j d n false => do
    let xs ← deref f i
    let ys ← deref f j
    let w ← compareLimbs a b xs ys
    next n (← write f d (.word w))
  | .branch i k yes no => do
    let .test b := read f i | none
    next (if b.toNat = k then yes else no) f
  | .go n => next n f
  | .done => finish f
  | _ => none

def walk (code : List ScalarBlock) : Nat → Nat → Store → Reply
  | 0,_,_ => none
  | fuel+1,pc,f => do
    let b ← code[pc]?
    let g ← b.body.foldlM op f
    leave (walk code fuel) g b.term

def initial (bs : Bytes) : Store := [(0,.uninit),(1,.input bs)]

def compared (bs : Bytes) (xs : List UInt64) (w : Nat) : Store :=
  [(4,.word w),(12,.dead),(10,.ptr none),(12,.raw none),(12,.uninit),(10,.uninit),
    (11,.dead),(9,.ptr (some 2)),(11,.raw (some 2)),(11,.uninit),(9,.uninit),
    (7,.slice none),(7,.uninit),(5,.slice (some 2)),(6,.array 2),(6,.uninit),
    (5,.uninit),(4,.uninit),(3,.uninit),(2,.limbs xs),(1,.uninit),(2,.uninit)] ++ initial bs

theorem loaded (bs : Bytes) :
    walk scalarBody 5 0 (initial bs) =
      (chunks bs).bind fun xs =>
        (compareLimbs 4 4 xs promoted).bind fun w =>
          walk scalarBody 3 2 (compared bs xs w) := by rfl

theorem returned (bs : Bytes) (xs : List UInt64) (b : Bool) :
    walk scalarBody 3 2 (compared bs xs b.toNat) =
      some (if b then some (value xs) else none) := by cases b <;> rfl

end Wrapper

def scalar (bs : Bytes) : Option (Option Nat) :=
  Wrapper.walk scalarBody 5 0 (Wrapper.initial bs)

theorem scalar_eq (bs : Bytes) (size : bs.length = 32) :
    scalar bs = DeployMir.values.scalar bs := by
  rw [scalar,Wrapper.loaded,chunks_eq _ size,Option.bind_some,(compares _ size).1,
    Option.bind_some,Wrapper.returned,ScalarWords.read _ _ size]
  simp only [DeployMir.values,decide_eq_true_eq]

#print axioms assembled
#print axioms order_words
#print axioms templateTrace
#print axioms compares
#print axioms Wrapper.loaded
#print axioms Wrapper.returned
#print axioms scalar_eq
end Fastpq.Security.DeployScalar
