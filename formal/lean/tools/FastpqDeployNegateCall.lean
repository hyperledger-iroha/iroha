import FastpqDeployNegateCode

/-! Execute the five generated EdwardsPoint::negate blocks around an
inline operation on the first four limbs. Views use offsets and lengths
in u64s, keeping their originating storage slot through each cast. -/
namespace Fastpq.Security.DeployNegate
open SignatureInput (Point decodePoint affine prime)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
set_option maxRecDepth 24000
set_option maxHeartbeats 1400000

namespace Wrapper

structure View where
  owner : Nat
  off : Nat
  len : Nat
  writable : Bool

inductive Kind where
  | array | slice | rawSlice | thin | rawArray
  deriving DecidableEq

inductive Val where
  | dead | uninit | unit
  | point (data : Bytes)
  | words (len : Nat) (data : Bytes)
  | ref (kind : Kind) (v : View)
  | ok (v : View)

abbrev Store := List (Nat × Val)

def initial (p : Point) : Store :=
  [(0,.uninit),(1,.point (writeLE 32 p.x ++ writeLE 32 p.y)),
   (8,.uninit),(13,.uninit),(20,.uninit),(24,.uninit)]

def read (s : Store) (i : Nat) := (s.lookup i).getD .dead

def write (s : Store) (i : Nat) (v : Val) : Option Store :=
  match read s i with
  | .dead => none
  | _ => some ((i,v)::s)

def view (s : Store) (i : Nat) (k : Kind) (w : Bool) : Option View := do
  let .ref form v := read s i | none
  guard (form = k ∧ v.writable = w)
  return v

def load (s : Store) (v : View) : Option Bytes := do
  let data ← match read s v.owner with
    | .point bs => if v.writable then none else some bs
    | .words _ bs => some bs
    | _ => none
  guard (8*(v.off+v.len) ≤ data.length)
  return (data.drop (8*v.off)).take (8*v.len)

def store (s : Store) (v : View) (bs : Bytes) : Option Store := do
  let .words n data := read s v.owner | none
  guard (v.writable ∧ 8*(v.off+v.len) ≤ data.length ∧ bs.length = 8*v.len)
  write s v.owner (.words n (data.take (8*v.off) ++ bs ++ data.drop (8*(v.off+v.len))))

/-- All managed locals in this projection have one storage interval.
The two pointer locals and two unit destinations without StorageLive
start live. Neither a move nor StorageDead revives an older binding. -/
def op (s : Store) : Op → Option Store
  | .live i =>
    match s.lookup i with
    | none => some ((i,.uninit)::s)
    | some _ => none
  | .dead i => write s i .dead
  | .field i j len => do
    let .point data := read s j | none
    guard (data.length = 8*len)
    write s i (.ref .array ⟨j,0,len,false⟩)
  | .borrow i j w => do
    let .words n data := read s j | none
    guard (data.length = 8*n)
    write s i (.ref .array ⟨j,0,n,w⟩)
  | .unsize i j w _ => do
    -- AsCast and Implicit have the same array-to-slice action here.
    let v ← view s j .array w
    write s i (.ref .slice v)
  | .raw i j w => do
    let .ref form v := read s j | none
    guard ((form = .slice ∨ form = .rawSlice) ∧ v.writable = w)
    write s i (.ref .rawSlice v)
  | .cast i j w => do
    let v ← view s j .rawSlice w
    write s i (.ref .thin v)
  | .slice i j len w => do
    let v ← view s j .thin w
    guard (len ≤ v.len)
    write s i (.ref .rawSlice {v with len})
  | .castArray i j len => do
    let v ← view s j .rawSlice false
    guard (len = v.len)
    write s i (.ref .rawArray v)
  | .reborrow i j w => do
    let .ref form v := read s j | none
    guard (v.writable = w)
    let k ← match form with
      | .rawSlice => some Kind.slice
      | .rawArray => some Kind.array
      | _ => none
    write s i (.ref k v)
  | .ok i j => do
    let v ← view s j .array false
    write s i (.ok v)
  | .fill i value len => do
    guard (value < 2^64)
    write s i (.words len (List.replicate len (writeLE 8 value)).flatten)
  | .offset i j delta => do
    let .ref .thin v := read s j | none
    guard (delta ≤ v.len)
    write s i (.ref .thin {v with off := v.off+delta, len := v.len-delta})
  | .copy i j => do
    let .words n bs := read s j | none
    write s i (.words n bs)
  | .wrap i j => do
    let .words 8 bs := read s j | none
    guard (bs.length = 64)
    write ((j,.uninit)::s) i (.point bs)

def finish (s : Store) : Option Bytes := do
  let .point bs := read s 0 | none
  let .unit := read s 8 | none
  let .unit := read s 13 | none
  guard ((List.range 44).all fun n =>
    let i := n+2
    [8,13,20,24].contains i || match read s i with
      | .dead => true
      | _ => false)
  return bs

def leave (neg : Bytes → Option Nat) (next : Nat → Store → Option Bytes)
    (s : Store) : End → Option Bytes
  | .unwrap dst src pc true => do
    let .ok v := read s src | none
    guard (v.len = 4)
    next pc (← write ((src,.uninit)::s) dst (.ref .array v))
  | .assembly dst src regs pc false => do
    let d ← view s dst .thin true
    let r ← view s src .thin false
    guard (regs = [2,3,4,5,6,7] ∧ d.owner ≠ r.owner ∧ d.len = 4 ∧ r.len = 4)
    let bytes ← load s r
    let x ← neg bytes
    next pc (← store s d (writeLE 32 x))
  | .copySlice unit dst src pc true => do
    let d ← view s dst .slice true
    let r ← view s src .slice false
    guard (d.owner ≠ r.owner ∧ d.len = r.len)
    let t ← store s d (← load s r)
    next pc (← write ((dst,.uninit)::(src,.uninit)::t) unit .unit)
  | .done => finish s
  | _ => none

def walk (code : List Block) (neg : Bytes → Option Nat) : Nat → Nat → Store → Option Bytes
  | 0,_,_ => none
  | fuel+1,pc,s => do
    let b ← code[pc]?
    let t ← b.body.foldlM op s
    leave neg (walk code neg fuel) t b.term

theorem executed (neg : Bytes → Option Nat) (p : Point) :
    walk program neg 5 0 (initial p) =
      (neg (writeLE 32 p.x)).bind fun x => some (writeLE 32 x ++ writeLE 32 p.y) := by rfl

end Wrapper

def call (neg : Bytes → Option Nat) (p : Point) : Option Point := do
  let bs ← Wrapper.walk program neg 5 0 (Wrapper.initial p)
  return affine (little (bs.take 32)) (little (bs.drop 32))

theorem call_eq {key : Bytes} {p : Point} (ok : decodePoint key = some p)
    (neg : Bytes → Option Nat) (h : neg (writeLE 32 p.x) = some (SignatureInput.neg p.x)) :
    call neg p = DeployMir.values.negate p := by
  have hy := (AffineArgs.decoded ok).2.1
  have hx : SignatureInput.neg p.x < prime := Nat.mod_lt _ (by decide)
  rw [call,Wrapper.executed,h,Option.bind_some]
  change some (affine (little (writeLE 32 (SignatureInput.neg p.x)))
    (little (writeLE 32 p.y))) = _
  rw [AffineArgs.read _ hx,AffineArgs.read _ hy,AffineArgs.point ok]
  rfl

#print axioms Wrapper.executed
#print axioms call_eq
end Fastpq.Security.DeployNegate
