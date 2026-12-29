import FastpqGuardLoad

/-! The arm64 field loader builds each 51-bit limb from high bits
down. Each ORR inserts a byte or a carry in a range where the high
part is zero. The final limb discards the encoded sign bit. -/
namespace Fastpq.Security.GuardRead
open NoritoProof (Bytes)
open DecoderRefinement (little)
open StrictField (Fp Limbs B)
open GuardLoad
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

private theorem shift (x k : Nat) (h : x*2^k < 2^64) : left x k = x <<< k := by
  unfold left
  rw [Nat.mod_eq_of_lt (by rw [Nat.shiftLeft_eq]; exact h)]

private theorem extend (n : Nat) {y : Nat} (hy : y < 256) (x : Nat)
    (small : n ≤ 56 := by decide) :
    orl (x <<< (8+n)) y n = (x*256+y) <<< n := by
  have fit : y*2^n < 2^64 := by
    have p : 2^n ≤ 2^56 := Nat.pow_le_pow_right (by decide) small
    exact Nat.lt_of_le_of_lt (Nat.mul_le_mul (by omega : y ≤ 255) p) (by decide)
  rw [orl,shift y n fit,Nat.shiftLeft_add,← Nat.shiftLeft_or_distrib,
    ← Nat.shiftLeft_add_eq_or_of_lt (i := 8) hy,Nat.shiftLeft_eq x 8]

private theorem split (n : Nat) {y : Nat} (hy : y < 2^n) (x : Nat) :
    x <<< n ||| y = x*2^n+y := by
  rw [← Nat.shiftLeft_add_eq_or_of_lt hy,Nat.shiftLeft_eq]

private def A (w a b c : Nat) := w + 2^32*(a+256*(b+256*c))
private def B6 (a b c d e f : Nat) := a+256*(b+256*(c+256*(d+256*(e+256*f))))
private def C (a b c w : Nat) := a+256*(b+256*(c+256*w))
private def D (a b w : Nat) := a+256*(b+256*w)

private theorem limbA {w a b c : Nat}
    (hw : w < 2^32) (ha : a < 256) (hb : b < 256) :
    first w a b c = A w a b c%B ∧ c/8 = A w a b c/B := by
  have ins : GuardLoad.insert (left b 40) c 48 3 = (c%8*256+b) <<< 40 := by
    simp only [GuardLoad.insert,GuardLoad.low,GuardLoad.left,Nat.and_two_pow_sub_one_eq_mod,Nat.shiftLeft_eq]
    omega
  rw [first,ins,GuardLoad.orl,GuardLoad.orl,shift w 0 (by omega),Nat.shiftLeft_zero,Nat.or_assoc,
    Nat.or_comm w,← Nat.or_assoc,← orl,extend 32 ha,split 32 hw]
  unfold A B
  omega

private theorem limbB {r a b c d e f : Nat}
    (hr : r < 256) (ha : a < 256) (hb : b < 256) (hc : c < 256)
    (hd : d < 256) (he : e < 256) :
    second r a b c d e f = (B6 a b c d e f*32 + r/8)%B ∧
    f/64 = (B6 a b c d e f*32 + r/8)/B := by
  dsimp only [second]
  rw [GuardLoad.low,Nat.and_two_pow_sub_one_eq_mod,shift _ 45 (by omega),
    extend 37 he,extend 29 hd,extend 21 hc,extend 13 hb,extend 5 ha,orr,
    Nat.shiftRight_eq_div_pow,split 5 (by omega : r/2^3 < 2^5)]
  unfold B6 B
  omega

private theorem limbC {r a b c w : Nat}
    (hr : r < 256) (ha : a < 256) (hb : b < 256) (hc : c < 256) :
    third r a b c w = (C a b c w*4 + r/64)%B ∧
    w/2^25 = (C a b c w*4 + r/64)/B := by
  rw [third,GuardLoad.low,Nat.and_two_pow_sub_one_eq_mod,shift _ 26 (by omega),
    extend 18 hc,extend 10 hb,extend 2 ha,orr,
    Nat.shiftRight_eq_div_pow,split 2 (by omega : r/2^6 < 2^2)]
  unfold C B
  omega

private theorem limbD {r a b w : Nat}
    (hr : r < 2^32) (ha : a < 256) (hb : b < 256) :
    fourth r a b w = (D a b w*128 + r/2^25)%B ∧
    w/2^28 = (D a b w*128 + r/2^25)/B := by
  rw [fourth,GuardLoad.low,Nat.and_two_pow_sub_one_eq_mod,shift _ 23 (by omega),
    extend 15 hb,extend 7 ha,orr,
    Nat.shiftRight_eq_div_pow,split 7 (by omega : r/2^25 < 2^7)]
  unfold D B
  omega

