import FastpqDeployReduceChunks

/-! The three generated blocks for Scalar::reduce_from_le_bytes. X0 and
X2 refer to distinct live arrays. The inline operation reads the source
through X2, consumes the X1 length, and fills the four-word field of the
scalar through X0. The final move reads that same field. -/
namespace Fastpq.Security.DeployReduce
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open ScalarWords (load value)
open SignatureInput (order)
set_option maxRecDepth 20000
set_option maxHeartbeats 1200000

namespace Wrapper

inductive Kind where
  | array | slice | raw | thin
  deriving DecidableEq

inductive Val where
  | dead | uninit
  | input (bs : Bytes)
  | words (xs : List UInt64)
  | scalar (xs : List UInt64)
  | ref (kind : Kind) (owner : Nat) (writable : Bool)

abbrev Store := List (Nat × Val)

def initial (bs : Bytes) : Store := [(0,.uninit),(1,.input bs)]

def read (s : Store) (i : Nat) := (s.lookup i).getD .dead

def write (s : Store) (i : Nat) (v : Val) : Option Store :=
  match read s i with
  | .dead => none
  | _ => some ((i,v)::s)

def view (s : Store) (i : Nat) (kind : Kind) (w : Bool) : Option Nat := do
  let .ref k owner writable := read s i | none
  guard (k = kind ∧ w = writable)
  return owner

/-- The retained borrows span whole arrays. Each local in this graph has
one storage lifetime, and a move leaves it uninitialized until release. -/
def op (s : Store) : Op → Option Store
  | .live i =>
    match s.lookup i with
    | none => some ((i,.uninit)::s)
    | some _ => none
  | .dead i => write s i .dead
  | .fill i n len => do
    guard (n < 2^64)
    write s i (.words (List.replicate len n.toUInt64))
  | .wrap i j => do
    let .words xs := read s j | none
    guard (xs.length = 4)
    write ((j,.uninit)::s) i (.scalar xs)
  | .field i j n w => do
    let .scalar xs := read s j | none
    guard (xs.length = n)
    write s i (.ref .array j w)
  | .borrow i j w => do
    let .words _ := read s j | none
    write s i (.ref .array j w)
  | .unsize i j w => do
    let owner ← view s j .array w
    write s i (.ref .slice owner w)
  | .raw i j w => do
    let owner ← view s j .slice w
    write s i (.ref .raw owner w)
  | .cast i j w => do
    let owner ← view s j .raw w
    write s i (.ref .thin owner w)
  | .transfer i j => do
    let .scalar xs := read s j | none
    write ((j,.uninit)::s) i (.scalar xs)

def finish (s : Store) : Option Nat := do
  let .scalar xs := read s 0 | none
  let .uninit := read s 1 | none
  guard ((List.range 11).all fun i => match read s (i+2) with | .dead => true | _ => false)
  guard (xs.length = 4)
  return value xs

def leave (reduce : List UInt64 → Option Nat) (next : Nat → Store → Option Nat)
    (s : Store) : End → Option Nat
  | .convert dst src pc true => do
    let .input bs := read s src | none
    let xs ← chunks bs
    next pc (← write ((src,.uninit)::s) dst (.words xs))
  | .assembly dst len src regs pc false => do
    let d ← view s dst .thin true
    let r ← view s src .thin false
    guard (d ≠ r ∧ regs = [10,11,12,13,3,4,5,6,7,8,9])
    let .scalar out := read s d | none
    let .words xs := read s r | none
    guard (out.length = 4)
    guard (xs.length = len)
    let result ← reduce xs
    guard (result < 2^256)
    next pc (← write s d (.scalar (load 4 (writeLE 32 result))))
  | .done => finish s
  | _ => none

def walk (code : List Block) (reduce : List UInt64 → Option Nat) :
    Nat → Nat → Store → Option Nat
  | 0,_,_ => none
  | fuel+1,pc,s => do
    let b ← code[pc]?
    let t ← b.body.foldlM op s
    leave reduce (walk code reduce fuel) t b.term

theorem executed (reduce : List UInt64 → Option Nat) (bs : Bytes) :
    walk program reduce 3 0 (initial bs) = (do
      let xs ← chunks bs
      guard (xs.length = 8)
      let result ← reduce xs
      guard (result < 2^256)
      return value (load 4 (writeLE 32 result))) := by rfl

end Wrapper

def call (reduce : List UInt64 → Option Nat) (bs : Bytes) : Option Nat :=
  Wrapper.walk program reduce 3 0 (Wrapper.initial bs)

theorem call_eq (bs : Bytes) (len : bs.length = 64) (reduce : List UInt64 → Option Nat)
    (good : ∀ xs : List UInt64, xs.length = 8 → reduce xs = some (ScalarWords.value xs % order)) :
    call reduce bs = DeployMir.values.reduce bs := by
  have answer := good (load 8 bs) (ScalarWords.count ..)
  rw [ScalarWords.read 8 bs len] at answer
  have fits : DecoderRefinement.little bs % order < 2^256 :=
    Nat.lt_trans (Nat.mod_lt _ (by decide)) (by decide)
  simp only [call,Wrapper.executed,chunks_eq bs len,Option.bind_eq_bind,Option.bind_some,
    ScalarWords.count,guard,↓reduceIte,Option.pure_def,answer,fits]
  rw [ScalarWords.read 4 _ (CompactFields.width ..),CompactFields.little_write _ _ fits]
  rfl

#print axioms Wrapper.executed
#print axioms call_eq
end Fastpq.Security.DeployReduce
