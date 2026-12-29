import Fastpq.Security.LoadedImage

/-! Branch projection for the verifier below the reporting wrapper.
Each record represents the same object instruction in the two linked
monomorphizations. The decoder recognizes the full A64 branch class before
discarding data operations. A local branch uses the instruction address,
not the address of its successor. A BL uses its signed displacement and
must land at the captured symbol. External calls have normal returns here.
The projection tracks discriminants and the return tag, not arbitrary data. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(

namespace Fastpq.Security.BodyDecoder
open MirTranslation
open Link.LoadedImage
set_option maxRecDepth 8192
set_option maxHeartbeats 12000000

inductive Code where
  | closure | decoded | bound
  deriving DecidableEq, Repr

/-- A call can supply a fallible operand, propagate the result of the
next function or write the residual into the current return slot. -/
inductive Role where
  | input (s : Site)
  | forward (s : Site)
  | residual | branch | advance | panic | silent

inductive Record where
  | same (word : Nat)
  | page (object axt effect : Nat)
  | call (axt effect destA destE : Nat) (role : Role)

structure Bases where
  axt : Nat
  effect : Nat

inductive Op where
  | jump (dest : Nat)
  | input (s : Site)
  | forward (s : Site)
  | branch | advance
  | tag16 (dest : Nat)
  | niche (dest : Nat)
  | different (dest : Nat)
  | present (dest : Nat)
  | query (dest : Nat)
  | carry (dest : Nat)
  | fill (dest : Nat)
  | result (success : Bool)
  | ret | trap | invalid

abbrev Table := List (Nat × Op)

def target (i raw bits : Nat) :=
  if raw < 2^(bits-1) then i + raw else i + raw - 2^bits

theorem displacement {i raw bits : Nat}
    (valid : 2^(bits-1) ≤ raw → 2^bits ≤ i + raw) :
    (target i raw bits : Int) - i =
      if raw < 2^(bits-1) then (raw : Int) else (raw : Int) - (2:Nat)^bits := by
  unfold target
  split <;> omega

def pageOnly (before after : Nat) : Bool :=
  (before / 2^24 == 0x90 && after / 2^24 % 32 == 0x10 &&
    before % 32 == after % 32 && after / 2^31 == 1) ||
  (before / 2^22 == 0x244 && after / 2^22 == 0x244 &&
    before % 1024 == after % 1024)

def goes (pc word dest : Nat) : Bool :=
  bl pc.toUInt64 word.toUInt32 == some (dest.toUInt64,pc.toUInt64 + 4)

theorem shifted {pc word dest : Nat} (ok : goes pc word dest = true) (slide : UInt64) :
    bl (pc.toUInt64 + slide) word.toUInt32 =
      some (dest.toUInt64 + slide,pc.toUInt64 + 4 + slide) := by
  unfold goes at ok
  rw [translated,eq_of_beq ok]
  rfl

def call : Role → Option Op
  | .input s => some (.input s)
  | .forward s => some (.forward s)
  | .residual => some (.result false)
  | .branch => some .branch
  | .advance => some .advance
  | .panic => some .trap
  | .silent => none

/-- Most recent instruction first. A niche discriminant uses the carry
from adding one. A u16 Try tag uses zero-extension and comparison to 65535. -/
def testBit (back : List Nat) (dest : Nat) : Op :=
  match back with
  | 0x9a9f07e8::0x6b090108::0x529fffe9::0x53003d08::load::_ =>
      if load / 2^22 = 0x1e5 ∧ load % 32 = 8 then .tag16 dest else .invalid
  | 0x9a9f1508::0xb1000529::0xd2800008::load::_ =>
      if load / 2^22 = 0x3e5 ∧ load % 32 = 9 then .niche dest else .invalid
  | 0xb9430fe8::_ => .different dest
  | 0x9a9f07e8::0xf1000108::0xf9488be8::_ => .present dest
  | _ => .invalid

def flags (back : List Nat) (dest cond : Nat) : Op :=
  match cond,back with
  | 0,0xf1000908::0xf94b7be8::_ => .query dest
  | 1,0xeb090108::0xf90113e8::0xf9411be8::0xf94117e9::_ => .fill dest
  | 3,0xeb090108::_::a::_ =>
    if [0x8b080128,0x91002528,0x91000528].contains a then .carry dest else .invalid
  | _,_ => .invalid

def step (back : List Nat) (i w : Nat) : Option Op :=
  if w / 2^26 % 8 = 5 then
    if w / 2^26 = 5 then some (.jump (target i (w % 2^26) 26))
    else if w / 2^19 = 0x6e0 ∧ w % 32 = 8 then
      some (testBit back (target i (w / 32 % 2^14) 14))
    else if w / 2^24 = 0x54 then
      some (flags back (target i (w / 32 % 2^19) 19) (w % 32))
    else if w = 0xd65f03c0 then some .ret
    else if w = 0xd4200020 then some .trap
    else some .invalid
  else if w = 0xf900011f ∧ back.head? = some 0xf94197e8 then some (.result true)
  else if w = 0xf9000128 ∧ back.head? = some 0x52800028 then some (.result false)
  else none

def read (base : Bases) (i : Nat) (back : List Nat) : Record → Option Op
  | .same w => if w < 2^32 then step back i w else some .invalid
  | .page w a b => if pageOnly w a && pageOnly w b then none else some .invalid
  | .call a b x y role =>
    if goes (base.axt + 4*i) a x && goes (base.effect + 4*i) b y then call role
    else some .invalid

def word : Record → Nat
  | .same w => w
  | .page w .. => w
  | .call .. => 0x94000000

def scan (base : Bases) : Nat → List Nat → List Record → Table
  | _,_,[] => []
  | i,back,r::rs =>
    let tail := scan base (i+1) (word r :: back) rs
    match read base i back r with
    | none => tail
    | some op => (i,op) :: tail

end Fastpq.Security.BodyDecoder
