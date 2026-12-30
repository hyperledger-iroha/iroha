import FastpqDeployConsumerWords
import FastpqDeployPhysicalLinked

/-! Extend the existing Mach-O observations by the whole fixed-width
adapter. The slide may put the image at either end of the address
space. Keep the 480-byte outer frame above the validator workspace. -/
namespace Fastpq.Security.DeployConsumer
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployFile (fetch instructions)
open DeployDalekCaller (Volatile)
open DeployStrictExit (selected)
open DeployPhysical (otherwise)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000
variable {m t disk : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig msg : Bytes}

open DeployMach (image endVM)
open DeployFile (Text encode within pos)

def check (size : Nat) (disk : Stack) :=
  DeployFile.check size disk &&
    get disk (pos image.code entry) (encode words).length == encode words

structure Layout (sp slide : Nat) : Prop extends toValidator : DeployMapped.Placement sp slide where
  room : sp+1696 < 2^64
  separate : slide+endVM ≤ sp-1360 ∨ sp+1696 ≤ slide+image.text.vm

structure Image (disk m : Stack) (sp slide : Nat) : Prop where
  accepted : check DeployMach.fileSize disk = true
  layout : Layout sp slide
  text : Text disk slide m

theorem facts : words.length = 589 ∧ within image.code entry (4*589) ∧
    (∀ w ∈ words, w < 2^32) := by
  refine ⟨rfl,by decide,?_⟩
  exact List.all_eq_true.mp (show words.all (fun w => decide (w < 2^32)) = true by decide)
    |> fun ok w h => of_decide_eq_true (ok w h)

theorem Image.base (h : Image disk m sp slide) : DeployPhysical.Image disk sp slide m := by
  have good := (DeployFile.observed (Bool.and_eq_true_iff.mp h.accepted).1).2.1
  exact ⟨good,h.layout.toValidator,h.text.ready good h.layout.toValidator⟩

theorem Image.wordsAt (h : Image disk m sp slide) :
    get m (slide+entry) (encode words).length = encode words :=
  h.text.region (.inl rfl) (by rw [DeployFile.width,facts.1];exact facts.2.1)
    (eq_of_beq (Bool.and_eq_true_iff.mp h.accepted).2)

theorem Image.word (h : Image disk m sp slide) (i : Nat) (hi : i < 589) :
    fetch m slide (pc slide i) = some words[i]! := by
  have cap : i < words.length := by rw [facts.1];exact hi
  have fit : slide+0x118d08000 ≤ 2^64 := h.layout.fits
  have auth : image.text.initProt = 5 ∧ pc slide i % 4 = 0 ∧
      slide+image.text.vm ≤ pc slide i ∧ pc slide i+4 ≤ slide+image.text.vm+image.text.size ∧
      pc slide i+4 ≤ 2^64 := by
    have := h.layout.page
    change 5 = 5 ∧ _ ∧ slide+0x100000000 ≤ _ ∧ _ ≤ slide+0x100000000+0x17980000 ∧ _
    unfold pc entry
    omega
  rw [fetch,selected auth,getElem!_pos words i cap]
  unfold pc
  rw [DeployFile.slice h.wordsAt _ _ (by rw [DeployFile.width];omega),
      DeployFile.extraction words i cap,DeployFile.decode _ (facts.2.2 _ (List.getElem_mem cap))]

theorem Image.block (h : Image disk m sp slide) (i n : Nat) (endp : i+n ≤ 589) :
    instructions m slide (pc slide i) n = some ((words.drop i).take n) := by
  apply DeployFile.sequence _ n (by rw [List.length_drop,facts.1];omega)
  intro j hj
  have cap : i+j < words.length := by rw [List.length_drop] at hj;omega
  rw [List.getElem_drop,show pc slide i + 4*j = pc slide (i+j) by unfold pc;omega,
    h.word _ (by rw [facts.1] at cap;exact cap),getElem!_pos words _ cap]

def Outside (sp : Nat) (m t : Stack) : Prop :=
  ∀ i, i < sp-1360 ∨ sp+1696 ≤ i → t i = m i

theorem Image.kept (h : Image disk m sp slide) (same : Outside sp m t) :
    Image disk t sp slide := by
  refine ⟨h.accepted,h.layout,h.text.afterReturn ?_⟩
  intro i lo hi
  have gap : slide+0x118d08000 ≤ sp-1360 ∨ sp+1696 ≤ slide+0x100000000 :=
    h.layout.separate
  exact same _ (by omega)

#print axioms facts
#print axioms Image.base
#print axioms Image.wordsAt
#print axioms Image.word
#print axioms Image.block
#print axioms Image.kept
end Fastpq.Security.DeployConsumer
