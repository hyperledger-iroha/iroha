/-! The 16-byte comparison in the platform memcmp selected by the
transaction origin routines. CMEQ sets every bit of a matching lane.
The first UMINV detects a mismatch. ORR with the lane numbers keeps
255 on matches and the second UMINV selects the first differing byte.
The result uses the unsigned bytes loaded at that position. -/

-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
namespace Fastpq.Security.DispatchLanes
set_option maxHeartbeats 300000

/-- Only indices less than 16 are read from a register. -/
abbrev Block := Nat → UInt8

def cmeq (a b : Block) : Block := fun i => if a i = b i then 255 else 0
def orr (a b : Block) : Block := fun i => a i ||| b i
def ramp : Block := fun i => UInt8.ofNat i

private def reduce (v : Block) : Nat → Nat
  | 0 => 255
  | n+1 => min (reduce v n) (v n).toNat

def uminv (v : Block) : Nat := reduce v 16
def index (a b : Block) := uminv (orr (cmeq a b) ramp)

private theorem floor (v : Block) (n x : Nat) :
    x ≤ reduce v n ↔ x ≤ 255 ∧ ∀ i, i < n → x ≤ (v i).toNat := by
  induction n with
  | zero => simp [reduce]
  | succ n ih =>
    rw [reduce,Nat.le_min,ih]
    constructor
    · rintro ⟨⟨cap,earlier⟩,last⟩
      refine ⟨cap,?_⟩
      intro i hi
      by_cases e : i = n
      · exact e ▸ last
      · exact earlier i (by omega)
    · rintro ⟨cap,all⟩
      exact ⟨⟨cap,fun i hi => all i (by omega)⟩,all n (by omega)⟩

theorem bound (v : Block) : uminv v ≤ 255 :=
  ((floor v 16 (uminv v)).mp (Nat.le_refl _)).1

theorem equal (a b : Block) : uminv (cmeq a b) ≠ 0 ↔ ∀ i, i < 16 → a i = b i := by
  rw [show uminv (cmeq a b) ≠ 0 ↔ 1 ≤ uminv (cmeq a b) by omega,uminv,floor]
  constructor
  · intro h i hi
    have pos := h.2 i hi
    by_cases e : a i = b i
    · exact e
    · simp [cmeq,e] at pos
  · intro h
    refine ⟨by decide,?_⟩
    intro i hi
    simp [cmeq,h i hi]

theorem or_literal (v lit : Block) (hlit : ∀ i, i < 16 → lit i = UInt8.ofNat i) :
    uminv (orr v lit) = uminv (orr v ramp) := by
  have same (x : Nat) : x ≤ uminv (orr v lit) ↔ x ≤ uminv (orr v ramp) := by
    rw [uminv,uminv,floor,floor]
    exact and_congr_right fun _ => forall_congr' fun i =>
      imp_congr_right fun hi => by rw [orr,orr,hlit i hi,ramp]
  exact Nat.le_antisymm ((same _).mp (Nat.le_refl _)) ((same _).mpr (Nat.le_refl _))

private theorem mask (u : UInt8) : 255 ||| u = 255 := by
  rw [← UInt8.toBitVec_inj,UInt8.toBitVec_or]
  exact BitVec.allOnes_or

private theorem index_floor (a b : Block) (x : Nat) :
    x ≤ index a b ↔ x ≤ 255 ∧ ∀ i, i < 16 → a i ≠ b i → x ≤ i := by
  rw [index,uminv,floor]
  apply and_congr_right
  intro cap
  refine forall_congr' fun i => imp_congr_right fun hi => ?_
  by_cases e : a i = b i
  · simp only [orr,cmeq,e,↓reduceIte,mask]
    exact iff_of_true cap (fun ne => (ne rfl).elim)
  · simp only [orr,cmeq,e,↓reduceIte,UInt8.zero_or,ramp,UInt8.toNat_ofNat',
      Nat.mod_eq_of_lt (show i < 2^8 by omega),ne_eq,not_false_eq_true,true_implies]

theorem first (a b : Block) (h : uminv (cmeq a b) = 0) :
    index a b < 16 ∧ a (index a b) ≠ b (index a b) ∧ ∀ i, i < index a b → a i = b i := by
  have atMost := ((index_floor a b _).mp (Nat.le_refl _)).2
  have fits : index a b < 16 := by
    apply Nat.lt_of_not_ge
    intro ge
    apply (equal a b).mpr _ h
    intro i hi
    apply Classical.byContradiction
    intro ne
    have := atMost i hi ne
    omega
  refine ⟨fits,?_,?_⟩
  · intro e
    apply Nat.not_succ_le_self (index a b)
    apply (index_floor a b _).mpr
    refine ⟨by omega,?_⟩
    intro i hi ne
    have := atMost i hi ne
    have neq : index a b ≠ i := fun eq => ne (eq ▸ e)
    omega
  · intro i hi
    apply Classical.byContradiction
    intro ne
    have := atMost i (by omega) ne
    omega

/-- SUB X0,X0,X1 after two zero-extending byte loads. -/
def sub (a b : UInt8) : Nat := (a.toNat + 2^64 - b.toNat) % 2^64

theorem register (a b : UInt8) : sub a b = (a.toUInt64 - b.toUInt64).toNat := by
  rw [sub,UInt64.toNat_sub,UInt8.toNat_toUInt64,UInt8.toNat_toUInt64]
  congr 1
  have := b.toNat_lt
  omega

theorem low (a b : UInt8) : UInt32.ofNat (sub a b) = 0 ↔ a = b := by
  rw [← UInt32.toNat_inj,UInt32.toNat_ofNat',sub,← UInt8.toNat_inj]
  change _ = (0 : Nat) ↔ _
  have := a.toNat_lt
  have := b.toNat_lt
  rw [Nat.mod_mod_of_dvd _ (show 2^32 ∣ 2^64 by decide)]
  omega

theorem signed (a b : UInt8) :
    (UInt32.ofNat (sub a b)).toInt32.toInt = (a.toNat : Int) - b.toNat := by
  rw [← Int32.toInt_toBitVec,UInt32.toBitVec_toInt32,BitVec.toInt_eq_toNat_cond,
    UInt32.toNat_toBitVec,UInt32.toNat_ofNat',sub]
  have := a.toNat_lt
  have := b.toNat_lt
  rw [Nat.mod_mod_of_dvd _ (show 2^32 ∣ 2^64 by decide)]
  split <;> omega

#print axioms bound
#print axioms equal
#print axioms or_literal
#print axioms first
#print axioms register
#print axioms low
#print axioms signed
end Fastpq.Security.DispatchLanes
