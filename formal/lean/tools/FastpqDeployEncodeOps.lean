import FastpqDeployChallengeService

/-! Operations of the optimized EdwardsPoint::compress. The immutable
point has eight native u64 words. The temporary byte slices retain their
storage owners, byte offsets, lengths and mutability through pointer casts. -/
namespace Fastpq.Security.DeployEncode
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)

inductive Op where
  | live (i : Nat)
  | dead (i : Nat)
  | index (dst src width offset minimum : Nat)
  | bitAnd (dst src mask : Nat)
  | shl (dst src count : Nat)
  | bitOr (dst left right : Nat)
  | fill (dst value len : Nat)
  | wrap (dst src : Nat)
  | field (dst src len : Nat)
  | unsize (dst src : Nat) (w asCast : Bool)
  | raw (dst src : Nat)
  | cast (dst src : Nat)
  | offset (dst src delta : Nat)
  | slice (dst src len : Nat)
  | reborrow (dst src : Nat)
  | transmute (dst src len : Nat)
  | borrow (dst src : Nat)
  | transfer (dst src : Nat)
  deriving DecidableEq, Repr

inductive End where
  | copySlice (unit dst src next : Nat) (unwind : Bool)
  | done
  deriving DecidableEq, Repr

structure Block where
  body : List Op
  term : End
  deriving DecidableEq, Repr

namespace Wrapper

structure View where
  owner : Nat
  off : Nat
  len : Nat
  writable : Bool

inductive Kind where
  | array | slice | rawSlice | thin
  deriving DecidableEq

inductive Val where
  | dead | uninit | unit
  | point (data : List UInt64)
  | word (value : UInt64)
  | array (data : Bytes)
  | wrapped (data : Bytes)
  | ref (kind : Kind) (v : View)

abbrev Store := List (Nat × Val)

/-- Locals 13, 19, 25 and 31 receive the unit results. Local 2 appears
only in a DBG comment. The other temporaries have explicit lifetimes. -/
def initial (xs : List UInt64) : Store :=
  [(0,.uninit),(1,.point xs),(2,.uninit),(13,.uninit),(19,.uninit),(25,.uninit),(31,.uninit)]

def read (s : Store) (i : Nat) := (s.lookup i).getD .dead

def write (s : Store) (i : Nat) (v : Val) : Option Store :=
  match read s i with
  | .dead => none
  | _ => some ((i,v)::s)

def view (s : Store) (i : Nat) (kind : Kind) (w : Bool) : Option View := do
  let .ref k v := read s i | none
  guard (k = kind ∧ v.writable = w)
  return v

/-- Each temporary has one storage interval. A move invalidates the
source until release. Array indices include the MIR minimum length. -/
def op (s : Store) : Op → Option Store
  | .live i =>
    match s.lookup i with
    | none => some ((i,.uninit)::s)
    | some _ => none
  | .dead i => write s i .dead
  | .index i j width k minimum => do
    let .point xs := read s j | none
    guard (width = xs.length ∧ k < minimum ∧ minimum ≤ width)
    let x ← xs[k]?
    write s i (.word x)
  | .bitAnd i j mask => do
    let .word x := read s j | none
    guard (mask < 2^64)
    write s i (.word (x &&& mask.toUInt64))
  | .shl i j k => do
    let .word x := read s j | none
    guard (k < 64)
    write s i (.word (x <<< k.toUInt64))
  | .bitOr i j k => do
    let .word x := read s j | none
    let t := (j,Val.uninit)::s
    let .word y := read t k | none
    write ((k,.uninit)::t) i (.word (x ||| y))
  | .fill i value len => do
    guard (value < 256)
    write s i (.array (List.replicate len value.toUInt8))
  | .wrap i j => do
    let .array bs := read s j | none
    guard (bs.length = 32)
    write ((j,.uninit)::s) i (.wrapped bs)
  | .field i j len => do
    let .wrapped bs := read s j | none
    guard (bs.length = len)
    write s i (.ref .array ⟨j,0,len,true⟩)
  | .unsize i j w _ => do
    -- AsCast and Implicit both preserve this array's extent.
    let v ← view s j .array w
    write s i (.ref .slice v)
  | .raw i j => do
    let v ← view s j .slice true
    write s i (.ref .rawSlice v)
  | .cast i j => do
    let v ← view s j .rawSlice true
    write s i (.ref .thin v)
  | .offset i j delta => do
    let v ← view s j .thin true
    guard (delta ≤ v.len)
    write s i (.ref .thin {v with off := v.off+delta, len := v.len-delta})
  | .slice i j len => do
    let v ← view s j .thin true
    guard (len ≤ v.len)
    write s i (.ref .rawSlice {v with len})
  | .reborrow i j => do
    let v ← view s j .rawSlice true
    write s i (.ref .slice v)
  | .transmute i j len => do
    let .word x := read s j | none
    guard (len = 8)
    write s i (.array (writeLE 8 x.toNat))
  | .borrow i j => do
    let .array bs := read s j | none
    write s i (.ref .array ⟨j,0,bs.length,false⟩)
  | .transfer i j => do
    let .wrapped bs := read s j | none
    write ((j,.uninit)::s) i (.wrapped bs)

/-- In this routine each copy consumes two slice references. The
destination belongs to the wrapped output, the source to a temporary
byte array. Equal extents and nonoverlap are checked before the write. -/
def copySlice (s : Store) (unit dst src : Nat) : Option Store := do
  let d ← view s dst .slice true
  let r ← view s src .slice false
  let .wrapped old := read s d.owner | none
  let .array buf := read s r.owner | none
  guard (d.owner ≠ r.owner ∧ d.len = r.len ∧ d.off+d.len ≤ old.length ∧ r.off+r.len ≤ buf.length)
  let bs := (buf.drop r.off).take r.len
  let t ← write s d.owner (.wrapped (old.take d.off ++ bs ++ old.drop (d.off+d.len)))
  write ((dst,.uninit)::(src,.uninit)::t) unit .unit

end Wrapper
end Fastpq.Security.DeployEncode
