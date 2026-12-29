import FastpqGuardText
import FastpqInvCode

/-! The zero-key branch of public_key::validate, words 9–26. Each eight
bytes contribute a mask whose largest value is 255. The intermediate
pairwise byte sums never wrap. -/
namespace Fastpq.Security.GuardZero
open NoritoProof (Bytes)
open GuardText (validate validateEntry weights weightsEntry)
set_option maxRecDepth 16384
set_option maxHeartbeats 1400000

def halfCode (src dst : Nat) : List Nat :=
  [InvCode.rn 0x4e209800 0 src,InvCode.reg 0x4e601c00 0 2 0,
   0x4e20bc00,0x4e20bc00,0x4e20bc00,InvCode.rn 0x0e023c00 dst 0]

def body : List Nat :=
  [InvCode.rn 0xad400000 1 19,0xf0003c68,InvCode.imm 0x3dc00000 2 8 (352/16)] ++
  halfCode 0 8 ++ halfCode 1 9 ++
  [InvCode.reg 0x2a000000 8 9 8,InvCode.mask 0x72000000 31 8 0 16,
   0x54000000 + 32*(59-26)]

def Linked : Prop :=
  (validate.drop 9).take 18 = body ∧ body.length = 18 ∧
  validate[59]? = some 0x52800020 ∧ validate[60]? = some (0x14000000+(64-60)) ∧
  weights = [1,2,4,8,16,32,64,128,1,2,4,8,16,32,64,128]

theorem sites : Linked := ⟨rfl,rfl,rfl,rfl,rfl⟩

/-- Forward ADRP and scaled LDR Q2. -/
def literal (slide : Nat) :=
  let adrp := validate[10]?.getD 0
  let ldr := validate[11]?.getD 0
  let pages := adrp/2^29%4 + 4*(adrp/32%2^19)
  (slide+validateEntry+40)/4096*4096 + pages*4096 + 16*(ldr/1024%4096)

theorem address (slide : Nat) (aligned : slide%4096 = 0) :
    literal slide = slide+weightsEntry := by
  change (slide+validateEntry+40)/4096*4096 + 1935*4096 + 352 = _
  unfold validateEntry weightsEntry
  omega

abbrev Lanes := Nat → UInt8
def load (xs : Bytes) (off : Nat) : Lanes := fun i => xs[off+i]?.getD 0
def cmeq (q : Lanes) : Lanes := fun i => if q i = 0 then 255 else 0
def bic (a b : Lanes) : Lanes := fun i => a i &&& ~~~(b i)

/-- Both ADDP operands name the same register. Thus lanes 8–15
repeat lanes 0–7 at each stage. -/
def addp (q : Lanes) : Lanes := fun i => q (2*(i%8)) + q (2*(i%8)+1)
def reduce (q : Lanes) := addp (addp (addp (bic (load weights 0) (cmeq q))))
def umov (q : Lanes) := (q 0).toNat + 256*(q 1).toNat

def run (key : Bytes) : Bool :=
  let q1 := load key 0
  let q0 := load key 16
  let w8 := umov (reduce q0)
  let w9 := umov (reduce q1)
  decide ((w9 ||| w8) &&& (2^16-1) = 0)

private def Tracks (x : UInt8) (limit : Nat) (p : Prop) :=
  x.toNat ≤ limit ∧ (x.toNat = 0 ↔ p)

private theorem join {x y : UInt8} {m n : Nat} {p q : Prop}
    (a : Tracks x m p) (b : Tracks y n q) (fits : m+n < 256 := by decide) :
    Tracks (x+y) (m+n) (p ∧ q) := by
  unfold Tracks at *
  rw [UInt8.toNat_add,Nat.mod_eq_of_lt (by omega)]
  rw [← a.2,← b.2]
  omega

private theorem bit (w : UInt8) (q : Lanes) (j : Nat) (nz : 0 < w.toNat := by decide) :
    Tracks (w &&& ~~~(cmeq q j)) w.toNat (q j = 0) := by
  unfold Tracks cmeq
  split <;> rename_i h
  · rw [show ~~~(255 : UInt8) = 0 by decide,UInt8.and_zero,UInt8.toNat_zero]
    simp only [h,iff_self,and_true,Nat.zero_le]
  · rw [UInt8.toNat_and,show (~~~(0 : UInt8)).toNat = 2^8-1 by decide,
      Nat.and_two_pow_sub_one_eq_mod,Nat.mod_eq_of_lt w.toNat_lt]
    simp only [h,Nat.ne_of_gt nz,iff_self,and_true,Nat.le_refl]

