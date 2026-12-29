import FastpqSignatureInput

/-! Graviola 0.4.5, mid/util.rs and mid/ed25519.rs.
The four-word signature scalar and eight-word digest are read little-endian.
The equal-length arm64 comparison starts with C set, loads low words first
and returns the complement of the final carry. -/
namespace Fastpq.Security.ScalarWords
open NoritoProof (Bytes)
open DecoderRefinement (little)
open SignatureInput (little_append order scalarBytes scalarBytes_eq)
set_option maxRecDepth 4096
set_option maxHeartbeats 900000

def value : List UInt64 → Nat
  | [] => 0
  | x :: xs => x.toNat + 2^64 * value xs

def load : Nat → Bytes → List UInt64
  | 0,_ => []
  | n+1,bs => (little (bs.take 8)).toUInt64 :: load n (bs.drop 8)

theorem count (n : Nat) (bs : Bytes) : (load n bs).length = n := by
  induction n generalizing bs <;> simp [load, *]

theorem read (n : Nat) (bs : Bytes) (size : bs.length = 8*n) :
    value (load n bs) = little bs := by
  induction n generalizing bs with
  | zero =>
    have empty : bs = [] := List.eq_nil_of_length_eq_zero (by omega)
    rw [empty]; rfl
  | succ n ih =>
    have width : (bs.take 8).length = 8 := by rw [List.length_take]; omega
    have lt := (CompactFields.write_little (bs.take 8)).2
    rw [width] at lt
    have chunk := little_append (bs.take 8) (bs.drop 8)
    rw [List.take_append_drop,width] at chunk
    rw [load,value,ih _ (by rw [List.length_drop]; omega)]
    have back : (little (bs.take 8)).toUInt64.toNat = little (bs.take 8) := by
      simp only [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt lt]
    rw [back]
    exact chunk.symm

def modulus : List UInt64 :=
  [0x5812631a5cf5d3ed,0x14def9dea2f79cd6,0,0x1000000000000000]

theorem modulus_eq : value modulus = order := by decide

/-- C from AddWithCarry(x, NOT y, C). No other result of SBCS XZR
is live across the loop's non-flag-setting instructions. -/
def sbcs (c : Bool) (x y : UInt64) : Bool :=
  decide (2^64 ≤ x.toNat + (~~~y).toNat + c.toNat)

def flags (carry : Bool) : List UInt64 → List UInt64 → Bool
  | a :: xs,b :: ys => flags (sbcs carry a b) xs ys
  | _,_ => carry

theorem carry (c : Bool) (x y : UInt64) :
    sbcs c x y = true ↔ y.toNat + (!c).toNat ≤ x.toNat := by
  have hi := y.toNat_lt
  rw [sbcs,decide_eq_true_eq,UInt64.toNat_not]
  cases c <;> simp <;> omega

theorem loop (c : Bool) (xs ys : List UInt64) (n : xs.length = ys.length) :
    flags c xs ys = true ↔ value ys + (!c).toNat ≤ value xs := by
  induction xs generalizing c ys with
  | nil =>
    obtain rfl := List.eq_nil_of_length_eq_zero n.symm
    cases c <;> decide
  | cons x xs ih =>
    cases ys with
    | nil => simp at n
    | cons y ys =>
      rw [flags,ih _ _ (by simpa using n),value,value]
      have hx := x.toNat_lt
      have hy := y.toNat_lt
      have h := carry c x y
      cases hh : sbcs c x y <;> rw [hh] at h <;>
        cases c <;> simp at h ⊢ <;> omega

def reduced (bs : Bytes) := !(flags true (load 4 bs) modulus)

theorem canonical (bs : Bytes) (size : bs.length = 32) :
    reduced bs = decide (little bs < order) := by
  have l := loop true (load 4 bs) modulus (by rw [count];rfl)
  rw [read _ _ size,modulus_eq] at l
  apply Bool.eq_iff_iff.mpr
  simp only [reduced,Bool.not_eq_true',decide_eq_true_eq]
  rw [← Bool.not_eq_true,l]
  simp

theorem portable (bs : Bytes) (size : bs.length = 32) :
    reduced bs = scalarBytes bs := by
  rw [canonical _ size,scalarBytes_eq _ size]

theorem wide (raw : Bytes) :
    value (load 8 (SignatureInput.Sha.digest raw)) = little (SignatureInput.Sha.digest raw) :=
  read 8 _ (SignatureInput.Sha.digest_width raw)

end Fastpq.Security.ScalarWords
