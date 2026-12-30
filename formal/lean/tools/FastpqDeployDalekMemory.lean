import FastpqDeployDalekMachine

/-! Byte initialization, little-endian values and disjoint access
for the linked Dalek machine. Reads above the array may resolve to a
mapped literal. An uninitialized cell inside the array stays missing.
The size and separation lemmas allow short or out-of-bounds stores.
The round-trip lemmas require only the written slice to fit. -/
namespace Fastpq.Security.DeployDalekMemory
open DeployDalekMachine (Mem load store write bytes size)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
local notation "readByte" => DeployDalekMachine.read
set_option maxRecDepth 16000
set_option maxHeartbeats 350000

def Ready (m : Mem) (p n : Nat) : Prop :=
  ∀ i, i < n → (readByte m (p+i)).isSome = true

theorem loadNext (m : Mem) (p n : Nat) :
    load m p (n+1) = ((load m p n).1 + ((readByte m (p+n)).getD 0).toNat <<< (8*n),
      (load m p n).2 && (readByte m (p+n)).isSome) := by
  rw [load,List.range_succ,List.foldl_append,List.foldl_cons,List.foldl_nil]
  rfl

theorem ready (m : Mem) (p n : Nat) : (load m p n).2 = true ↔ Ready m p n := by
  induction n with
  | zero =>
    constructor
    · intro _ i hi;omega
    · intro _;rfl
  | succ n ih =>
    rw [loadNext]
    simp only [Bool.and_eq_true,ih]
    constructor
    · rintro ⟨a,b⟩ i hi
      by_cases h : i = n
      · subst i;exact b
      · exact a i (by omega)
    · exact fun h => ⟨fun i hi => h i (by omega),h n (by omega)⟩

theorem Ready.slice {m : Mem} {p n : Nat} (h : Ready m p n) (j k : Nat) (le : j+k ≤ n) :
    Ready m (p+j) k := by
  intro i hi
  rw [Nat.add_assoc]
  exact h _ (by omega)

theorem loadEq (m t : Mem) (p n : Nat)
    (eq : ∀ i, i < n → readByte m (p+i) = readByte t (p+i)) : load m p n = load t p n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [loadNext,loadNext t,ih (fun i hi => eq i (by omega)),eq n (by omega)]

theorem setRead (m : Mem) (p : Nat) (b : UInt8) (h : p < m.size) :
    readByte (m.setIfInBounds p (some b)) p = some b := by
  simp only [DeployDalekMachine.read,Array.size_setIfInBounds,Array.getElem?_setIfInBounds_self,
    h,↓reduceIte]
  rfl

theorem setOther (m : Mem) (p : Nat) (b : UInt8) (i : Nat) (h : p ≠ i) :
    readByte (m.setIfInBounds p (some b)) i = readByte m i := by
  simp only [DeployDalekMachine.read,Array.size_setIfInBounds,Array.getElem?_setIfInBounds_ne h]

theorem writeSnoc (m : Mem) (p : Nat) (bs : Bytes) (b : UInt8) :
    write m p (bs ++ [b]) = (write m p bs).setIfInBounds (p+bs.length) (some b) := by
  rw [write,List.zipIdx_append,List.zipIdx_singleton,Nat.zero_add,List.foldl_append]
  rfl

theorem writeAppend (m : Mem) (p : Nat) (bs : Bytes) (b : UInt8) :
    write m p (bs ++ [b]) = store (write m p bs) (p+bs.length) 1 b.toNat := by
  rw [writeSnoc]
  change _ = (write m p bs).setIfInBounds (p+bs.length) (some (UInt8.ofNat b.toNat))
  rw [UInt8.ofNat_toNat]

private theorem snoc {motive : Bytes → Prop} (nil : motive [])
    (step : ∀ bs b, motive bs → motive (bs ++ [b])) (bs : Bytes) : motive bs := by
  have rev (ys : Bytes) : motive ys.reverse := by
    induction ys with
    | nil => exact nil
    | cons b ys ih => rw [List.reverse_cons];exact step _ b ih
  simpa only [List.reverse_reverse] using rev bs.reverse

