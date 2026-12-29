import Fastpq.Security.ReturnedPayment

/-! The uncached single Ed25519 path on a 32-byte transaction digest.
The public-input model evaluates the strict key predicate and checks
the uncofactored equation using modular arithmetic on natural numbers.
SHA-512 compresses one padded block for R || A || M. The Rust replay
checks the compiled typed and borrowed verifiers on signed wires.
TODO: refine the optimized scalar, field, group and SHA-512 kernels and
their platform dispatch to these executable specifications. -/

-- Rust: crates/iroha_data_model/src/account/witness.rs::fn witness_public_key(
-- Rust: crates/iroha_crypto/src/lib.rs::fn parse_public_key_material(
-- Rust: crates/iroha_crypto/src/signature/admission.rs::fn verify(proof:
-- Rust: crates/iroha_crypto/src/signature/ed25519.rs::pub(crate) fn verify_uncached_with_strict_key(
-- Rust: crates/iroha_crypto/src/signature/ed25519.rs::fn equation_terms(
-- Rust: crates/iroha_crypto/src/signature/ed25519.rs::fn verify_equation<
-- Rust: crates/iroha_crypto/src/signature/ed25519/comb.rs::pub(super) fn matches_direct(
-- Rust: crates/iroha_crypto/src/signature/ed25519/strict_point.rs::pub(super) fn is_canonical_encoding(
-- Rust: crates/iroha_crypto/src/signature/ed25519/strict_point.rs::pub(crate) fn is_strict_encoding(
-- Rust: crates/iroha_crypto/src/signature/ed25519/strict_point/field.rs::pub(super) fn pow_p58(
-- Rust: crates/iroha_crypto/src/signature/ed25519/public_key.rs::pub(super) fn parse_array(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn verify_typed_signature_for_signer<

namespace Fastpq.Security.SignatureInput
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DecoderRefinement (little writeLE)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 8192
set_option maxHeartbeats 1000000

def prime : Nat := 2^255 - 19
def order : Nat := 2^252 + 27742317777372353535851937790883648493

-- The five constants of strict_point.rs, decoded little-endian.
def d : Nat := 0x52036cee2b6ffe738cc740797779e89800700a4d4141d8ab75eb4dca135978a3
def aMd : Nat := 0x2dfc9311d490018c7338bf8688861767ff8ff5b2bebe27548a14b235eca68749
def coeff : Nat := 0x2406d9dc56dffce7198e80f2eef3d13000e0149a8283b156ebd69b9426b2f157
def sqrtM1 : Nat := 0x2b8324804fc1df0b2b4d00993dfbd7a72f431806ad2fe478c4ee1b274a0ea0b0
def slope : Nat := 0x45d8ac7ef68a4f6e7513fac4dfe35349bdc14c259150726c870c238f27139da9

/- Scalar SHA-512 compression schedule from sha2 0.11.1.
All additions on UInt64 use the wraparound arithmetic of the Rust core. -/
namespace Sha
structure State where
  a : UInt64
  b : UInt64
  c : UInt64
  d : UInt64
  e : UInt64
  f : UInt64
  g : UInt64
  h : UInt64

def iv : State := ⟨0x6a09e667f3bcc908,0xbb67ae8584caa73b,0x3c6ef372fe94f82b,0xa54ff53a5f1d36f1,
  0x510e527fade682d1,0x9b05688c2b3e6c1f,0x1f83d9abfb41bd6b,0x5be0cd19137e2179⟩

def constants : List UInt64 := [
  0x428a2f98d728ae22,0x7137449123ef65cd,0xb5c0fbcfec4d3b2f,0xe9b5dba58189dbbc,
  0x3956c25bf348b538,0x59f111f1b605d019,0x923f82a4af194f9b,0xab1c5ed5da6d8118,
  0xd807aa98a3030242,0x12835b0145706fbe,0x243185be4ee4b28c,0x550c7dc3d5ffb4e2,
  0x72be5d74f27b896f,0x80deb1fe3b1696b1,0x9bdc06a725c71235,0xc19bf174cf692694,
  0xe49b69c19ef14ad2,0xefbe4786384f25e3,0x0fc19dc68b8cd5b5,0x240ca1cc77ac9c65,
  0x2de92c6f592b0275,0x4a7484aa6ea6e483,0x5cb0a9dcbd41fbd4,0x76f988da831153b5,
  0x983e5152ee66dfab,0xa831c66d2db43210,0xb00327c898fb213f,0xbf597fc7beef0ee4,
  0xc6e00bf33da88fc2,0xd5a79147930aa725,0x06ca6351e003826f,0x142929670a0e6e70,
  0x27b70a8546d22ffc,0x2e1b21385c26c926,0x4d2c6dfc5ac42aed,0x53380d139d95b3df,
  0x650a73548baf63de,0x766a0abb3c77b2a8,0x81c2c92e47edaee6,0x92722c851482353b,
  0xa2bfe8a14cf10364,0xa81a664bbc423001,0xc24b8b70d0f89791,0xc76c51a30654be30,
  0xd192e819d6ef5218,0xd69906245565a910,0xf40e35855771202a,0x106aa07032bbd1b8,
  0x19a4c116b8d2d0c8,0x1e376c085141ab53,0x2748774cdf8eeb99,0x34b0bcb5e19b48a8,
  0x391c0cb3c5c95a63,0x4ed8aa4ae3418acb,0x5b9cca4f7763e373,0x682e6ff3d6b2b8a3,
  0x748f82ee5defb2fc,0x78a5636f43172f60,0x84c87814a1f0ab72,0x8cc702081a6439ec,
  0x90befffa23631e28,0xa4506cebde82bde9,0xbef9a3f7b2c67915,0xc67178f2e372532b,
  0xca273eceea26619c,0xd186b8c721c0c207,0xeada7dd6cde0eb1e,0xf57d4f7fee6ed178,
  0x06f067aa72176fba,0x0a637dc5a2c898a6,0x113f9804bef90dae,0x1b710b35131c471b,
  0x28db77f523047d84,0x32caab7b40c72493,0x3c9ebe0a15c9bebc,0x431d67c49c100d4c,
  0x4cc5d4becb3e42b6,0x597f299cfc657e2a,0x5fcb6fab3ad6faec,0x6c44198c4a475817]

def rot (x n : UInt64) := (x >>> n) ||| (x <<< (64-n))

def step (s : State) (ki word : UInt64) : State :=
  let hi := rot s.e 14 ^^^ rot s.e 18 ^^^ rot s.e 41
  let ch := (s.e &&& s.f) ^^^ ((~~~s.e) &&& s.g)
  let t := hi + ch + ki + word + s.h
  let lo := rot s.a 28 ^^^ rot s.a 34 ^^^ rot s.a 39
  let maj := (s.a &&& s.b) ^^^ (s.a &&& s.c) ^^^ (s.b &&& s.c)
  ⟨t+(lo+maj),s.a,s.b,s.c,s.d+t,s.e,s.f,s.g⟩

def expand (w : Array UInt64) (i : Nat) :=
  let x := w[i+1]!
  let y := w[i+14]!
  let lo := rot x 1 ^^^ rot x 8 ^^^ (x >>> 7)
  let hi := rot y 19 ^^^ rot y 61 ^^^ (y >>> 6)
  w.push (w[i]! + lo + w[i+9]! + hi)

def pad (raw : Bytes) := raw ++ [128] ++ List.replicate 29 0 ++ [3,0]

def initial (raw : Bytes) :=
  ((List.range 16).map fun i => (little (((pad raw).drop (8*i)).take 8).reverse).toUInt64).toArray

def schedule (raw : Bytes) := (List.range 64).foldl expand (initial raw)

def rounds (raw : Bytes) : State :=
  (constants.zip (schedule raw).toList).foldl (fun s row => step s row.1 row.2) iv

def sums (s : State) : List UInt64 :=
  [iv.a+s.a,iv.b+s.b,iv.c+s.c,iv.d+s.d,iv.e+s.e,iv.f+s.f,iv.g+s.g,iv.h+s.h]

def digest (raw : Bytes) := (sums (rounds raw)).flatMap fun w => (writeLE 8 w.toNat).reverse

theorem padded (raw : Bytes) (width : raw.length = 96) :
    (pad raw).length = 128 ∧ (pad raw).take 96 = raw ∧
    (pad raw).drop 112 = (writeLE 16 (8*raw.length)).reverse := by
  have same : pad raw = raw ++ ([128] ++ List.replicate 29 0 ++ [3,0]) := by
    simp only [pad,List.append_assoc]
  rw [same,width]
  have take : 96 = raw.length := width.symm
  refine ⟨by simp [width],?_,?_⟩
  · rw [take,List.take_left]
  · rw [List.drop_append,List.drop_eq_nil_of_le (by omega : raw.length ≤ 112),width]
    rfl

theorem schedule_width (raw : Bytes) : (schedule raw).size = 80 ∧ constants.length = 80 := by
  have build (ns : List Nat) (arr : Array UInt64) :
      (ns.foldl expand arr).size = arr.size + ns.length := by
    induction ns generalizing arr with
    | nil => rfl
    | cons i ns ih =>
      rw [List.foldl_cons,ih]
      simp only [expand,Array.size_push,List.length_cons]; omega
  exact ⟨by rw [schedule,build]; simp [initial],by decide⟩

theorem digest_width (raw : Bytes) : (digest raw).length = 64 := by
  simp [digest,sums,CompactFields.width]

end Sha

def mul (x y : Nat) := (x*y)%prime
def sub (x y : Nat) := (x+prime-y)%prime
def neg (x : Nat) := (prime-x)%prime
def square (x : Nat) := mul x x

def squares (x : Nat) : Nat → Nat
  | 0 => x%prime
  | n+1 => square (squares x n)

def extend (x n y : Nat) := mul (squares x n) y

/-- Addition chain in strict_point/field.rs. -/
def pow58 (x : Nat) :=
  let z := x%prime
  let z2 := square z
  let z9 := extend z2 2 z
  let t5 := extend (mul z9 z2) 1 z9
  let t10 := extend t5 5 t5
  let t20 := extend t10 10 t10
  let t40 := extend t20 20 t20
  let t50 := extend t40 10 t10
  let t100 := extend t50 50 t50
  let t200 := extend t100 100 t100
  let t250 := extend t200 50 t50
  extend t250 2 z

theorem mul_power (x u v : Nat) :
    mul (x^u%prime) (x^v%prime) = x^(u+v)%prime := by
  rw [mul,← Nat.mul_mod,Nat.pow_add]

theorem squares_power (x u n : Nat) :
    squares (x^u%prime) n = x^(u*2^n)%prime := by
  induction n with
  | zero => simp [squares]
  | succ n ih =>
    rw [squares,square,ih,mul_power,Nat.pow_succ,← Nat.mul_assoc,Nat.mul_two]

theorem extend_power (x u n v : Nat) :
    extend (x^u%prime) n (x^v%prime) = x^(u*2^n+v)%prime := by
  rw [extend,squares_power,mul_power]

theorem pow58_eq (x : Nat) : pow58 x = x^((prime-5)/8)%prime := by
  have start : x%prime = x^1%prime := by rw [Nat.pow_one]
  unfold pow58
  rw [start]
  simp only [square,mul_power,extend_power]
  apply congrArg (fun n : Nat => x^n%prime)
  rfl

def invert (x : Nat) := extend (pow58 x) 3 (mul (square (x%prime)) (x%prime))

theorem invert_eq (x : Nat) : invert x = x^(prime-2)%prime := by
  have start : x%prime = x^1%prime := by rw [Nat.pow_one]
  rw [invert,pow58_eq,start,square,mul_power,mul_power,extend_power]
  rfl

def root (z : Nat) : Option Nat :=
  let r := mul (pow58 z) z
  let r2 := square r
  if r2 = z then some r else if r2 = neg z then some (mul r sqrtM1) else none

theorem square_mul (x y : Nat) : square (mul x y) = mul (square x) (square y) := by
  unfold square mul
  rw [← Nat.mul_mod,← Nat.mul_mod, Nat.mul_assoc, ← Nat.mul_assoc y x, Nat.mul_comm y x,
      Nat.mul_assoc x y, ← Nat.mul_assoc]

theorem mul_minus_one (x : Nat) (small : x < prime) :
    mul x (prime-1) = neg x := by
  unfold neg mul
  cases x with
  | zero => simp
  | succ n =>
    rw [Nat.succ_mul]
    have pos : 0 < prime := by decide
    have eq : n*(prime-1) + (prime-1) = (prime-(n+1)) + n*prime := by
      rw [Nat.mul_sub,Nat.mul_one]
      have le := Nat.mul_le_mul_left n pos
      omega
    rw [eq,Nat.add_mul_mod_self_right]

theorem neg_twice (x : Nat) (small : x < prime) : neg (neg x) = x := by
  unfold neg
  cases x with
  | zero => simp
  | succ n =>
    rw [Nat.mod_eq_of_lt (by omega : prime-(n+1) < prime),
        Nat.sub_sub_self (Nat.le_of_lt small),Nat.mod_eq_of_lt small]

theorem root_square {x r : Nat} (small : x < prime) (ok : root x = some r) :
    square r = x := by
  unfold root at ok
  dsimp only at ok
  split at ok
  · obtain rfl := Option.some.inj ok
    assumption
  · split at ok
    · rename_i negative
      obtain rfl := Option.some.inj ok
      rw [square_mul,negative,show square sqrtM1 = prime-1 from by decide,
        mul_minus_one (neg x) (Nat.mod_lt _ (by decide : 0 < prime)),neg_twice x small]
    · contradiction

def preimage (up wp e : Nat) : Bool :=
  let v := (up + square (2*e))%prime
  let line := sub (mul up wp) (mul (mul slope e) v)
  let f := mul (square (mul line v)) v
  decide (mul (square (pow58 f)) f = 1)

def member (y : Nat) : Bool :=
  let y2 := square y
  let delta := sub 1 y2
  let denom := (1+mul d y2)%prime
  if delta = 0 ∨ y = 0 then false else
  let e := sub 1 y
  let u := mul aMd delta
  match root u,root (mul (neg aMd) denom) with
  | some ru,some rp =>
    let up := sub ((2*u + mul coeff (square e))%prime) (mul (4*e) rp)
    preimage up (2*ru) e
  | _,_ => false

def yPart (key : Bytes) := little key % 2^255
def signBit (key : Bytes) := little key / 2^255

def canonical (key : Bytes) : Bool :=
  let y := yPart key
  decide (key.length = 32 ∧ y < prime ∧ (signBit key = 0 ∨ (y ≠ 1 ∧ y ≠ prime-1)))

/-- Byte tests of is_canonical_encoding, split at bytes 0 and 31. -/
def byteCanonical (lo : UInt8) (mid : Bytes) (hi : UInt8) : Bool :=
  let high := (hi &&& 127).toNat
  let max := mid.all (· == 255)
  let zero := mid.all (· == 0)
  decide (¬ (lo.toNat ≥ 237 ∧ max = true ∧ high = 127) ∧
    ((hi &&& 128).toNat = 0 ∨
     (¬ (lo.toNat = 1 ∧ zero = true ∧ high = 0) ∧
      ¬ (lo.toNat = 236 ∧ max = true ∧ high = 127))))

theorem little_append (a b : Bytes) :
    little (a ++ b) = little a + 256^a.length * little b := by
  induction a with
  | nil => simp [little]
  | cons x xs ih =>
    rw [List.cons_append,List.length_cons,little,little,ih,Nat.pow_succ,
      Nat.mul_add,Nat.mul_right_comm (256^xs.length),Nat.mul_comm _ 256]
    omega

theorem all_same (bs : Bytes) (size : bs.length = 30) (b : UInt8) :
    bs.all (· == b) = true ↔ little bs = little (List.replicate 30 b) := by
  have same : bs.all (· == b) = true ↔ bs = List.replicate 30 b := by
    simp only [List.all_eq_true,beq_iff_eq,List.eq_replicate_iff,size,true_and]
  rw [same]
  refine ⟨fun h => congrArg little h,fun h => ?_⟩
  have left := (CompactFields.write_little bs).1
  have right := (CompactFields.write_little (List.replicate 30 b)).1
  rw [size,h] at left
  rw [List.length_replicate] at right
  exact left.symm.trans right

theorem masks (hi : UInt8) : (hi &&& 127).toNat = hi.toNat%128 ∧
    ((hi &&& 128).toNat = 0 ↔ hi.toNat < 128) := by
  have law : ∀ h : Fin 256, (UInt8.ofNat h.val &&& 127).toNat = h.val%128 ∧
      ((UInt8.ofNat h.val &&& 128).toNat = 0 ↔ h.val < 128) := by decide +kernel
  simpa using law ⟨hi.toNat,hi.toNat_lt⟩

theorem byteCanonical_eq (lo : UInt8) (mid : Bytes) (hi : UInt8) (size : mid.length = 30) :
    byteCanonical lo mid hi = canonical (lo :: (mid ++ [hi])) := by
  have upper := (CompactFields.write_little mid).2
  rw [size] at upper
  have loBound := lo.toNat_lt
  have hiBound := hi.toNat_lt
  have allFF : mid.all (· == 255) = true ↔ little mid = 256^30-1 :=
    all_same mid size 255
  have all00 : mid.all (· == 0) = true ↔ little mid = 0 := all_same mid size 0
  apply Bool.eq_iff_iff.mpr
  simp only [byteCanonical,canonical,decide_eq_true_eq,allFF,all00,
    (masks hi).1,(masks hi).2,List.length_cons,List.length_append,List.length_nil,size,
    yPart,signBit,little,little_append,Nat.mul_zero,Nat.add_zero,prime,true_and]
  omega

def canonicalBytes (key : Bytes) : Bool :=
  match key with
  | [] => false
  | lo::rest =>
    match rest.drop 30 with
    | [hi] => byteCanonical lo (rest.take 30) hi
    | _ => false

theorem last_byte (bs : Bytes) (n : Nat) (size : bs.length = n+1) :
    ∃ hi, bs.drop n = [hi] ∧ bs = bs.take n ++ [hi] ∧ (bs.take n).length = n := by
  have count : (bs.drop n).length = 1 := by simp [size]
  obtain ⟨hi,one⟩ := List.length_eq_one_iff.mp count
  exact ⟨hi,one,by rw [← one,List.take_append_drop],by simp [size]⟩

theorem canonicalBytes_eq (key : Bytes) : canonicalBytes key = canonical key := by
  match key with
  | [] => rfl
  | lo::rest =>
    by_cases size : rest.length = 31
    · obtain ⟨hi,drop,eq,len⟩ := last_byte rest 30 size
      rw [canonicalBytes,drop]
      exact (byteCanonical_eq lo _ hi len).trans (by rw [← eq])
    · have neq : (rest.drop 30).length ≠ 1 := by rw [List.length_drop]; omega
      have fail : canonical (lo::rest) = false := by
        unfold canonical
        simp only [List.length_cons,decide_eq_false_iff_not]
        omega
      rw [fail,canonicalBytes]
      split
      · rename_i hi one
        rw [one] at neq
        exact (neq rfl).elim
      · rfl

/-- curve25519-dalek 5.1.0 Scalar::from_canonical_bytes checks bit 255 and compares the input
with the packed remainder. Reduction here is on mathematical integers. -/
def scalarBytes (s : Bytes) : Bool :=
  match s.drop 31 with
  | [hi] => decide ((hi >>> 7) = 0 ∧ s = writeLE 32 (little s % order))
  | _ => false

theorem scalarBytes_eq (s : Bytes) (size : s.length = 32) :
    scalarBytes s = decide (little s < order) := by
  obtain ⟨hi,drop,eq,len⟩ := last_byte s 31 size
  have high : (hi >>> 7) = 0 ↔ hi.toNat < 128 := by
    have law : ∀ h : Fin 256, (UInt8.ofNat h.val >>> 7) = 0 ↔ h.val < 128 := by
      decide +kernel
    simpa using law ⟨hi.toNat,hi.toNat_lt⟩
  have repr : little s = little (s.take 31) + 256^31*hi.toNat := by
    conv => lhs; rw [eq,little_append,len]
    simp [little]
  rw [scalarBytes,drop]
  apply Bool.eq_iff_iff.mpr
  simp only [decide_eq_true_eq,high]
  constructor
  · rintro ⟨_,same⟩
    have small := Nat.mod_lt (little s) (by decide : 0 < order)
    have back := congrArg little same
    rw [CompactFields.little_write _ _ (Nat.lt_trans small (by decide))] at back
    exact back.symm ▸ small
  · intro small
    have back := (CompactFields.write_little s).1
    rw [size] at back
    rw [Nat.mod_eq_of_lt small]
    exact ⟨by unfold order at small; omega,back.symm⟩

structure Point where
  x : Nat
  y : Nat
  z : Nat
  t : Nat

def affine (x y : Nat) : Point := ⟨x,y,1,mul x y⟩

def decodePoint (key : Bytes) : Option Point := do
  guard (canonicalBytes key && member (yPart key))
  let y := yPart key
  let yy := square y
  let r ← root (mul (sub yy 1) (invert ((mul d yy+1)%prime)))
  let x := if r%2 = signBit key then r else neg r
  return affine x y

def decodeEd (key : Bytes) : Option Bytes := (decodePoint key).map (fun _ => key)

def basePoint : Point :=
  affine 15112221349535400772501151409588531511454012693041857206046113283949847762202
    46316835694926478169428394003475163141307993866256225615783033603165251855960

def opposite (p : Point) : Point := ⟨neg p.x,p.y,p.z,neg p.t⟩

def add (p q : Point) : Point :=
  let a := mul (sub p.y p.x) (sub q.y q.x)
  let b := mul (p.y+p.x) (q.y+q.x)
  let c := mul (2*d) (mul p.t q.t)
  let dd := mul (2*p.z) q.z
  let e := sub b a
  let f := sub dd c
  let g := (dd+c)%prime
  let h := (b+a)%prime
  ⟨mul e f,mul g h,mul f g,mul e h⟩

def scaleBits : Nat → Nat → Point → Point → Point
  | 0,_,_,acc => acc
  | n+1,s,p,acc => scaleBits n (s/2) (add p p) (if s%2 = 1 then add acc p else acc)

def scale (s : Nat) (p : Point) := scaleBits 253 s p (affine 0 1)

def compress (p : Point) :=
  let inv := invert p.z
  writeLE 32 (mul p.y inv + (mul p.x inv % 2)*2^255)

def transcript (key : Bytes) (msg : Hash) (r : Bytes) := r ++ key ++ msg.toList
def challenge (key : Bytes) (msg : Hash) (r : Bytes) :=
  little (Sha.digest (transcript key msg r))%order

def expected (key : Bytes) (msg : Hash) (r : Bytes) (s : Nat) (p : Point) :=
  compress (add (scale (challenge key msg r) (opposite p)) (scale s basePoint))

def verifyEd (key : Bytes) (msg : Hash) (sig : Bytes) : Bool :=
  (decodePoint key).any fun p =>
    let r := sig.take 32
    let s := little (sig.drop 32)
    decide (sig.length = 64) && decide (r ≠ writeLE 32 1) &&
      scalarBytes (sig.drop 32) && decide (expected key msg r s p = r)

theorem decoded_iff {key : Bytes} :
    decodeEd key = some key ↔ ∃ p, decodePoint key = some p := by
  cases h : decodePoint key <;> simp [decodeEd,h]

theorem strict {key : Bytes} {p : Point} (ok : decodePoint key = some p) :
    key.length = 32 ∧ yPart key < prime ∧ signBit key < 2 ∧
      (signBit key = 0 ∨ (yPart key ≠ 1 ∧ yPart key ≠ prime-1)) ∧
      member (yPart key) = true ∧
      writeLE 32 (yPart key + 2^255 * signBit key) = key := by
  have passed : canonical key && member (yPart key) := by
    cases h : canonical key && member (yPart key) with
    | true => rfl
    | false =>
      simp [decodePoint,canonicalBytes_eq,h,guard] at ok
      exact nomatch (show none = some p from ok)
  obtain ⟨can,mem⟩ := Bool.and_eq_true _ _ |>.mp passed
  obtain ⟨size,lt,sign⟩ := of_decide_eq_true can
  obtain ⟨eq,small⟩ := CompactFields.write_little key
  rw [size] at eq small
  refine ⟨size,lt,?_,sign,mem,?_⟩
  · unfold signBit
    exact (Nat.div_lt_iff_lt_mul (by decide : 0 < 2^255)).mpr small
  · rw [yPart,signBit,Nat.mod_add_div,eq]

theorem compress_spec (p : Point) :
    (compress p).length = 32 ∧ yPart (compress p) = mul p.y (invert p.z) ∧
    yPart (compress p) < prime ∧ signBit (compress p) = mul p.x (invert p.z)%2 := by
  have range : mul p.y (invert p.z) < 2^255 :=
    Nat.lt_trans (Nat.mod_lt _ (by decide : 0 < prime)) (by decide)
  have bit := Nat.mod_lt (mul p.x (invert p.z)) (by decide : 0 < 2)
  unfold yPart signBit compress
  rw [CompactFields.width,CompactFields.little_write _ _ (by omega)]
  refine ⟨rfl,?_,?_,?_⟩
  · omega
  · rw [Nat.add_mul_mod_self_right,Nat.mod_eq_of_lt range]
    exact Nat.mod_lt _ (by decide)
  · omega

/-- R and S determine both the byte transcript and the two scalar multiplications. -/
def ValidSignature (key : Bytes) (msg : Hash) (sig : Bytes) : Prop :=
  ∃ (p : Point) (r : Bytes) (s : Nat), decodePoint key = some p ∧
    r.length = 32 ∧ r ≠ writeLE 32 1 ∧ s < order ∧
    sig = r ++ writeLE 32 s ∧ expected key msg r s p = r

theorem terms {key : Bytes} {msg : Hash} {sig : Bytes} :
    verifyEd key msg sig = true ↔ ∃ p, decodePoint key = some p ∧
      sig.length = 64 ∧ sig.take 32 ≠ writeLE 32 1 ∧ little (sig.drop 32) < order ∧
      expected key msg (sig.take 32) (little (sig.drop 32)) p = sig.take 32 := by
  by_cases size : sig.length = 64
  · have cut : (sig.drop 32).length = 32 := by simp [size]
    simp only [verifyEd,Option.any_eq_true,Bool.and_eq_true,decide_eq_true_eq,and_assoc,
      scalarBytes_eq _ cut]
  · simp [verifyEd,size]

theorem verify_iff {key : Bytes} {msg : Hash} {sig : Bytes} :
    verifyEd key msg sig = true ↔ ValidSignature key msg sig := by
  rw [terms]
  constructor
  · rintro ⟨p,h,len,nonid,bound,eq⟩
    have cut : (sig.drop 32).length = 32 := by simp [len]
    have same := (CompactFields.write_little (sig.drop 32)).1
    rw [cut] at same
    exact ⟨p,sig.take 32,little (sig.drop 32),h,by simp [len],nonid,bound,
      by rw [same,List.take_append_drop],eq⟩
  · rintro ⟨p,r,s,h,len,nonid,bound,rfl,eq⟩
    have first : (r ++ writeLE 32 s).take 32 = r := by
      conv => lhs; arg 1; rw [← len]
      exact List.take_left
    have second : (r ++ writeLE 32 s).drop 32 = writeLE 32 s := by
      conv => lhs; arg 1; rw [← len]
      exact List.drop_left
    rw [first,second,CompactFields.little_write _ _ (Nat.lt_trans bound (by decide))]
    exact ⟨p,h,by simp [len,CompactFields.width],nonid,bound,eq⟩

theorem accepted {key : Bytes} {msg : Hash} {sig : Bytes}
    (ok : ValidSignature key msg sig) :
    decodeEd key = some key ∧ yPart key < prime ∧ yPart (sig.take 32) < prime ∧
    little (sig.drop 32) < order ∧ order < 2^253 ∧
    (transcript key msg (sig.take 32)).length = 96 ∧ challenge key msg (sig.take 32) < order := by
  obtain ⟨p,h,len,_,bound,eq⟩ := terms.mp (verify_iff.mpr ok)
  obtain ⟨size,lt,_⟩ := strict h
  refine ⟨decoded_iff.mpr ⟨p,h⟩,lt,?_,bound,by decide,?_,Nat.mod_lt _ (by decide)⟩
  · rw [← eq]
    exact (compress_spec _).2.2.1
  · simp [transcript,size,len]

def install (d : Evidence) :=
  { d with env := { d.env with decodeEd,verifyEd } }

def Calls (raw : Bytes) (d : Evidence) : Prop :=
  ∃ e, SignedWire.decode raw = some e ∧
    ValidSignature e.key (TransactionAuth.hash d.env e.payload) e.signature ∧
    TransactionAuth.hash d.env (TransactionAuth.external e.payload) = d.origin.tape.entry.hash ∧
    d.tx.payload.instructions = [.transfer d.action]

theorem calls {c text raw d x s}
    (g : BlockReader.admitted c text raw (install d) x s) : Calls raw d := by
  let z := Payment.specialize raw
    (PaymentOrigin.specialize (BlockReader.specialize c) (install d))
  have signed : SignedWire.admitted raw z x s := g.2.2.1.1
  obtain ⟨e,ok,bytes,sig,entry,ins,_⟩ :=
    SignedWire.signed_call signed.1 ((Bool.and_eq_true ..).mp signed.2).1
  exact ⟨e,SignedWire.decode_iff.mpr ⟨ok,bytes⟩,verify_iff.mp sig,entry,ins⟩

open FieldRealization FixedAirInputs

theorem every_witness {v : Verifier.Profile Base Extension} {prog : AirEvaluator.Program n}
    {sheet : ConcreteAir.Sheet} {c text raw d x s cols}
    (g : BlockReader.admitted c text raw (install d) x s)
    (w : LedgerRows.Witness v prog sheet s.fixed.statement cols) :
    Calls raw d ∧ BlockReader.Position c raw (install d) ∧
    BlockReader.Corresponds c text raw (install d) x v prog sheet s cols :=
  ⟨calls g,BlockReader.position g,BlockReader.every_witness.mp ⟨g,w⟩⟩

def hex (bs : Bytes) : String :=
  let digits := "0123456789abcdef".toList.toArray
  String.ofList (bs.flatMap fun b => [digits[b.toNat / 16]!,digits[b.toNat % 16]!])

def parse : List Char → Option Bytes
  | [] => some []
  | [_] => none
  | a::b::cs => do
    let digits := "0123456789abcdef".toList
    let x := digits.idxOf a
    let y := digits.idxOf b
    guard (x < 16 && y < 16)
    return (16*x+y).toUInt8 :: (← parse cs)

def trace (line : String) : Option String := do
  let [k,m,s] := line.splitOn "\t" | none
  let key ← parse k.toList
  let msg ← parse m.toList
  let sig ← parse s.toList
  if h : msg.length = 32 then
    let hash : Hash := ⟨msg.toArray,by simp [h]⟩
    let sha := if key.length = 32 ∧ sig.length = 64 then
      hex (Sha.digest (transcript key hash (sig.take 32))) else "-"
    return String.intercalate "\t" [toString (canonicalBytes key && member (yPart key)),
      toString (decodeEd key == some key),sha,toString (verifyEd key hash sig)]
  else none

def cli : IO Unit := do
  let input ← IO.getStdin
  repeat
    let s ← input.getLine
    if s.isEmpty then break
    IO.println ((trace (s.dropEndWhile (· == '\n')).toString).getD "reject")

end Fastpq.Security.SignatureInput
