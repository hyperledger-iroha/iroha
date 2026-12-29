import Init

/-! Byte copies for the 40- and 48-byte lifecycle closures. Addresses are
natural offsets in one memory. The caller supplies disjoint ranges for
memcpy. Each step reads the memory left by the preceding step. -/
namespace Fastpq.Security.DispatchCopy

abbrev Bytes := Nat → UInt8

private def put (m : Bytes) (p : Nat) (b : UInt8) : Bytes :=
  fun q => if q = p then b else m q

/-- Copy bytes in ascending address order. -/
def copy (m : Bytes) (dst src : Nat) : Nat → Bytes
  | 0 => m
  | n+1 =>
    let current := copy m dst src n
    put current (dst+n) (current (src+n))

theorem byte_copy_other (m : Bytes) (dst src n p : Nat) (outside : p < dst ∨ dst+n ≤ p) :
    copy m dst src n p = m p := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [copy, put]
    split
    · omega
    · exact ih (by omega)

theorem byte_copy (m : Bytes) (dst src n i : Nat) (apart : dst+n ≤ src ∨ src+n ≤ dst)
    (bound : i < n) : copy m dst src n (dst+i) = m (src+i) := by
  induction n with
  | zero => omega
  | succ n ih =>
    rw [copy, put]
    split
    · have same : i = n := by omega
      subst i
      exact byte_copy_other m dst src n (src+n) (by omega)
    · exact ih (by omega) (by omega)

def readLE (m : Bytes) (p : Nat) : Nat → Nat
  | 0 => 0
  | n+1 => (m p).toNat + 256 * readLE m (p+1) n

/-- Read one little-endian machine word, including at unaligned offsets. -/
def word (m : Bytes) (p : Nat) : Nat := readLE m p 8

theorem read_lt (m : Bytes) (p n : Nat) : readLE m p n < 256^n := by
  induction n generalizing p with
  | zero => exact Nat.zero_lt_one
  | succ n ih =>
    have next := ih (p+1)
    have byte : (m p).toNat < 256 := (m p).toNat_lt
    rw [readLE, Nat.pow_succ]
    omega

theorem word_lt (m : Bytes) (p : Nat) : word m p < 2^64 := read_lt m p 8

theorem same_read (m v : Bytes) (p q n : Nat)
    (same : ∀ i, i < n → m (p+i) = v (q+i)) :
    readLE m p n = readLE v q n := by
  induction n generalizing p q with
  | zero => rfl
  | succ n ih =>
    have first : m p = v q := same 0 (Nat.zero_lt_succ n)
    rw [readLE, readLE, first, ih (p+1) (q+1)]
    intro i lt
    rw [show p+1+i = p+(i+1) by omega, show q+1+i = q+(i+1) by omega]
    exact same (i+1) (by omega)

theorem word_copy (m : Bytes) (dst src n i : Nat) (apart : dst+n ≤ src ∨ src+n ≤ dst)
    (bound : i+8 ≤ n) : word (copy m dst src n) (dst+i) = word m (src+i) := by
  apply same_read
  intro j lt
  rw [Nat.add_assoc, Nat.add_assoc src]
  exact byte_copy m dst src n (i+j) apart (by omega)

theorem word_copy_other (m : Bytes) (dst src n p : Nat) (outside : p+8 ≤ dst ∨ dst+n ≤ p) :
    word (copy m dst src n) p = word m p := by
  apply same_read
  intro j lt
  exact byte_copy_other m dst src n (p+j) (by omega)

def writeLE : Nat → Bytes → Nat → Nat → Bytes
  | 0, m, _, _ => m
  | n+1, m, p, x => writeLE n (put m p x.toUInt8) (p+1) (x / 256)

/-- Store the low 64 bits, least significant byte first. -/
def store (m : Bytes) (p x : Nat) : Bytes := writeLE 8 m p (x % 2^64)

theorem write_other (n : Nat) (m : Bytes) (dst x p : Nat)
    (outside : p < dst ∨ dst+n ≤ p) : writeLE n m dst x p = m p := by
  induction n generalizing m dst x with
  | zero => rfl
  | succ n ih =>
    rw [writeLE, ih _ _ _ (by omega), put]
    split
    · omega
    · rfl

theorem read_write (n : Nat) (m : Bytes) (p x : Nat) (fit : x < 256^n) :
    readLE (writeLE n m p x) p n = x := by
  induction n generalizing m p x with
  | zero =>
    rw [readLE]
    simp only [Nat.pow_zero] at fit
    omega
  | succ n ih =>
    rw [Nat.pow_succ] at fit
    rw [readLE, writeLE, write_other _ _ _ _ _ (by omega), ih _ _ _ (by omega)]
    simp only [put, ↓reduceIte, Nat.toUInt8, UInt8.toNat_ofNat']
    omega

theorem word_store (m : Bytes) (p x : Nat) :
    word (store m p x) p = x % 2^64 :=
  read_write 8 m p (x % 2^64) (Nat.mod_lt _ (by decide))

theorem byte_store_other (m : Bytes) (dst x p : Nat) (outside : p < dst ∨ dst+8 ≤ p) :
    store m dst x p = m p :=
  write_other 8 m dst (x % 2^64) p outside

theorem word_store_other (m : Bytes) (dst x p : Nat) (outside : p+8 ≤ dst ∨ dst+8 ≤ p) :
    word (store m dst x) p = word m p := by
  apply same_read
  intro j lt
  exact byte_store_other m dst x (p+j) (by omega)

#print axioms read_lt
#print axioms same_read
#print axioms read_write
#print axioms write_other
#print axioms byte_copy_other
#print axioms byte_copy
#print axioms word_lt
#print axioms word_copy
#print axioms word_copy_other
#print axioms word_store
#print axioms byte_store_other
#print axioms word_store_other

end Fastpq.Security.DispatchCopy
