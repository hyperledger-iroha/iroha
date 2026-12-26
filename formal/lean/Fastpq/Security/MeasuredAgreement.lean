import Fastpq.Security.Curve
import Fastpq.Security.Agreement
import Fastpq.Security.PrivacyCRT

/-! Use the uniform exceptional set for polynomial curves to prove the
specified-set statement on the four large domains. The two small cases
are proved separately by interpolation. The bound here is tighter than
the threshold used in Appendix C.2. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Agreement
open Lean.Grind Sumeragi.Availability.Interpolation
noncomputable section
open scoped Classical
variable {K : Type}

private theorem lower {n b : Nat}
    (big : (n,b) ∈ [(8388608,131072),(524288,8192),(32768,512),(4096,64)]) :
    Profile n b ∧ (((16384*n)^2 : Nat):Rat) ≤ paperSquare n (b-1) 3 := by
  simp only [List.mem_cons,List.not_mem_nil,or_false,Prod.mk.injEq] at big
  rcases big with ⟨rfl,rfl⟩ | ⟨rfl,rfl⟩ | ⟨rfl,rfl⟩ | ⟨rfl,rfl⟩ <;> unfold Profile <;> decide +kernel

private theorem large {n b r t : Nat}
    (lo : (((16384*n)^2 : Nat):Rat) ≤ paperSquare n (b-1) 3)
    (h : ((r^2 : Nat):Rat) * paperSquare n (b-1) 3 < ((t^2 : Nat):Rat)) :
    r * (16384*n) < t := by
  have h' := Std.lt_of_le_of_lt (Rat.mul_le_mul_of_nonneg_left lo
    (Rat.natCast_le_natCast.mpr (Nat.zero_le (r^2)))) h
  rw [← Rat.natCast_mul,← Nat.mul_pow] at h'
  apply Nat.lt_of_not_ge
  intro le
  exact Nat.not_le_of_gt (Rat.natCast_lt_natCast.mp h') (Nat.pow_le_pow_left le _)

variable [Field K]

/-- No condition on the query distribution is required here. The exception
set is chosen before the scalar and works simultaneously for all choices
of the polynomial and all subsets of its agreement set. -/
theorem correlated (curve : Curve.Exact (evaluate (F := K))) (coins : List K) :
    Correlated coins := by
  intro D T b words A big nd nt _ rows trigger
  obtain ⟨profile,lo⟩ := lower big
  have many := large (b := b) lo trigger
  obtain ⟨⟨pos,_,low,high,_,_,_,_,lim,_⟩,_⟩ := profile_bounds profile
  cases words with
  | nil =>
    obtain ⟨t,ht⟩ := List.exists_mem_of_length_pos (show 0 < T.length by omega)
    exact ⟨t,ht,[],rfl,by simp,fun _ _ => rfl⟩
  | cons a ws =>
    obtain ⟨ex,small,exactAt⟩ := curve D b (a::ws) ws.length nd rfl pos low high (by omega)
    have outside : ∃ z ∈ T, z ∉ ex := by
      apply Classical.byContradiction
      intro no
      have le := countInjection (ys := ex) nt id (fun _ _ _ _ h => h)
        (fun x h => Classical.byContradiction fun hx => no ⟨x,h,hx⟩)
      exact Nat.not_le_of_gt many (Nat.le_trans le small)
    obtain ⟨z,hz,notEx⟩ := outside
    obtain ⟨sub,unique,dense,g,⟨cs,deg,eq⟩,agrees⟩ := rows z hz
    exact ⟨z,hz,exactAt z notEx cs (A z) deg unique sub dense
      (fun x hx => (agrees x hx).trans (eq x).symm)⟩

theorem measured {coins : List K} (distinct : coins.Nodup)
    (curve : Curve.Exact (evaluate (F := K))) : WeightedAgreement coins :=
  weighted distinct (correlated curve coins)

end
end Fastpq.Security.Agreement