theorem writeSize (m : Mem) (p : Nat) (bs : Bytes) : (write m p bs).size = m.size := by
  induction bs using snoc with
  | nil => rfl
  | step bs b ih => rw [writeSnoc,Array.size_setIfInBounds,ih]

theorem writeKept (m : Mem) (p : Nat) (bs : Bytes) (i : Nat)
    (h : i < p ∨ p+bs.length ≤ i) : readByte (write m p bs) i = readByte m i := by
  induction bs using snoc with
  | nil => rfl
  | step bs b ih =>
    simp only [List.length_append,List.length_singleton] at h
    rw [writeSnoc,setOther _ _ _ _ (by omega),ih (by omega)]

theorem readWritten (m : Mem) (p : Nat) (bs : Bytes) (i : Nat)
    (h : p+bs.length ≤ m.size) (lo : i < bs.length) :
    readByte (write m p bs) (p+i) = bs[i]? := by
  induction bs using snoc with
  | nil => simp at lo
  | step bs b ih =>
    simp only [List.length_append,List.length_singleton] at h lo
    rw [writeSnoc]
    by_cases j : i < bs.length
    · rw [setOther _ _ _ _ (by omega),List.getElem?_append_left j,ih (by omega) j]
    · have same : i = bs.length := by omega
      subst i
      rw [setRead _ _ _ (by rw [writeSize];omega),List.getElem?_append_right (by omega),
        Nat.sub_self]
      rfl

theorem written (m : Mem) (p : Nat) (bs : Bytes) (h : p+bs.length ≤ m.size) :
    Ready (write m p bs) p bs.length := by
  intro i hi
  rw [readWritten _ _ _ _ h hi,List.getElem?_eq_getElem hi]
  rfl

theorem writeOutside (m : Mem) (p : Nat) (bs : Bytes) (q k : Nat)
    (h : q+k ≤ p ∨ p+bs.length ≤ q) : load (write m p bs) q k = load m q k :=
  loadEq _ _ _ _ fun i hi => writeKept _ _ _ _ (by omega)

/-- Store's list of unsigned shifts equals the recursive little-endian writer. -/
theorem nextByte (n x : Nat) :
    writeLE (n+1) x = writeLE n x ++ [(x >>> (8*n)).toUInt8] := by
  induction n generalizing x with
  | zero => rfl
  | succ n ih =>
    rw [writeLE,ih,writeLE,Nat.shiftRight_eq_div_pow,Nat.shiftRight_eq_div_pow,
      Nat.div_div_eq_div_mul,Nat.mul_succ,Nat.pow_add,Nat.mul_comm (2^(8*n))]
    rfl

theorem storeEq (m : Mem) (p n x : Nat) : store m p n x = write m p (writeLE n x) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [nextByte,writeSnoc,CompactFields.width,← ih]
    rw [store,List.range_succ,List.foldl_append]
    rfl

theorem stored (m : Mem) (p n x : Nat) (h : p+n ≤ m.size) :
    Ready (store m p n x) p n := by
  have a := written m p (writeLE n x) (by rw [CompactFields.width];exact h)
  rw [CompactFields.width,← storeEq] at a
  exact a

theorem storeSize (m : Mem) (p n x : Nat) : (store m p n x).size = m.size := by
  rw [storeEq,writeSize]

theorem kept (m : Mem) (p n x i : Nat) (h : i < p ∨ p+n ≤ i) :
    readByte (store m p n x) i = readByte m i := by
  rw [storeEq,writeKept _ _ _ _ (by rw [CompactFields.width];exact h)]

theorem outside (m : Mem) (p n x q k : Nat) (h : q+k ≤ p ∨ p+n ≤ q) :
    load (store m p n x) q k = load m q k :=
  loadEq _ _ _ _ fun i hi => kept _ _ _ _ _ (by omega)

