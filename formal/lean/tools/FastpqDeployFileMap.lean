import FastpqDeployFileFetch
import FastpqDeployMachFraming
import FastpqDeployMachFix

/-! Build the mapping selected by the command prefix. VM reads from the
file-backed part use the segment offset. A zero-fill tail and later
pointer stores are separate operations. The reserved page-zero range
has no read permission and supplies no instruction or literal. -/
namespace Fastpq.Security.DeployFile
open DeployMach (image header Segment Image Section parse)
open DeployMachFix (fixed Resolver)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 24000
set_option maxHeartbeats 650000

def segment (disk : Stack) (slide : Nat) (s : Segment) (m : Stack) : Stack := fun a =>
  if slide+s.vm ≤ a ∧ a < slide+s.vm+s.span then
    let i := a-(slide+s.vm)
    if i < s.size then disk (s.off+i) else 0
  else m a

def place (disk : Stack) (slide : Nat) (i : Image) (m : Stack) :=
  segment disk slide i.linkEdit
    (segment disk slide i.data
      (segment disk slide i.dataConst (segment disk slide i.text m)))

def prefixBytes (disk : Stack) := get disk 0 header.length

def launch (disk : Stack) (slide : Nat) (m : Stack) (resolve : Resolver) :=
  (parse (prefixBytes disk)).map fun i => fixed slide (place disk slide i m) resolve

def Text (disk : Stack) (slide : Nat) (t : Stack) : Prop :=
  ∀ a, slide+image.text.vm ≤ a → a < slide+(image.text.vm+image.text.size) →
    t a = disk (image.text.off+(a-(slide+image.text.vm)))

variable {disk t u : Stack} {slide p : Nat} {b : Bytes}

theorem prefix_eq (h : matchesFile disk = true) : prefixBytes disk = header :=
  retained h (List.mem_cons_self ..)

theorem opened (h : matchesFile disk = true) :
    parse (prefixBytes disk) = some image ∧
    DeployMach.Framed ((prefixBytes disk).drop 32) image.count := by
  rw [prefix_eq h]
  exact ⟨DeployMach.parsed,DeployMach.framed⟩

private theorem takeIf {c : Prop} [Decidable c] (hc : c) {α : Type} {x y : α} :
    (if c then x else y) = x := by simp [hc]

private theorem skipIf {c : Prop} [Decidable c] (hc : ¬c) {α : Type} {x y : α} :
    (if c then x else y) = y := by simp [hc]

theorem segmentMap (disk : Stack) (slide : Nat) (m : Stack) :
    Text disk slide (place disk slide image m) := by
  obtain ⟨_,bc,cd,de,_⟩ := DeployMach.ordered
  have full : image.text.span = image.text.size := rfl
  intro a lo hi
  rw [place,segment,skipIf (by omega),segment,skipIf (by omega),segment,
    skipIf (by omega),segment,takeIf ⟨lo,by omega⟩]
  exact takeIf (by omega)

theorem mapped (h : matchesFile disk = true) (slide : Nat) (m : Stack) (resolve : Resolver) :
    ∃ t, launch disk slide m resolve = some t ∧ Text disk slide t := by
  refine ⟨fixed slide (place disk slide image m) resolve,?_,fun a lo hi => ?_⟩
  · exact congrArg (Option.map fun i => fixed slide (place disk slide i m) resolve) (opened h).1
  · exact (DeployMachFix.text slide (place disk slide image m) resolve a hi).trans
      (segmentMap disk slide m a lo hi)

theorem Text.afterReturn (t₀ : Text disk slide t)
    (eq : ∀ i, slide+0x100000000 ≤ i → i < slide+0x118d08000 → u i = t i) :
    Text disk slide u := by
  intro i lo hi
  have bound : image.text.vm+image.text.size ≤ 0x118d08000 := by decide
  exact (eq i lo (by omega)).trans (t₀ i lo hi)

theorem Text.region (t₀ : Text disk slide t) {s : Section}
    (sec : s = image.code ∨ s = image.constants) (w : within s p b.length)
    (r : get disk (pos s p) b.length = b) :
    get t (slide+p) b.length = b := by
  have bounds : image.text.vm ≤ s.vm ∧ s.vm+s.size ≤ image.text.vm+image.text.size ∧
      s.off+image.text.vm = image.text.off+s.vm := by
    rcases sec with rfl | rfl <;> decide
  unfold within at w
  refine Eq.trans ?_ r
  apply List.map_congr_left
  intro j hj
  have := List.mem_range.mp hj
  refine (t₀ (slide+p+j) (by omega) (by omega)).trans ?_
  apply congrArg disk
  unfold pos
  omega

theorem Text.code (t₀ : Text disk slide t) (h : matchesFile disk = true) : Code t slide := by
  intro p ws hw
  apply t₀.region (s:=image.code) (.inl rfl)
  · rw [width];exact (codeFacts hw).1
  · exact retained h (List.mem_cons_of_mem _ (List.mem_append_left _
      (List.mem_map.mpr ⟨(p,ws),hw,rfl⟩)))

theorem Text.literal (t₀ : Text disk slide t) (h : matchesFile disk = true)
    (hc : (p,b) ∈ constants) : get t (slide+p) b.length = b :=
  t₀.region (.inr rfl) (literalFacts hc) (retained h (List.mem_cons_of_mem _
    (List.mem_append_right _ (List.mem_map.mpr ⟨(p,b),hc,rfl⟩))))

#print axioms prefix_eq
#print axioms opened
#print axioms segmentMap
#print axioms mapped
#print axioms Text.afterReturn
#print axioms Text.region
#print axioms Text.code
#print axioms Text.literal
end Fastpq.Security.DeployFile
