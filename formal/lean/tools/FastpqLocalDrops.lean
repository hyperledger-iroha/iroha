import FastpqLocalRecords

/-! Derive the native classification of the five verify_bound calls
from initialized words. Each unmap preserves all remaining reads. -/
namespace Fastpq.Security.LocalDrops
open LocalRecords
open ReportDrop (word layout classify recipes unmap)
open BodyArguments (boundSP decodedSP closureSP entrySP)
open ReturnBytes (Memory)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

variable {x : Blocks} {n : Nat} {m : Memory}

theorem positive {p b a} (r : resident p b a) : 0 < p :=
  Nat.lt_of_lt_of_le (by decide : 0 < entrySP) r.1

theorem pairs (fit : Fits x n) (hdr : Holds x n m) :
    classify m 0x7ac6c (boundSP+0x1bc8) = some (.free x.pairs (301*64) 8) := by
  have ptr : word m (boundSP+0x1bc8+8) = some x.pairs := hdr.1 0x1bd0 _ rfl
  have len : word m (boundSP+0x1bc8+16) = some 301 := hdr.1 0x1bd8 _ rfl
  simp only [classify,recipes.1,ptr,len,hdr.1 0x1bc8 301 rfl,bind,Option.bind_some]
  exact (ReportDrop.free_iff ..).mpr ⟨⟨positive fit.pairs,by decide,by decide,
    fit.pairs.2.1,Nat.le_refl _,by decide,fit.pairs.2.2⟩,by decide,rfl,rfl,rfl⟩

theorem selectors (fit : Fits x n) (hdr : Holds x n m) :
    classify m 0x7a8c0 (boundSP+0x1a10) = some (.free x.selectors (512*8) 8) := by
  have len : word m (boundSP+0x1a10+8) = some 512 := hdr.1 0x1a18 _ rfl
  simp only [classify,recipes.2.1,len,hdr.1 0x1a10 x.selectors rfl,bind,Option.bind_some]
  exact (ReportDrop.free_iff ..).mpr ⟨⟨positive fit.selectors,by decide,by decide,
    fit.selectors.2.1,Nat.le_refl _,by decide,fit.selectors.2.2⟩,by decide,rfl,rfl,rfl⟩

theorem queries (fit : Fits x n) (hdr : Holds x n m) :
    classify m 0x3b9af0 (boundSP+0x16d0) = some (.free x.queries (77*4) 4) := by
  have ptr : word m (boundSP+0x16d0+8) = some x.queries := hdr.1 0x16d8 _ rfl
  have len : word m (boundSP+0x16d0+16) = some 77 := hdr.1 0x16e0 _ rfl
  simp only [classify,recipes.2.2.1,ptr,len,hdr.1 0x16d0 77 rfl,bind,Option.bind_some]
  exact (ReportDrop.free_iff ..).mpr ⟨⟨positive fit.queries,by decide,by decide,
    fit.queries.2.1,Nat.le_refl _,by decide,fit.queries.2.2⟩,by decide,rfl,rfl,rfl⟩

theorem alphas (fit : Fits x n) (hdr : Holds x n m) :
    classify m 0x73408 (boundSP+0x7e0) = some (.free x.alphas (923*32) 8) := by
  have ptr : word m (boundSP+0x7e0+8) = some x.alphas := hdr.1 0x7e8 _ rfl
  have len : word m (boundSP+0x7e0+16) = some 923 := hdr.1 0x7f0 _ rfl
  simp only [classify,recipes.2.2.2.1,ptr,len,hdr.1 0x7e0 923 rfl,bind,Option.bind_some]
  exact (ReportDrop.free_iff ..).mpr ⟨⟨positive fit.alphas,by decide,by decide,
    fit.alphas.2.1,Nat.le_refl _,by decide,fit.alphas.2.2⟩,by decide,rfl,rfl,rfl⟩

theorem phase_clear : ReportDrop.dropTape phase = false := by decide +kernel

theorem separated (fit : Fits x n) : ReturnBytes.Apart (boundSP+0x360) 80 x.arc 8 :=
  .inl (Nat.le_trans (by decide : boundSP+0x360+80 ≤ entrySP) fit.arc.1)

theorem transcript (fit : Fits x n) (hdr : Holds x n m) :
    classify m 0x7a67c (boundSP+0x360) = some (.release x.arc 2) := by
  have ptr : word m (boundSP+0x360+40) = some x.arc := hdr.1 0x388 _ rfl
  have counter : word m x.arc = some 2 := hdr.2 0 _ rfl
  have lim := fit.arc.2.2
  have ok : 2 ≤ 2 ∧ 2 < 2^64 ∧ 0 < x.arc ∧ x.arc%8 = 0 ∧ x.arc+8 ≤ 2^64 ∧
      boundSP+0x360+80 ≤ 2^64 ∧ ReturnBytes.Apart (boundSP+0x360) 80 x.arc 8 :=
    ⟨Nat.le_refl _,by decide,positive fit.arc,fit.arc.2.1,by omega,by decide,separated fit⟩
  simp only [classify,recipes.2.2.2.2,ptr,counter,hdr.1 0x360 phase rfl,bind,
    Option.bind_some,phase_clear,decide_eq_true ok]
  rfl

theorem preserved (hdr : Holds x n m) {p b : Nat} (above : entrySP ≤ p)
    (sep : ReturnBytes.Apart p b x.arc 448) : Holds x n (unmap m p b) := by
  apply holds_of_same hdr
  intro i area
  have low : boundSP+8600 ≤ entrySP := by decide
  have high : closureSP ≤ entrySP := by decide
  unfold Area at area
  unfold ReturnBytes.Apart at sep
  simp only [unmap,show ¬(p ≤ i ∧ i < p+b) by omega,↓reduceIte]

end Fastpq.Security.LocalDrops
