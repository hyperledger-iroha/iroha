import FastpqStrictFieldBytes

/-! Lift the Rust Fp operations to the strict-point predicate, keeping
the actual tight limbs across calls. The projection theorem compares
against the executable arithmetic model used by SignatureInput. -/

-- Rust: crates/iroha_crypto/src/signature/ed25519/strict_point.rs::fn sqrt(z: Fp)
-- Rust: crates/iroha_crypto/src/signature/ed25519/strict_point.rs::fn in_prime_preimage(
-- Rust: crates/iroha_crypto/src/signature/ed25519/strict_point.rs::pub(crate) fn is_strict_encoding(
namespace Fastpq.Security.StrictField
open SignatureInput (prime)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1250000
set_option maxRecDepth 8192

structure Fp where
  raw : Limbs
  tight : Tight raw

def val (x : Fp) := value x.raw

def plusF (x y : Fp) : Fp := ⟨plus x.raw y.raw,(plus_eq x.tight y.tight).1⟩
def subF (x y : Fp) : Fp := ⟨minus x.raw y.raw,(minus_eq x.tight y.tight).1⟩
def negF (x : Fp) : Fp := ⟨opp x.raw,(opp_eq x.tight).1⟩
def mulF (x y : Fp) : Fp :=
  ⟨times x.raw y.raw,(times_eq (relax x.tight) (relax y.tight)).1⟩
def sqF (x : Fp) : Fp := ⟨sq x.raw,(sq_eq (relax x.tight)).1⟩
def eqF (x y : Fp) : Bool := equal x.raw y.raw
def zeroF : Fp := ⟨zero,by unfold Tight Bound zero B; decide⟩
def oneF : Fp := ⟨one,by unfold Tight Bound one B; decide⟩

theorem val_lt (x : Fp) : val x < prime := Nat.mod_lt _ (by decide)
theorem val_plus (x y : Fp) : val (plusF x y) = (val x + val y)%prime :=
  (plus_eq x.tight y.tight).2
theorem val_sub (x y : Fp) : val (subF x y) = SignatureInput.sub (val x) (val y) :=
  (minus_eq x.tight y.tight).2
theorem val_neg (x : Fp) : val (negF x) = SignatureInput.neg (val x) := (opp_eq x.tight).2
theorem val_mul (x y : Fp) : val (mulF x y) = SignatureInput.mul (val x) (val y) :=
  (times_eq (relax x.tight) (relax y.tight)).2
theorem val_sq (x : Fp) : val (sqF x) = SignatureInput.square (val x) :=
  (sq_eq (relax x.tight)).2
theorem val_equal (x y : Fp) : eqF x y = true ↔ val x = val y := equal_iff x.tight y.tight
theorem val_zero : val zeroF = 0 := rfl
theorem val_one : val oneF = 1 := rfl

def sqN (x : Fp) : Nat → Fp
  | 0 => x
  | n+1 => sqF (sqN x n)

theorem val_sqN (x : Fp) (n : Nat) :
    val (sqN x n) = SignatureInput.squares (val x) n := by
  induction n with
  | zero => rw [sqN,SignatureInput.squares,Nat.mod_eq_of_lt (val_lt x)]
  | succ n ih => rw [sqN,val_sq,ih,SignatureInput.squares]

def pow58F (x : Fp) : Fp :=
  let z2 := sqF x
  let z9 := mulF (sqN z2 2) x
  let t5 := mulF (sqN (mulF z9 z2) 1) z9
  let t10 := mulF (sqN t5 5) t5
  let t20 := mulF (sqN t10 10) t10
  let t40 := mulF (sqN t20 20) t20
  let t50 := mulF (sqN t40 10) t10
  let t100 := mulF (sqN t50 50) t50
  let t200 := mulF (sqN t100 100) t100
  let t250 := mulF (sqN t200 50) t50
  mulF (sqN t250 2) x

theorem val_pow58 (x : Fp) : val (pow58F x) = SignatureInput.pow58 (val x) := by
  simp only [pow58F,SignatureInput.pow58,SignatureInput.extend,val_mul,val_sqN,val_sq,
    Nat.mod_eq_of_lt (val_lt x)]

def decode (key : Bytes) (h : key.length = 32) : Fp :=
  ⟨fromBytes key,(fromBytes_eq key h).1⟩

theorem val_decode (key : Bytes) (h : key.length = 32) :
    val (decode key h) = SignatureInput.yPart key % prime :=
  congrArg (· % prime) (fromBytes_eq key h).2

def constant (k : Nat) := decode (writeLE 32 k) (CompactFields.width ..)

theorem val_constant (k : Nat) (h : k < prime) : val (constant k) = k := by
  have low : k < 2^255 := Nat.lt_trans h (by decide)
  rw [constant,val_decode,SignatureInput.yPart,CompactFields.little_write _ _
    (Nat.lt_trans low (by decide)),Nat.mod_eq_of_lt low,Nat.mod_eq_of_lt h]

def rootF (z : Fp) : Option Fp :=
  let r := mulF (pow58F z) z
  let r2 := sqF r
  if eqF r2 z then some r
  else if eqF r2 (negF z) then some (mulF r (constant SignatureInput.sqrtM1))
  else none

theorem val_root (z : Fp) :
    (rootF z).map val = SignatureInput.root (val z) := by
  simp only [rootF,SignatureInput.root,val_equal,val_sq,val_mul,val_neg,val_pow58]
  split
  · simp only [Option.map_some,val_mul,val_pow58]
  · split
    · simp only [Option.map_some,val_mul,val_pow58,
        val_constant SignatureInput.sqrtM1 (by decide)]
    · rfl

def double (x : Fp) := plusF x x

theorem val_double (x : Fp) : val (double x) = (2*val x)%prime := by
  rw [double,val_plus,Nat.two_mul]

theorem val_four (x : Fp) : val (double (double x)) = (4*val x)%prime := by
  rw [double,val_plus,val_double,← Nat.add_mod,← Nat.add_mul]

theorem mul_left (x y : Nat) :
    SignatureInput.mul (x%prime) y = SignatureInput.mul x y := by
  rw [SignatureInput.mul,SignatureInput.mul,Nat.mod_mul_mod]

theorem mul_right (x y : Nat) :
    SignatureInput.mul x (y%prime) = SignatureInput.mul x y := by
  rw [SignatureInput.mul,SignatureInput.mul,Nat.mul_mod_mod]

theorem sq_mod (x : Nat) :
    SignatureInput.square (x%prime) = SignatureInput.square x := by
  rw [SignatureInput.square,mul_left,mul_right]; rfl

def preimageF (up ru e : Fp) : Bool :=
  let v := plusF up (sqF (double e))
  let line := subF (mulF up (double ru)) (mulF (mulF (constant SignatureInput.slope) e) v)
  let f := mulF (sqF (mulF line v)) v
  eqF (mulF (sqF (pow58F f)) f) oneF

theorem preimage_eq (up ru e : Fp) :
    preimageF up ru e = SignatureInput.preimage (val up) (2*val ru) (val e) := by
  apply Bool.eq_iff_iff.mpr
  simp only [preimageF,SignatureInput.preimage,val_equal,val_one,val_sq,val_mul,val_plus,
    val_double,val_pow58,val_sub,val_constant SignatureInput.slope (by decide),
    mul_right,sq_mod,decide_eq_true_eq]

def candidateF (u e : Fp) (a b : Option Fp) :=
  match a,b with
  | some ru,some rp =>
    let twice := double e
    let up := subF (plusF (double u) (mulF (constant SignatureInput.coeff) (sqF e)))
      (mulF (double twice) rp)
    preimageF up ru e
  | _,_ => false

def candidate (u e : Nat) (a b : Option Nat) :=
  match a,b with
  | some ru,some rp =>
    let up := SignatureInput.sub
      ((2*u + SignatureInput.mul SignatureInput.coeff (SignatureInput.square e))%prime)
      (SignatureInput.mul (4*e) rp)
    SignatureInput.preimage up (2*ru) e
  | _,_ => false

theorem candidate_eq (u e : Fp) (a b : Option Fp) :
    candidateF u e a b = candidate (val u) (val e) (a.map val) (b.map val) := by
  cases a <;> cases b <;> try rfl
  simp only [candidateF,candidate,Option.map_some,preimage_eq,val_sub,val_plus,val_mul,
    val_sq,val_four,val_constant SignatureInput.coeff (by decide),
    mul_left]
  simp only [val_double,Nat.mod_add_mod]

def memberF (y : Fp) :=
  let y2 := sqF y
  let delta := subF oneF y2
  let denom := plusF oneF (mulF (constant SignatureInput.d) y2)
  if eqF delta zeroF = true ∨ eqF y zeroF = true then false else
  let e := subF oneF y
  let u := mulF (constant SignatureInput.aMd) delta
  candidateF u e (rootF u) (rootF (mulF (negF (constant SignatureInput.aMd)) denom))

theorem member_eq (y : Fp) : memberF y = SignatureInput.member (val y) := by
  simp only [memberF,candidate_eq,val_root,val_equal,val_sub,val_one,val_zero,val_mul,
    val_constant SignatureInput.aMd (by decide),val_constant SignatureInput.d (by decide),
    val_neg,val_sq,val_plus]
  rfl

def strict64 (key : Bytes) :=
  if h : key.length = 32 then SignatureInput.canonicalBytes key && memberF (decode key h)
  else false

theorem strict64_eq (key : Bytes) : strict64 key =
    (SignatureInput.canonicalBytes key && SignatureInput.member (SignatureInput.yPart key)) := by
  rw [strict64,SignatureInput.canonicalBytes_eq]
  by_cases good : SignatureInput.canonical key = true
  · have ok : key.length = 32 ∧ SignatureInput.yPart key < prime ∧ _ := of_decide_eq_true good
    simp only [ok.1,↓reduceDIte,member_eq,val_decode,Nat.mod_eq_of_lt ok.2.1]
  · have bad := Bool.eq_false_iff.mpr good
    split <;> simp [bad]

/-- A successful signature uses a key accepted by the five-limb checker. -/
theorem verified {key msg sig} (h : SignatureInput.verifyEd key msg sig = true) :
    strict64 key = true := by
  obtain ⟨p,parsed,_⟩ := SignatureInput.terms.mp h
  obtain ⟨size,small,_,sign,mem,_⟩ := SignatureInput.strict parsed
  rw [strict64_eq,SignatureInput.canonicalBytes_eq,mem,Bool.and_true]
  exact decide_eq_true ⟨size,small,sign⟩

def withLimbs : List Nat → Option Fp
  | [a,b,c,d,e] =>
    if h : a ≤ B ∧ b ≤ B ∧ c ≤ B ∧ d ≤ B ∧ e ≤ B then some ⟨⟨a,b,c,d,e⟩,h⟩ else none
  | _ => none

def triple (x : Limbs) : Limbs := ⟨x.a*3,x.b*3,x.c*3,x.d*3,x.e*3⟩

def display (x : Limbs) : String :=
  String.intercalate "," ([x.a,x.b,x.c,x.d,x.e].map toString) ++ ":" ++
    SignatureInput.hex (toBytes x)

def replay (line : String) : Option String := do
  let [k,l,r] := line.splitOn "\t" | none
  let key ← SignatureInput.parse k.toList
  let x ← withLimbs (← (l.splitOn ",").mapM String.toNat?)
  let y ← withLimbs (← (r.splitOn ",").mapM String.toNat?)
  guard (key.length = 32)
  let a := triple x.raw
  let b := triple y.raw
  let out := [toString (strict64 key),toString (eqF x y),toString (eqF x zeroF)]
  let data := [fromBytes key,x.raw,y.raw,(plusF x y).raw,(subF x y).raw,(negF x).raw,
    carry a,times a b,sq a]
  return String.intercalate "\t" (out ++ data.map display ++
    [SignatureInput.hex (toBytes (pow58F x).raw)])

def cli : IO Unit := do
  let input ← IO.getStdin
  repeat
    let s ← input.getLine
    if s.isEmpty then break
    IO.println ((replay (s.dropEndWhile (· == '\n')).toString).getD "reject")

end Fastpq.Security.StrictField