private theorem octet (q : Lanes) (k : Nat) (idx : k = 0 ∨ k = 1) :
    (reduce q k).toNat = 0 ↔ ∀ j, j < 8 → q (8*k+j) = 0 := by
  have z := (join
    (join (join (bit 1 q (8*k)) (bit 2 q (8*k+1)))
      (join (bit 4 q (8*k+2)) (bit 8 q (8*k+3))))
    (join (join (bit 16 q (8*k+4)) (bit 32 q (8*k+5)))
      (join (bit 64 q (8*k+6)) (bit 128 q (8*k+7))))).2
  refine Iff.trans (b := ((q (8*k) = 0 ∧ q (8*k+1) = 0) ∧ q (8*k+2) = 0 ∧ q (8*k+3) = 0) ∧
    (q (8*k+4) = 0 ∧ q (8*k+5) = 0) ∧ q (8*k+6) = 0 ∧ q (8*k+7) = 0) ?_ ?_
  · rcases idx with rfl|rfl <;> exact z
  · constructor
    · rintro ⟨⟨⟨a,b⟩,c,d⟩,⟨e,f⟩,g,h⟩ j hj
      rcases (show j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 ∨ j = 4 ∨ j = 5 ∨ j = 6 ∨ j = 7 by omega) with
        rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl <;> assumption
    · intro h
      exact ⟨⟨⟨h 0 (by decide),h 1 (by decide)⟩,⟨h 2 (by decide),h 3 (by decide)⟩⟩,
        ⟨⟨h 4 (by decide),h 5 (by decide)⟩,⟨h 6 (by decide),h 7 (by decide)⟩⟩⟩

private theorem halves (q : Lanes) (n : Nat) :
    (∀ j, j < n → q j = 0) ∧ (∀ j, j < n → q (n+j) = 0) ↔
      ∀ i, i < 2*n → q i = 0 := by
  constructor
  · rintro ⟨lo,hi⟩ i lt
    by_cases h : i < n
    · exact lo i h
    · simpa only [Nat.add_sub_of_le (by omega : n ≤ i)] using hi (i-n) (by omega)
  · exact fun h => ⟨fun i lt => h i (by omega),fun i lt => h (n+i) (by omega)⟩

theorem half (q : Lanes) : umov (reduce q) &&& (2^16-1) = 0 ↔ ∀ i, i < 16 → q i = 0 := by
  have bound : umov (reduce q) < 2^16 := by
    unfold umov
    have a := UInt8.toNat_lt (reduce q 0)
    have b := UInt8.toNat_lt (reduce q 1)
    omega
  rw [Nat.and_two_pow_sub_one_eq_mod,Nat.mod_eq_of_lt bound,← halves q 8]
  have a := octet q 0 (.inl rfl)
  have b := octet q 1 (.inr rfl)
  simp only [Nat.mul_zero,Nat.zero_add,Nat.mul_one] at a b
  rw [← a,← b,umov]
  omega

theorem correct (key : Bytes) (h : key.length = 32) : run key = key.all (· == 0) := by
  have both (a b : Nat) : a ||| b = 0 ↔ a = 0 ∧ b = 0 := by
    constructor
    · intro e
      exact ⟨Nat.eq_zero_of_le_zero (e ▸ (Nat.left_le_or : a ≤ a ||| b)),
        Nat.eq_zero_of_le_zero (e ▸ (Nat.right_le_or : b ≤ a ||| b))⟩
    · rintro ⟨rfl,rfl⟩; rfl
  rw [Bool.eq_iff_iff]
  simp only [run,decide_eq_true_eq,Nat.and_or_distrib_right,
    both,half,List.all_eq_true,beq_iff_eq]
  have high : load key 16 = fun j => load key 0 (16+j) := by
    funext j; simp only [load,Nat.zero_add]
  rw [high]
  rw [halves]
  constructor
  · intro z x mem
    obtain ⟨i,lt,rfl⟩ := List.mem_iff_getElem.mp mem
    simpa only [load,Nat.zero_add,List.getElem?_eq_getElem lt,Option.getD_some] using z i (by omega)
  · intro z i lt
    have hi : i < key.length := by omega
    simpa only [load,Nat.zero_add,List.getElem?_eq_getElem hi,Option.getD_some] using
      z key[i] (List.getElem_mem hi)

structure Checked : Prop where
  linked : Linked
  data : ∀ slide, slide%4096 = 0 → literal slide = slide+weightsEntry
  reduction : ∀ q, umov (reduce q) &&& (2^16-1) = 0 ↔ ∀ i, i < 16 → q i = 0
  result : ∀ key : Bytes, key.length = 32 → run key = key.all (· == 0)

theorem checked : Checked := ⟨sites,address,half,correct⟩

end Fastpq.Security.GuardZero