private theorem snocValue (bs : Bytes) (b : UInt8) :
    little (bs ++ [b]) = little bs + b.toNat * 256^bs.length := by
  induction bs with
  | nil => simp [little]
  | cons a bs ih =>
    simp only [List.cons_append,List.length_cons,little,ih,Nat.pow_succ,Nat.mul_add]
    rw [Nat.mul_comm 256 (b.toNat * _),Nat.mul_assoc b.toNat,Nat.add_assoc]

theorem loadValue (m : Mem) (p n : Nat) : (load m p n).1 = little (bytes m p n) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [loadNext]
    simp only [ih,bytes,List.range_succ,List.map_append,List.map_cons,List.map_nil,snocValue,
      List.length_map,List.length_range,Nat.shiftLeft_eq,Nat.pow_mul]

theorem bytesWrite (m : Mem) (p : Nat) (bs : Bytes) (j k : Nat)
    (h : p+bs.length ≤ m.size) (sub : j+k ≤ bs.length) :
    bytes (write m p bs) (p+j) k = (bs.drop j).take k := by
  apply List.ext_getElem
  · simp only [bytes,List.length_map,List.length_range,List.length_take,List.length_drop]
    omega
  intro i hi hk
  simp only [bytes,List.length_map,List.length_range] at hi
  simp only [bytes,List.getElem_map,List.getElem_range,Nat.add_assoc,
    readWritten _ _ _ _ h (show j+i < bs.length by omega),
    List.getElem?_eq_getElem (show j+i < bs.length by omega),
    Option.getD_some,List.getElem_take,List.getElem_drop]

theorem loadWrite (m : Mem) (p : Nat) (bs : Bytes) (j k : Nat)
    (h : p+bs.length ≤ m.size) (sub : j+k ≤ bs.length) :
    load (write m p bs) (p+j) k = (little ((bs.drop j).take k),true) := by
  apply Prod.ext
  · rw [loadValue,bytesWrite _ _ _ _ _ h sub]
  · exact (ready ..).mpr ((written m p bs h).slice j k sub)

theorem littleWord (n x : Nat) : little (writeLE n x) = x % (256^n) := by
  induction n generalizing x with
  | zero => exact (Nat.mod_one x).symm
  | succ n ih =>
    rw [writeLE,little,ih,Nat.pow_succ,Nat.mul_comm (256^n),Nat.mod_mul]
    rfl

theorem loadedMod (m : Mem) (p n x : Nat) (h : p+n ≤ m.size) :
    load (store m p n x) p n = (x % 256^n,true) := by
  have len := CompactFields.width n x
  have eq := loadWrite m p (writeLE n x) 0 n (by omega) (by omega)
  rw [Nat.add_zero,List.drop_zero,List.take_of_length_le (by omega),
    littleWord,← storeEq] at eq
  exact eq

theorem loadedWidth (m : Mem) (p n x : Nat) (h : p+n ≤ m.size) (v : x < 256^n) :
    load (store m p n x) p n = (x,true) := by
  rw [loadedMod _ _ _ _ h,Nat.mod_eq_of_lt v]

theorem loaded (m : Mem) (p x : Nat) (h : p+8 ≤ m.size) (v : x < size) :
    (load (store m p 8 x) p 8).1 = x := by
  rw [loadedWidth _ _ _ _ h v]

#print axioms loadNext
#print axioms ready
#print axioms Ready.slice
#print axioms loadEq
#print axioms setRead
#print axioms setOther
#print axioms writeSnoc
#print axioms writeAppend
#print axioms snoc
#print axioms writeSize
#print axioms writeKept
#print axioms readWritten
#print axioms written
#print axioms writeOutside
#print axioms nextByte
#print axioms storeEq
#print axioms stored
#print axioms storeSize
#print axioms kept
#print axioms outside
#print axioms snocValue
#print axioms loadValue
#print axioms bytesWrite
#print axioms loadWrite
#print axioms littleWord
#print axioms loadedMod
#print axioms loadedWidth
#print axioms loaded
end Fastpq.Security.DeployDalekMemory