private theorem limbE {r a b c d e f : Nat}
    (hr : r < 2^32) (ha : a < 256) (hb : b < 256) (hc : c < 256)
    (hd : d < 256) (he : e < 256) :
    fifth r a b c d e f = B6 a b c d e f%2^47*16 + r/2^28 := by
  dsimp only [fifth]
  rw [GuardLoad.low,Nat.and_two_pow_sub_one_eq_mod,shift _ 44 (by omega),
    extend 36 he,extend 28 hd,extend 20 hc,extend 12 hb,extend 4 ha,orr,
    Nat.shiftRight_eq_div_pow,split 4 (by omega : r/2^28 < 2^4)]
  unfold B6
  omega

private def groups (key : Bytes) : Limbs :=
  let b := byte key
  let w := word key
  ⟨A (w 0) (b 4) (b 5) (b 6),B6 (b 7) (b 8) (b 9) (b 10) (b 11) (b 12),
   C (b 13) (b 14) (b 15) (w 16),D (b 20) (b 21) (w 22),
   B6 (b 26) (b 27) (b 28) (b 29) (b 30) (b 31)⟩

private theorem unpack (key : Bytes) : limbs key = StrictField.unpack (groups key) := by
  have b (i : Nat) : byte key i < 256 := UInt8.toNat_lt _
  have w (i : Nat) : word key i < 2^32 := by
    have fit := (CompactFields.write_little ((key.drop i).take 4)).2
    have h : ((key.drop i).take 4).length ≤ 4 := by rw [List.length_take]; omega
    exact Nat.lt_of_lt_of_le fit (Nat.pow_le_pow_right (by decide : 0 < 256) h)
  obtain ⟨a,ab⟩ := limbA (c := byte key 6) (w 0) (b 4) (b 5)
  obtain ⟨l,bc⟩ := limbB (f := byte key 12) (b 6) (b 7) (b 8) (b 9) (b 10) (b 11)
  obtain ⟨c,cd⟩ := limbC (w := word key 16) (b 12) (b 13) (b 14) (b 15)
  obtain ⟨d,de⟩ := limbD (w := word key 22) (w 16) (b 20) (b 21)
  have e := limbE (f := byte key 31) (w 22) (b 26) (b 27) (b 28) (b 29) (b 30)
  simp only [limbs,StrictField.unpack,groups,← ab,← bc,← cd,← de,a,l,c,d,e]

private theorem grouping (key : Bytes) (h : key.length = 32) :
    groups key = StrictField.readGroups key := by
  rw [← FiatPoint.index_eq key h]
  generalize FiatPoint.index key h = b
  change (⟨A (little [b 0,b 1,b 2,b 3]) (b 4).toNat (b 5).toNat (b 6).toNat,
    B6 (b 7).toNat (b 8).toNat (b 9).toNat (b 10).toNat (b 11).toNat (b 12).toNat,
    C (b 13).toNat (b 14).toNat (b 15).toNat (little [b 16,b 17,b 18,b 19]),
    D (b 20).toNat (b 21).toNat (little [b 22,b 23,b 24,b 25]),
    B6 (b 26).toNat (b 27).toNat (b 28).toNat (b 29).toNat (b 30).toNat (b 31).toNat⟩ : Limbs) =
    ⟨little [b 0,b 1,b 2,b 3,b 4,b 5,b 6],little [b 7,b 8,b 9,b 10,b 11,b 12],
     little [b 13,b 14,b 15,b 16,b 17,b 18,b 19],little [b 20,b 21,b 22,b 23,b 24,b 25],
     little [b 26,b 27,b 28,b 29,b 30,b 31]⟩
  simp only [A,B6,C,D,little,Limbs.mk.injEq,Nat.mul_zero,Nat.add_zero,and_true]
  omega

theorem projected (key : Bytes) (h : key.length = 32) (s : CPU) :
    execute key s = StrictField.fromBytes key := by
  rw [executed,unpack,grouping key h]
  rfl

def initial : CPU := ⟨fun _ => 0,fun _ => 0⟩

def run (key : Bytes) (h : key.length = 32) : Fp :=
  ⟨execute key initial,by rw [projected key h]; exact (StrictField.fromBytes_eq key h).1⟩

theorem correct (key : Bytes) (h : key.length = 32) : run key h = FiatPoint.read key h := by
  rw [FiatPoint.read_eq,run,StrictField.decode]
  congr 1
  exact projected key h initial

structure Checked : Prop where
  linked : Linked
  output : ∀ key : Bytes, key.length = 32 → ∀ s, execute key s = StrictField.fromBytes key
  agrees : ∀ (key : Bytes) (h : key.length = 32), run key h = FiatPoint.read key h

theorem checked : Checked := ⟨sites,projected,correct⟩

end Fastpq.Security.GuardRead
