import Fastpq.Security.PayloadBytes

/-! Compact Norito fields of the DEEP proof. The candidate frame fits
in three seven-bit length digits. Sequence counts remain fixed u64s.
Every field reader returns the unconsumed input, and the round-trip
theorems quantify over arbitrary following fields. -/

-- Rust: crates/norito/src/core.rs::fn encode_varint(
-- Rust: crates/norito/src/core.rs::fn write_seq_len<
-- Rust: crates/norito/src/core.rs::fn write_seq_len_with_flags<
-- Rust: crates/norito/src/core.rs::fn write_len_with_flags<
-- Rust: crates/norito/src/core.rs::fn default_encode_flags()
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const MAX_FRAME_BYTES:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const MAX_SEQUENCE_ELEMENTS:

namespace Fastpq.Security.NoritoProof
open DecoderRefinement
noncomputable section

abbrev Bytes := List UInt8
abbrev Reader (A : Type) := Bytes → Option (A × Bytes)

private theorem written (n x : Nat) : (writeLE n x).length = n := by
  induction n generalizing x <;> simp [writeLE, *]

private theorem little_written (n x : Nat) (h : x < 256^n) : little (writeLE n x) = x := by
  induction n generalizing x with
  | zero => simp [little,writeLE]; simp at h; omega
  | succ n ih =>
    rw [Nat.pow_succ] at h
    rw [writeLE,little,ih _ (by omega),Nat.toUInt8,UInt8.toNat_ofNat']
    omega

/-- Compact unsigned little-endian base-128 length. -/
def digits : Nat → Nat → Bytes
  | 0, _ => []
  | k+1, n =>
    if n < 128 then [n.toUInt8]
    else (128+n%128).toUInt8 :: digits k (n/128)

def lengthReader : Nat → Reader Nat
  | 0, _ => none
  | _+1, [] => none
  | k+1, b::bs =>
    if b.toNat < 128 then some (b.toNat,bs)
    else (lengthReader k bs).map (fun p => (b.toNat-128+128*p.1,p.2))

theorem length_roundtrip (k n : Nat) (hk : 0 < k) (fit : n < 128^k) (rest : Bytes) :
    lengthReader k (digits k n ++ rest) = some (n,rest) := by
  induction k generalizing n with
  | zero => contradiction
  | succ k ih =>
    rw [digits]
    split
    · next h =>
      have eq : n.toUInt8.toNat = n := by rw [Nat.toUInt8,UInt8.toNat_ofNat']; omega
      rw [List.cons_append,List.nil_append,lengthReader,eq,if_pos h]
    · next h =>
      rw [Nat.pow_succ] at fit
      have pos : 0 < k := by
        cases k with
        | zero => simp at fit; omega
        | succ => omega
      have eq : (128+n%128).toUInt8.toNat = 128+n%128 := by
        rw [Nat.toUInt8,UInt8.toNat_ofNat']; omega
      rw [List.cons_append,lengthReader,eq,if_neg (by omega),ih (n/128) pos (by omega)]
      simp only [Option.map_some,Option.some.injEq,Prod.mk.injEq,and_true]
      omega

/-- A partial binary codec. The validity test bounds the representations
of machine integers and the lengths of all nested fields. -/
structure Codec (A : Type) where
  put : A → Bytes
  read : Reader A
  valid : A → Bool
  inverse : ∀ a, valid a = true → ∀ rest, read (put a ++ rest) = some (a,rest)

namespace Codec
variable {A B : Type}

def number (n : Nat) : Codec Nat where
  put := writeLE n
  read bs := if n ≤ bs.length then some (little (bs.take n),bs.drop n) else none
  valid x := decide (x < 256^n)
  inverse x h r := by
    rw [if_pos (by rw [List.length_append,written]; omega)]
    have take : (writeLE n x ++ r).take n = writeLE n x :=
      (congrArg (fun k => (writeLE n x ++ r).take k) (written n x).symm).trans List.take_left
    have drop : (writeLE n x ++ r).drop n = r :=
      (congrArg (fun k => (writeLE n x ++ r).drop k) (written n x).symm).trans List.drop_left
    rw [take,drop,little_written _ _ (of_decide_eq_true h)]

def raw (c : DeepPayload.Codec A) : Codec A where
  put a := bytesOf (c.put a)
  read bs := (c.parse (bs.take (8*c.count))).map (fun a => (a,bs.drop (8*c.count)))
  valid _ := true
  inverse a _ rest := by
    rw [← (c.bytes a).2,List.take_left,List.drop_left,(c.parse_iff _ _).mpr rfl]
    rfl

def finish (c : Codec A) (bs : Bytes) : Option A :=
  (c.read bs).bind (fun p => if p.2.isEmpty then some p.1 else none)

theorem complete (c : Codec A) (a : A) (h : c.valid a = true) :
    c.finish (c.put a) = some a := by
  have hit := c.inverse a h []
  rw [List.append_nil] at hit
  rw [finish,hit]
  rfl

def pair (c : Codec A) (d : Codec B) : Codec (A × B) where
  put p := c.put p.1 ++ d.put p.2
  read bs := (c.read bs).bind fun p =>
    (d.read p.2).map (fun q => ((p.1,q.1),q.2))
  valid p := c.valid p.1 && d.valid p.2
  inverse p h r := by
    obtain ⟨l,t⟩ := Bool.and_eq_true_iff.mp h
    simp only [List.append_assoc,c.inverse p.1 l,Option.bind_some,d.inverse p.2 t,Option.map_some]

def convert (c : Codec A) (pack : B → A) (unpack : A → B) (id : ∀ b, unpack (pack b) = b) :
    Codec B where
  put b := c.put (pack b)
  read bs := (c.read bs).map (fun p => (unpack p.1,p.2))
  valid b := c.valid (pack b)
  inverse b h r := by rw [c.inverse _ h,Option.map_some,id]

/-- Parse one compact field into a slice of exactly its advertised size. -/
def field (c : Codec A) : Codec A where
  put a := digits 3 (c.put a).length ++ c.put a
  read bs := (lengthReader 3 bs).bind fun p =>
    if p.1 ≤ p.2.length then
      (c.finish (p.2.take p.1)).map (fun a => (a,p.2.drop p.1))
    else none
  valid a := decide ((c.put a).length < 128^3) && c.valid a
  inverse a h r := by
    obtain ⟨len,ok⟩ := Bool.and_eq_true_iff.mp h
    rw [List.append_assoc,length_roundtrip _ _ (by decide) (of_decide_eq_true len)]
    simp only [Option.bind_some,List.length_append,Nat.le_add_right,if_true,
      List.take_left,List.drop_left,c.complete a ok,Option.map_some]

def many (c : Codec A) : Nat → Reader (List A)
  | 0, bs => some ([],bs)
  | n+1, bs => (c.read bs).bind fun p =>
    (many c n p.2).map fun t => (p.1::t.1,t.2)

theorem many_inverse (c : Codec A) (xs : List A) (ok : xs.all c.valid = true) (r : Bytes) :
    many c xs.length (xs.flatMap c.put ++ r) = some (xs,r) := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [List.all_cons,Bool.and_eq_true] at ok
    simp only [List.flatMap_cons,List.append_assoc,many,
      c.inverse x ok.1,Option.bind_some,ih ok.2,Option.map_some]

/-- The element codec is applied once per count. Ordinary vectors
frame each element. Compact FRI fibers use a raw element codec. -/
def sequence (size : Codec Nat) (item : Codec A) : Codec (List A) where
  put xs := size.put xs.length ++ xs.flatMap item.put
  read bs := (size.read bs).bind fun p =>
    if p.1 ≤ 1283 then many item p.1 p.2 else none
  valid xs := (size.valid xs.length && decide (xs.length ≤ 1283)) && xs.all item.valid
  inverse xs h r := by
    obtain ⟨l,v⟩ := Bool.and_eq_true_iff.mp h
    obtain ⟨fit,len⟩ := Bool.and_eq_true_iff.mp l
    rw [List.append_assoc,size.inverse _ fit]
    simp only [Option.bind_some,if_pos (of_decide_eq_true len),many_inverse item xs v]

def vector (c : Codec A) := sequence (number 8) c.field

def restrict (c : Codec A) (p : A → Bool) : Codec A where
  put := c.put
  read bs := (c.read bs).bind fun q => if p q.1 then some q else none
  valid x := c.valid x && p x
  inverse x h r := by
    obtain ⟨ok,test⟩ := Bool.and_eq_true_iff.mp h
    rw [c.inverse _ ok]
    simp only [Option.bind_some,test,if_true]

/-- The count is checked before reading the vector. The default in
the total index function is unreachable for an admitted count. -/
def array (c : Codec A) (n : Nat) (fallback : A) : Codec (Fin n → A) :=
  (sequence ((number 8).restrict (· == n)) c.field).convert List.ofFn
    (fun xs i => xs[i.val]?.getD fallback) (by
      intro f
      funext i
      simp)

end Codec
end
end Fastpq.Security.NoritoProof
