import FastpqWideMachine

/-! Relate the 64-byte affine operand in Graviola's call frame to the
extended point used by the signing equation. The fourth coordinate is
reconstructed, never read from the caller. -/
namespace Fastpq.Security.AffineArgs
open NoritoProof (Bytes)
open SignatureInput
open DecoderRefinement (little writeLE)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000

theorem bounded {z x : Nat} (h : root z = some x) : x < prime := by
  unfold root at h
  dsimp only at h
  split at h
  · obtain rfl := Option.some.inj h
    exact Nat.mod_lt _ (by decide)
  · split at h
    · obtain rfl := Option.some.inj h
      exact Nat.mod_lt _ (by decide)
    · contradiction

private theorem shape (pass : Bool) (z y sign : Nat) (p : Point) (hy : y < prime)
    (ok : (do
      guard pass
      let x ← root z
      return affine (if x%2 = sign then x else neg x) y) = some p) :
    p.x < prime ∧ p.y < prime ∧ p = affine p.x p.y := by
  cases pass with
  | false => contradiction
  | true =>
    change (root z).bind (fun x => some (affine (if x%2 = sign then x else neg x) y)) = some p at ok
    cases result : root z with
    | none => rw [result] at ok; contradiction
    | some x =>
      rw [result,Option.bind_some] at ok
      obtain rfl := Option.some.inj ok
      refine ⟨?_,hy,rfl⟩
      change (if x%2 = sign then x else neg x) < prime
      split
      · exact bounded result
      · exact Nat.mod_lt _ (by decide)

theorem decoded {key : Bytes} {p : Point} (ok : decodePoint key = some p) :
    p.x < prime ∧ p.y < prime ∧ p = affine p.x p.y := by
  let yy := square (yPart key)
  exact shape (canonicalBytes key && member (yPart key))
    (mul (sub yy 1) (invert ((mul d yy+1)%prime))) (yPart key) (signBit key) p (strict ok).2.1 ok

theorem fourth (x y : Nat) (hx : x < prime) : mul (neg x) y = neg (mul x y) := by
  rw [← mul_minus_one _ hx,← mul_minus_one (mul x y) (Nat.mod_lt _ (by decide))]
  unfold mul
  rw [Nat.mod_mul_mod,Nat.mod_mul_mod,Nat.mul_right_comm]

theorem point {key : Bytes} {p : Point} (ok : decodePoint key = some p) :
    affine (neg p.x) p.y = opposite p := by
  obtain ⟨small,_,eq⟩ := decoded ok
  conv => rhs; rw [eq]
  exact congrArg (fun t => Point.mk (neg p.x) p.y 1 t) (fourth _ _ small)

theorem read (n : Nat) (h : n < prime) : little (writeLE 32 n) = n :=
  CompactFields.little_write _ _ (Nat.lt_trans h (by decide))

/-- The output of the two STP instructions, serialized as four little-endian
words, agrees with the representation copied by the next paired load. -/
def pairBytes (r : WideCode.Quad) : Bytes :=
  writeLE 8 r.1 ++ writeLE 8 r.2.1 ++ writeLE 8 r.2.2.1 ++ writeLE 8 r.2.2.2

theorem memory {r : WideCode.Quad} {n : Nat} (rep : WideMachine.Represents r n) :
    pairBytes r = writeLE 32 (n%order) := by
  obtain ⟨ha,hb,hc,hd,eq⟩ := rep
  have back := (CompactFields.write_little (pairBytes r)).1
  have value : little (pairBytes r) = n%order := by
    rw [pairBytes,List.append_assoc,List.append_assoc]
    rw [little_append,little_append,little_append]
    simp only [CompactFields.width,CompactFields.little_write 8 _ ha,
      CompactFields.little_write 8 _ hb,CompactFields.little_write 8 _ hc,
      CompactFields.little_write 8 _ hd]
    exact eq
  rw [value,show (pairBytes r).length = 32 from by simp [pairBytes,CompactFields.width]] at back
  exact back.symm

end Fastpq.Security.AffineArgs
