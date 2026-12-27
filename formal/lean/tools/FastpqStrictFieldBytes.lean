import FastpqStrictField

/-! Serialization and equality for the five-limb strict-point field.
The comparison in Fp.eq is byte equality after subtracting p once and
adding p back on borrow. The last carry of that addition is discarded. -/

-- Rust: crates/iroha_crypto/src/signature/ed25519/strict_point/field.rs::impl PartialEq for Fp {
namespace Fastpq.Security.StrictField
open SignatureInput (prime little_append)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
set_option maxHeartbeats 450000
set_option maxRecDepth 8192

/-- Subtract with a one-bit borrow. Adding B before subtracting
keeps the lifted intermediate nonnegative even when the signed word is -B. -/
def borrow (bit x y : Nat) :=
  let t := B+x-bit-y
  (t%B,1-t/B)

theorem borrow_ok {bit x y : Nat} (hb : bit ≤ 1) (hx : x ≤ B)
    (hy : y = B-19 ∨ y = B-1) :
    (borrow bit x y).1 < B ∧ (borrow bit x y).2 ≤ 1 ∧
    (borrow bit x y).1 + bit + y = x + B*(borrow bit x y).2 ∧
    let s := (x : Int) - bit - y;
    -(2^63) ≤ s ∧ s < 2^63 ∧ s % (2^51) = (borrow bit x y).1 ∧
      -(s/(2^51)) = (borrow bit x y).2 := by
  simp only [borrow,B] at *
  rcases hy with rfl|rfl <;> omega

def addCarry (bit x y : Nat) :=
  let t := bit+x+y
  (t%B,t/B)

theorem addCarry_ok {bit x y : Nat} (hb : bit ≤ 1) (hx : x < B) (hy : y < B) :
    (addCarry bit x y).1 < B ∧ (addCarry bit x y).2 ≤ 1 ∧
    (addCarry bit x y).1 + B*(addCarry bit x y).2 = bit+x+y ∧ bit+x+y < 2^64 := by
  simp only [addCarry,B] at *
  omega

theorem borrow_step {bit x y : Nat} (hb : bit ≤ 1) (hx : x ≤ B)
    (hy : y = B-19 ∨ y = B-1) :
    (borrow bit x y).1 < B ∧ (borrow bit x y).2 ≤ 1 ∧
    (borrow bit x y).1 + bit + y = x + B*(borrow bit x y).2 := by
  obtain ⟨a,b,c,_⟩ := borrow_ok hb hx hy
  exact ⟨a,b,c⟩

def subtractPrime (x : Limbs) : Limbs × Nat :=
  let a := borrow 0 x.a (B-19)
  let b := borrow a.2 x.b (B-1)
  let c := borrow b.2 x.c (B-1)
  let d := borrow c.2 x.d (B-1)
  let e := borrow d.2 x.e (B-1)
  (⟨a.1,b.1,c.1,d.1,e.1⟩,e.2)

def Digits (x : Limbs) := x.a < B ∧ x.b < B ∧ x.c < B ∧ x.d < B ∧ x.e < B

theorem subtractPrime_ok {x} (h : Tight x) :
    Digits (subtractPrime x).1 ∧ (subtractPrime x).2 ≤ 1 ∧
    eval (subtractPrime x).1 + prime = eval x + 2^255*(subtractPrime x).2 := by
  obtain ⟨a,b,c,d,e⟩ := h
  obtain ⟨aa,ab,ac⟩ := borrow_step (by decide : 0 ≤ 1) a (.inl rfl)
  obtain ⟨ba,bb,bc⟩ := borrow_step ab b (.inr rfl)
  obtain ⟨ca,cb,cc⟩ := borrow_step bb c (.inr rfl)
  obtain ⟨da,db,dc⟩ := borrow_step cb d (.inr rfl)
  obtain ⟨ea,eb,ec⟩ := borrow_step db e (.inr rfl)
  refine ⟨⟨aa,ba,ca,da,ea⟩,eb,?_⟩
  simp only [subtractPrime,eval,B,prime] at *
  omega

/-- The masked addends of fiat_25519_to_bytes. -/
def masked (bit k : Nat) := (if bit = 0 then 0 else 0xffffffffffffffff) &&& k

theorem mask_eq {bit} (h : bit ≤ 1) :
    masked bit (B-19) = bit*(B-19) ∧ masked bit (B-1) = bit*(B-1) := by
  have cases : bit = 0 ∨ bit = 1 := by omega
  rcases cases with rfl|rfl <;> decide

def addBack (x : Limbs) (bit : Nat) : Limbs × Nat :=
  let a := addCarry 0 x.a (masked bit (B-19))
  let b := addCarry a.2 x.b (masked bit (B-1))
  let c := addCarry b.2 x.c (masked bit (B-1))
  let d := addCarry c.2 x.d (masked bit (B-1))
  let e := addCarry d.2 x.e (masked bit (B-1))
  (⟨a.1,b.1,c.1,d.1,e.1⟩,e.2)

theorem addBack_ok {x bit} (h : Digits x) (hb : bit ≤ 1) :
    Digits (addBack x bit).1 ∧
    eval (addBack x bit).1 + 2^255*(addBack x bit).2 = eval x + prime*bit := by
  obtain ⟨a,b,c,d,e⟩ := h
  have lo : masked bit (B-19) < B := by rw [(mask_eq hb).1]; unfold B; omega
  have hi : masked bit (B-1) < B := by rw [(mask_eq hb).2]; unfold B; omega
  obtain ⟨aa,ab,ac,_⟩ := addCarry_ok (by decide : 0 ≤ 1) a lo
  obtain ⟨ba,bb,bc,_⟩ := addCarry_ok ab b hi
  obtain ⟨ca,cb,cc,_⟩ := addCarry_ok bb c hi
  obtain ⟨da,db,dc,_⟩ := addCarry_ok cb d hi
  obtain ⟨ea,_,ec,_⟩ := addCarry_ok db e hi
  refine ⟨⟨aa,ba,ca,da,ea⟩,?_⟩
  simp only [addBack,eval,(mask_eq hb).1,(mask_eq hb).2] at *
  simp only [B,prime] at *
  omega

def normalize (x : Limbs) :=
  let p := subtractPrime x
  (addBack p.1 p.2).1

theorem digits_lt {x} (h : Digits x) : eval x < 2^255 := by
  simp only [Digits,eval,B] at *
  omega

theorem residue {x y z b c : Nat} (size : x < 2*prime)
    (small : y < 2^255) (rest : z < 2^255) (bit : b ≤ 1)
    (eq : y + prime = x + 2^255*b) (out : z + 2^255*c = y + prime*b) :
    z = x % prime := by
  unfold prime at *
  have cases : b = 0 ∨ b = 1 := by omega
  rcases cases with rfl|rfl <;> omega

theorem normalized {x} (h : Tight x) :
    Digits (normalize x) ∧ eval (normalize x) = value x := by
  obtain ⟨small,bit,eq⟩ := subtractPrime_ok h
  obtain ⟨rest,out⟩ := addBack_ok small bit
  refine ⟨rest,?_⟩
  have max₁ := digits_lt small
  have max₂ := digits_lt rest
  have size : eval x < 2*prime := by
    simp only [Tight,Bound,B,eval,prime] at h ⊢
    omega
  exact residue size max₁ max₂ bit eq out

/-- Carry the leftover high bits between the byte groups emitted by
fiat_25519_to_bytes. The four shifts are x25, x24, x23 and x22. -/
def groups (x : Limbs) : Limbs :=
  let b := x.b*8 + x.a/256^6
  let c := x.c*64 + b/256^6
  let d := x.d*2 + c/256^7
  ⟨x.a,b,c,d,x.e*16+d/256^6⟩

theorem groups_safe {x} (h : Digits x) :
    Bound (2^64-1) (groups x) ∧ (groups x).a/256^6 < 256 ∧
    (groups x).b/256^6 < 256 ∧ (groups x).c/256^7 ≤ 1 ∧
    (groups x).d/256^6 < 256 ∧ (groups x).e < 256^7 := by
  simp only [groups,Digits,Bound,B] at *
  omega

def put (n k : Nat) := writeLE n (k%256^n)

theorem put_size (n k : Nat) : (put n k).length = n := CompactFields.width ..

theorem put_eq (n k : Nat) : little (put n k) = k%256^n :=
  CompactFields.little_write _ _ (Nat.mod_lt _ (by exact Nat.pow_pos (by decide)))

def pack (x : Limbs) :=
  let p := groups x
  put 6 p.a ++ put 6 p.b ++ put 7 p.c ++ put 6 p.d ++ put 7 p.e

theorem pack_eq {x} (h : Digits x) :
    (pack x).length = 32 ∧ little (pack x) = eval x := by
  have safe := (groups_safe h).2.2.2.2.2
  simp only [pack,List.length_append,little_append,put_size,put_eq,Nat.mod_eq_of_lt safe]
  constructor
  · trivial
  · simp only [groups,eval,B]
    omega

def toBytes (x : Limbs) := pack (normalize x)
def equal (x y : Limbs) := toBytes x == toBytes y

theorem toBytes_eq {x} (h : Tight x) : toBytes x = writeLE 32 (value x) := by
  obtain ⟨digits,eq⟩ := normalized h
  obtain ⟨size,valueEq⟩ := pack_eq digits
  have repr := (CompactFields.write_little (pack (normalize x))).1
  rw [size,valueEq,eq] at repr
  exact repr.symm

theorem equal_iff {x y} (hx : Tight x) (hy : Tight y) :
    equal x y = true ↔ value x = value y := by
  rw [equal,beq_iff_eq,toBytes_eq hx,toBytes_eq hy]
  refine ⟨fun eq => ?_,congrArg (writeLE 32)⟩
  have sz (z) : value z < 256^32 :=
    Nat.lt_trans (Nat.mod_lt _ (by decide : 0 < prime)) (by decide)
  have h := congrArg little eq
  rwa [CompactFields.little_write _ _ (sz x),CompactFields.little_write _ _ (sz y)] at h

theorem zero_iff {x} (hx : Tight x) : equal x zero = true ↔ value x = 0 :=
  equal_iff hx (by unfold Tight Bound zero B; decide)

/-- Inverse grouping in fiat_25519_from_bytes, including the sign-bit mask. -/
def readGroups (bs : Bytes) : Limbs :=
  ⟨little (bs.take 7),little ((bs.drop 7).take 6),little ((bs.drop 13).take 7),
   little ((bs.drop 20).take 6),little (bs.drop 26)⟩

theorem readGroups_eq (bs : Bytes) (size : bs.length = 32) :
    let p := readGroups bs
    p.a < 256^7 ∧ p.b < 256^6 ∧ p.c < 256^7 ∧ p.d < 256^6 ∧ p.e < 256^6 ∧
    little bs = p.a + 256^7*(p.b + 256^6*(p.c + 256^7*(p.d + 256^6*p.e))) := by
  have step (n k : Nat) (fit : n+k ≤ 32) :
      little ((bs.drop n).take k) < 256^k ∧
      little (bs.drop n) = little ((bs.drop n).take k) + 256^k*little (bs.drop (n+k)) := by
    have width : ((bs.drop n).take k).length = k := by simp [size]; omega
    have small := (CompactFields.write_little ((bs.drop n).take k)).2
    rw [width] at small
    have eq := little_append ((bs.drop n).take k) ((bs.drop n).drop k)
    rw [List.take_append_drop,width,List.drop_drop] at eq
    exact ⟨small,eq⟩
  obtain ⟨a,eq₁⟩ := step 0 7 (by decide)
  obtain ⟨b,eq₂⟩ := step 7 6 (by decide)
  obtain ⟨c,eq₃⟩ := step 13 7 (by decide)
  obtain ⟨d,eq₄⟩ := step 20 6 (by decide)
  have e := (CompactFields.write_little (bs.drop 26)).2
  rw [List.length_drop,size] at e
  simp only [List.drop_zero,Nat.zero_add] at a eq₁
  exact ⟨a,b,c,d,e,by unfold readGroups; rw [eq₁,eq₂,eq₃,eq₄]⟩

def unpack (p : Limbs) : Limbs :=
  let b := p.b*32 + p.a/B
  let c := p.c*4 + b/B
  let d := p.d*128 + c/B
  ⟨p.a%B,b%B,c%B,d%B,(p.e%2^47)*16+d/B⟩

def fromBytes (bs : Bytes) := unpack (readGroups bs)

theorem fromBytes_eq (bs : Bytes) (size : bs.length = 32) :
    Tight (fromBytes bs) ∧ eval (fromBytes bs) = SignatureInput.yPart bs := by
  obtain ⟨a,b,c,d,e,eq⟩ := readGroups_eq bs size
  simp only [fromBytes,unpack,Tight,Bound,eval,SignatureInput.yPart,B]
  omega

theorem unpack_safe (bs : Bytes) (size : bs.length = 32) :
    let p := readGroups bs
    let b := p.b*32 + p.a/B
    let c := p.c*4 + b/B
    let d := p.d*128 + c/B
    p.a < 2^64 ∧ b < 2^64 ∧ c < 2^64 ∧ d < 2^64 ∧
    p.a/B < 256 ∧ b/B < 256 ∧ c/B < 256 ∧ d/B < 256 ∧
    (p.e%2^47)*16+d/B < B := by
  obtain ⟨a,b,c,d,e,_⟩ := readGroups_eq bs size
  simp only [B]
  omega

theorem sign_mask (bs : Bytes) (hi : UInt8) (size : bs.length = 5) :
    little (bs ++ [hi &&& 127]) = little (bs ++ [hi]) % 2^47 := by
  have fit := (CompactFields.write_little bs).2
  rw [size] at fit
  simp only [little_append,size,little,(SignatureInput.masks hi).1,Nat.mul_zero,Nat.add_zero]
  omega

end Fastpq.Security.StrictField
