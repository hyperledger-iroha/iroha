import FastpqInvLinear

/-! The four EXTR #59 instructions in each signed update. Each reads
the current result word and its successor before either is overwritten.
The surviving 256 bits are interpreted as a two's-complement integer. -/
namespace Fastpq.Security.InvExtract
open InvOperands (Words Fits Range unpack)
open InvLinear (Word Result decode raw)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

def extr (hi lo : Int) := ((lo+2^64*hi)/2^59)%2^64

def shift (r : Result) : Words :=
  ⟨extr r.low.w1 r.low.w0,extr r.low.w2 r.low.w1,
    extr r.low.w3 r.low.w2,extr r.top r.low.w3⟩

theorem pair (hi lo : Int) (h : Word lo) :
    extr hi lo = lo/2^59 + 32*(hi%2^59) := by
  unfold Word at h
  unfold extr
  have parts : (2:Int)^64*hi = 2^59*(32*hi) := by omega
  rw [parts,Int.add_mul_ediv_left _ _ (by decide)]
  have join : lo/2^59+32*hi = (lo/2^59+32*(hi%2^59)) + 2^64*(hi/2^59) := by omega
  rw [join,Int.add_mul_emod_self_left,Int.emod_eq_of_lt (by omega) (by omega)]

theorem fits (r : Result) : Fits (shift r) := by
  simp only [Fits,shift,extr]
  omega

private theorem top_bits (x : Int) : x.bmod (2^64)%2^59 = x%2^59 := by
  have div : (2:Int)^59 ∣ ↑((2:Nat)^64) := by decide
  rw [← Int.emod_emod_of_dvd (x.bmod _) div,Int.bmod_emod,Int.emod_emod_of_dvd x div]

theorem joined (r : Result) (hr : Fits r.low) :
    decode r = r.low.w0%2^59 +
      2^59*(unpack (shift r) + 2^256*(r.top.bmod (2^64)/2^59)) := by
  obtain ⟨a,b,c,d⟩ := hr
  simp only [decode,unpack,shift,pair _ _ a,pair _ _ b,pair _ _ c,pair _ _ d]
  rw [← top_bits r.top]
  omega

theorem words (r : Result) (hr : Fits r.low) :
    unpack (shift r) = (decode r/2^59)%2^256 := by
  have lim : 0 ≤ unpack (shift r) ∧ unpack (shift r) < 2^256 := by
    have w := fits r
    unfold Fits at w
    unfold unpack
    omega
  rw [joined r hr,Int.add_mul_ediv_left _ _ (by decide),
    show r.low.w0%2^59/2^59 = 0 by omega,Int.zero_add,
    Int.add_mul_emod_self_left,Int.emod_eq_of_lt lim.1 lim.2]

def extracted (a b x y : Int) :=
  (unpack (shift (raw true false a b x y))).bmod (2^256)

theorem shifted (a b x y : Int) (h : a.natAbs+b.natAbs ≤ 2^59)
    (hx : -2^255 ≤ x ∧ x < 2^255) (hy : -2^255 ≤ y ∧ y < 2^255) :
    extracted a b x y = ((a*x+b*y)/2^59).bmod (2^256) := by
  obtain ⟨lo,_,eq⟩ := InvLinear.raw_eq true false a b x y h hx hy
  change decode _ = a*x+b*y at eq
  rw [extracted,words _ lo,eq,Int.bmod_def,Int.bmod_def]
  simp only [show (↑((2:Nat)^256) : Int) = 2^256 by rfl,Int.emod_emod]

theorem exact_shift (a b x y : Int) (h : a.natAbs+b.natAbs ≤ 2^59)
    (hx : -2^255 ≤ x ∧ x < 2^255) (hy : -2^255 ≤ y ∧ y < 2^255)
    (q : Int) (eq : a*x+b*y = 2^59*q) (hq : -2^255 ≤ q ∧ q < 2^255) :
    extracted a b x y = q := by
  rw [shifted _ _ _ _ h hx hy,Int.ediv_eq_of_eq_mul_right (by decide) eq]
  exact Int.bmod_eq_of_le (by omega) (by omega)

def Checked : Prop :=
  (∀ r : Result, Fits r.low → unpack (shift r) = (decode r/2^59)%2^256) ∧
  (∀ a b x y : Int, Int.natAbs a + Int.natAbs b ≤ 2^59 →
    Range true x → Range true y →
    extracted a b x y = ((a*x+b*y)/2^59).bmod (2^256)) ∧
  (∀ a b x y : Int, Int.natAbs a + Int.natAbs b ≤ 2^59 →
    Range true x → Range true y → ∀ q, a*x+b*y = 2^59*q →
    Range true q → extracted a b x y = q)

theorem checked : Checked := ⟨words,shifted,exact_shift⟩

end Fastpq.Security.InvExtract
