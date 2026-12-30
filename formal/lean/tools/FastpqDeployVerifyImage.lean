import FastpqDeployReloc
import FastpqDeployConsumerResume

/-! Read both functions and their four literal ranges from the same
Mach-O file as the adapter. No choice of load address changes a byte
in these ranges. The original SHA-512 IV is split between two pages. -/
namespace Fastpq.Security.DeployVerify
open DeployMach (image fileSize)
open DeployReloc (entry updateEntry body update normalize bodyFixes updateFixes)
open DeployFile (within pos encode instructions fetch)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 36000
set_option maxHeartbeats 2500000

def iv := ChallengeLink.ivBytes.map Nat.toUInt8
def literals : DeployFile.Regions :=
  [(0x11362dea0,iv.drop 16),(0x113695be0,iv.take 16),
    (0x113695c00,ScalarLink.constantBytes.map Nat.toUInt8),
    (0x113695c30,GroupText.constants.flatMap (DecoderRefinement.writeLE 8))]

def present (m : Stack) (slide : Nat) :=
  literals.all fun (p,b) => get m (slide+p) b.length == b

def contents (disk : Stack) (p : Nat) (ws : List Nat) :=
  get disk (pos image.code p) (encode ws).length == encode ws

def check (n : Nat) (disk : Stack) :=
  DeployConsumer.check n disk && contents disk entry body && contents disk updateEntry update &&
    literals.all fun (p,b) => get disk (pos image.constants p) b.length == b

theorem ranges : literals.all (fun r => decide (within image.constants r.1 r.2.length)) = true ∧
    (literals.map (·.2.length)).sum = 864 := by decide +kernel

variable {disk m : Stack} {sp slide : Nat}

theorem readData (h : DeployConsumer.Image disk m sp slide) (ok : check fileSize disk = true) :
    present m slide = true ∧ (literals.map (·.2.length)).sum = 864 := by
  refine ⟨List.all_eq_true.mpr ?_,ranges.2⟩
  rintro ⟨p,bs⟩ mem
  have cap := of_decide_eq_true (List.all_eq_true.mp ranges.1 _ mem)
  have read := eq_of_beq (List.all_eq_true.mp (Bool.and_eq_true_iff.mp ok).2 _ mem)
  exact beq_iff_eq.mpr (h.text.region (.inr rfl) cap read)

theorem readCode (h : DeployConsumer.Image disk m sp slide) {ws : List Nat} {p : Nat}
    (cap : within image.code p (4*ws.length)) (align : p%4 = 0)
    (width : ∀ w ∈ ws, w < 2^32) (ok : contents disk p ws = true) :
    instructions m slide (slide+p) ws.length = some ws := by
  have eq := h.text.region (.inl rfl) (p:=p) (b:=encode ws)
    (by rw [DeployFile.width];exact cap) (eq_of_beq ok)
  refine (DeployFile.sequence (xs:=ws) ?_ _ (Nat.le_refl _)).trans (by rw [List.take_length])
  intro i hi
  have page := h.layout.page
  have lim : slide+DeployMach.endVM ≤ 2^64 := h.layout.fits
  have low : image.text.vm ≤ image.code.vm := by decide
  have top : image.code.vm+image.code.size ≤ image.text.vm+image.text.size := by decide
  have upper : image.text.vm+image.text.size ≤ DeployMach.endVM := by decide
  unfold within at cap
  rw [fetch,DeployStrictExit.selected ⟨rfl,by omega,by omega,by omega,by omega⟩,
    DeployFile.slice eq _ _ (by rw [DeployFile.width];omega),DeployFile.extraction ws i hi,
    DeployFile.decode _ (width _ (List.getElem_mem hi))]

/-- Compare instruction streams after fetching at slid, executable PCs.
Check the exact deployed words before reversing their relocations. -/
def recover (m : Stack) (slide pc : Nat) : Option (List Nat × List Nat) := do
  let text ← instructions m slide pc 5822
  let helper ← instructions m slide (slide+updateEntry) 93
  guard (text == body && helper == update && present m slide)
  return (normalize text bodyFixes,normalize helper updateFixes)

theorem recovered (h : DeployConsumer.Image disk m sp slide) (ok : check fileSize disk = true) :
    recover m slide (slide+entry) = some (GroupLink.body,ContextUpdate.text) ∧
    DeployReloc.Resolved slide ∧ (literals.map (·.2.length)).sum = 864 := by
  obtain ⟨lit,count⟩ := readData h ok
  obtain ⟨a,b⟩ := Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp ok).1
  have t := readCode h (by rw [DeployReloc.sizes.1];decide) (by decide)
    DeployReloc.widths.1 (Bool.and_eq_true_iff.mp a).2
  have u := readCode h (by rw [DeployReloc.sizes.2];decide) (by decide) DeployReloc.widths.2 b
  rw [DeployReloc.sizes.1] at t
  rw [DeployReloc.sizes.2] at u
  refine ⟨?_,DeployReloc.resolved h.layout.page,count⟩
  simp only [recover,t,u,bind,Option.bind_some,beq_self_eq_true,lit,Bool.and_true,
    DeployReloc.restored.1,DeployReloc.restored.2]
  rfl

#print axioms ranges
#print axioms readData
#print axioms readCode
#print axioms recovered
end Fastpq.Security.DeployVerify
