import FastpqDeployBindCode

/-! The stubs lie past the end of the compiler's code section. Check
execution against the RX segment, and read the two unslid pointers
from the file-backed part of DATA before any relocation. -/
namespace Fastpq.Security.DeployBind
open DeployMach (image endVM fileSize)
open DeployFile (Text place fetch instructions encode slice extraction decode)
open WideStack (Stack get)
open DecoderRefinement (writeLE little)
set_option maxRecDepth 24000
set_option maxHeartbeats 1200000

variable {disk m : Stack} {slide : Nat}

private theorem read {p : Nat} {b : NoritoProof.Bytes}
    (ok : check fileSize disk = true) (mem : (p,b) ∈ extra) : get disk p b.length = b :=
  eq_of_beq (List.all_eq_true.mp (Bool.and_eq_true_iff.mp ok).2 _ mem)

private theorem wordsAt (ok : check fileSize disk = true) (text : Text disk slide m)
    {p : Nat} {ws : List Nat} (mem : code p ws ∈ extra)
    (lo : image.text.vm ≤ p) (hi : p+4*ws.length ≤ image.text.vm+image.text.size) :
    get m (slide+p) (encode ws).length = encode ws := by
  refine Eq.trans ?_ (read ok mem)
  apply List.map_congr_left
  intro i h
  have bound := List.mem_range.mp h
  rw [DeployFile.width] at bound
  refine (text (slide+p+i) (by omega) (by omega)).trans ?_
  exact congrArg disk (by omega)

private theorem executable (ok : check fileSize disk = true) (text : Text disk slide m)
    (page : slide%16384 = 0) (fits : slide+endVM ≤ 2^64) {p : Nat} {ws : List Nat}
    (mem : code p ws ∈ extra) (lo : image.text.vm ≤ p)
    (hi : p+4*ws.length ≤ image.text.vm+image.text.size)
    (al : p%4 = 0) (all : ws.all (fun w => decide (w < 2^32)) = true) (n : Nat)
    (count : n ≤ ws.length) : instructions m slide (slide+p) n = some (ws.take n) := by
  apply DeployFile.sequence _ _ count
  intro i h
  have top : image.text.vm+image.text.size ≤ endVM := by decide
  have width := of_decide_eq_true (List.all_eq_true.mp all _ (List.getElem_mem h))
  rw [fetch,DeployStrictExit.selected ⟨rfl,by omega,by omega,by omega,by omega⟩,
    slice (wordsAt ok text mem lo hi) _ _ (by rw [DeployFile.width];omega),
    extraction ws i h,decode _ width]

private theorem skip {c : Prop} [Decidable c] (hc : ¬c) {α : Type} {x y : α} :
    (if c then x else y) = y := by simp [hc]

private theorem dataAt (ok : check fileSize disk = true) (other : Stack) (slide : Nat)
    {p v : Nat} (mem : pointer p v ∈ extra)
    (lo : image.data.vm ≤ p) (hi : p+8 ≤ image.data.vm+image.data.size) :
    get (place disk slide image other) (slide+p) 8 = writeLE 8 v := by
  refine Eq.trans ?_ (read ok mem)
  apply List.map_congr_left
  intro j h
  have bound := List.mem_range.mp h
  have gap : image.data.vm+image.data.size ≤ image.linkEdit.vm := by decide
  have span : image.data.size ≤ image.data.span := by decide
  rw [place,DeployFile.segment,skip (by omega),DeployFile.segment,
    DeployStrictExit.selected ⟨by omega,by omega⟩]
  dsimp only
  rw [DeployStrictExit.selected (by omega)]
  exact congrArg disk (by omega)

theorem data (ok : check fileSize disk = true) (other : Stack) (slide : Nat) :
    get (place disk slide image other) (slide+0x117e8c288) 8 = writeLE 8 0x11209e860 ∧
    get (place disk slide image other) (slide+0x117e8c4f0) 8 = writeLE 8 0x11209ebfc :=
  ⟨dataAt ok other slide (by decide) (by decide) (by decide),
   dataAt ok other slide (by decide) (by decide) (by decide)⟩

structure Fetched (m : Stack) (s : Nat) : Prop where
  z₀ : instructions m s (s+DeployHash.zero) 1 = some [0x15f03a5f]
  z₁ : instructions m s (s+0x10f8209b8) 1 = some [0x14a1f462]
  c₀ : instructions m s (s+DeployHash.copy) 1 = some [0x15f03a68]
  c₁ : instructions m s (s+0x10f820a4c) 1 = some [0x14a1f524]
  z₂ : instructions m s (s+0x11209db40) 3 = some zeroStub
  c₂ : instructions m s (s+0x11209dedc) 3 = some copyStub
  z₃ : instructions m s (s+0x11209e860) 2 = some [0x18000050,0x17ffff06]
  c₃ : instructions m s (s+0x11209ebfc) 2 = some [0x18000050,0x17fffe1f]
  z₄ : little (get m (s+0x11209e860+8) 4) = 0x83e
  c₄ : little (get m (s+0x11209ebfc+8) 4) = 0xddc
  shared : instructions m s (s+0x11209e47c) 6 = some common

theorem fetched (ok : check fileSize disk = true) (text : Text disk slide m)
    (page : slide%16384 = 0) (fits : slide+endVM ≤ 2^64) : Fetched m slide := by
  have run := @executable disk m slide ok text page fits
  constructor
  · exact @run _ [0x15f03a5f] (by decide) (by decide) (by decide) rfl rfl 1 (by decide)
  · exact @run _ [0x14a1f462] (by decide) (by decide) (by decide) rfl rfl 1 (by decide)
  · exact @run _ [0x15f03a68] (by decide) (by decide) (by decide) rfl rfl 1 (by decide)
  · exact @run _ [0x14a1f524] (by decide) (by decide) (by decide) rfl rfl 1 (by decide)
  · exact @run _ zeroStub (by decide) (by decide) (by decide) rfl rfl 3 (by decide)
  · exact @run _ copyStub (by decide) (by decide) (by decide) rfl rfl 3 (by decide)
  · exact @run _ zeroHelper (by decide) (by decide) (by decide) rfl rfl 2 (by decide)
  · exact @run _ copyHelper (by decide) (by decide) (by decide) rfl rfl 2 (by decide)
  · rw [slice (wordsAt ok text (p:=0x11209e860) (ws:=zeroHelper) (by decide) (by decide)
      (by decide)) _ _ (by decide)]
    rfl
  · rw [slice (wordsAt ok text (p:=0x11209ebfc) (ws:=copyHelper) (by decide) (by decide)
      (by decide)) _ _ (by decide)]
    rfl
  · exact @run _ common (by decide) (by decide) (by decide) rfl rfl 6 (by decide)

#print axioms data
#print axioms fetched
end Fastpq.Security.DeployBind
