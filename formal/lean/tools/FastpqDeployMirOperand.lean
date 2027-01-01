import FastpqDeployMirControl

/-! Operand language for the optimized Graviola verifier. Each use
records whether MIR copies or moves the source. The inline call has a
destination pointer, unlike the Rust calls that assign to locals. -/
namespace Fastpq.Security.DeployMir

structure Arg where
  slot : Nat
  moved : Bool
  deriving DecidableEq, Repr

inductive Expr where
  | unsizeSig
  | field (index : Nat)
  | metadata
  | discr
  | borrow
  | pointField
  | keyField
  | unsizeKey
  | zeroArray (value width : Nat)
  | point
  | limbs (mutableRef : Bool) (width : Nat)
  | unsizeLimbs (mutableRef : Bool)
  | rawLimbs (mutableRef : Bool)
  | castLimbs (mutableRef : Bool)
  | compressed
  | okUnit
  | badSignature
  | rawBytes
  | castBytes (width : Nat)
  | reborrow
  | okArray
  | wrongLength
  | errScalar
  | unwrapErr
  | residual
  | stop
  | unwrapBreak
  | eqInt (n : Nat)
  | errReturn
  | unwrapSome
  | okScalar
  | unwrapOk
  | proceed
  | unwrapContinue
  | transfer
  deriving DecidableEq, Repr

inductive Statement where
  | live (n : Nat)
  | dead (n : Nat)
  | assign (dst : Nat) (op : Expr) (inputs : List Arg)
  | assume (test : Arg)
  deriving DecidableEq, Repr

inductive Term where
  | call (dst : Nat) (service : Service) (args : List Arg) (imm : Option Nat) (next : Nat) (unwind : Bool)
  | assembly (args : List Arg) (clobbers : List Nat) (next : Nat) (unwind : Bool)
  | branch (test : Arg) (cases : List (Nat × Nat)) (fallback : Nat)
  | go (next : Nat)
  | impossible
  | done
  deriving DecidableEq, Repr

structure Code where
  body : List Statement
  term : Term
  deriving DecidableEq, Repr

def access (args : List Arg) (dst : Option Nat) : Event :=
  .use (args.map Arg.slot) ((args.filter Arg.moved).map Arg.slot) dst

def Statement.erase : Statement → Event
  | .live n => .live n
  | .dead n => .dead n
  | .assign dst _ args => access args (some dst)
  | .assume test => access [test] none

/-- The earlier storage projection records the inline output as local
40. The value interpreter must separately follow the pointer in X0. -/
def Term.erase : Term → List Event × Exit
  | .call dst svc args _ n u => ([access args (some dst)],.call svc n u)
  | .assembly args _ n u => ([access args (some 40)],.call .group n u)
  | .branch a cases alt => ([access [a] none],.branch cases alt)
  | .go n => ([],.go n)
  | .impossible => ([],.impossible)
  | .done => ([.use [0] [] none],.done)

def Code.erase (b : Code) : Block :=
  ⟨b.body.map Statement.erase ++ b.term.erase.1,b.term.erase.2⟩

theorem moved_read {args : List Arg} {i : Nat}
    (h : i ∈ (args.filter Arg.moved).map Arg.slot) : i ∈ args.map Arg.slot := by
  obtain ⟨a,mem,rfl⟩ := List.mem_map.mp h
  exact List.mem_map_of_mem (List.mem_filter.mp mem).1

theorem access_subset (args : List Arg) (dst : Option Nat) :
    ∃ reads moves, access args dst = .use reads moves dst ∧ (∀ i ∈ moves, i ∈ reads) :=
  ⟨_,_,rfl,fun _ mem => moved_read mem⟩

#print axioms moved_read
#print axioms access_subset
end Fastpq.Security.DeployMir
