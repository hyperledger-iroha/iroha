import FastpqDeployConsumerEntry

/-! Construct a single disk for the adapter, validator and dyld records.
For every accepted disk, legal slide, resolver and starting memory,
place the three inputs outside both the mapped image and the workspace. -/
namespace Fastpq.Security.DeployConsumer
open DeployMach (fileSize image endVM)
open DeployMachFix (Resolver streams)
open DeployFile (Regions records ordered encode pos overlay exactBytes)
open GuardSave (Bank)
open WideStack (Stack put get)
open NoritoProof (Bytes)
set_option maxRecDepth 32000
set_option maxHeartbeats 1900000

/-- The adapter lies between the last validator routine and the
first constant. The header and twenty routines precede it. -/
def observations : Regions :=
  (records.take 21 ++ (pos image.code entry,encode words) :: records.drop 21) ++ streams

theorem separated : ordered 0 observations = true := by
  rw [DeployFile.increasing_iff,observations,DeployFile.ranges,List.map_append,
    DeployMachFix.extent]
  decide

theorem included {x : Nat × Bytes} (h : x ∈ DeployFile.slices) : x ∈ observations := by
  rcases List.mem_append.mp h with row|row
  · rw [← List.take_append_drop 21 records] at row
    apply List.mem_append_left
    rcases List.mem_append.mp row with first|last
    · exact List.mem_append_left _ first
    · exact List.mem_append_right _ (List.mem_cons_of_mem _ last)
  · exact List.mem_append_right _ row

theorem concrete (other : Stack) :
    ∃ disk, check fileSize disk = true ∧ disk = overlay other observations := by
  refine ⟨overlay other observations,Bool.and_eq_true_iff.mpr ⟨?_,?_⟩,rfl⟩
  · refine Bool.and_eq_true_iff.mpr ⟨beq_iff_eq.mpr rfl,List.all_eq_true.mpr ?_⟩
    rintro ⟨p,b⟩ h
    exact beq_iff_eq.mpr (exactBytes other separated (included h)).2
  · have member : (pos image.code entry,encode words) ∈ observations :=
      List.mem_append_left _ (List.mem_append_right _ (List.mem_cons_self ..))
    exact beq_iff_eq.mpr (exactBytes other separated member).2

variable {disk : Stack} {slide : Nat} {k sig msg : Bytes}

/-- The buffers and stack fit on one side of the entire image. For
a low slide put them above LINKEDIT. For a high slide put them below
the translated page-zero segment. -/
theorem roomAt (slide : Nat) :
    ∃ p : Nat, p%16 = 0 ∧ p+5792 < 2^64 ∧
      (slide+endVM ≤ p ∨ p+5792 ≤ slide) := by
  by_cases low : slide ≤ 0x200000000
  · exact ⟨0x400000000,by decide,by decide,.inl (by
      change slide+0x118d08000 ≤ 0x400000000; omega)⟩
  · exact ⟨0x100000000,by decide,by decide,.inr (by omega)⟩

def adapterRegs (p : Nat) : Bank := fun i =>
  match i with
  | 0 => p.toUInt64
  | 1 => (p+32).toUInt64
  | 2 => (p+96).toUInt64
  | 3 => 32
  | 8 => (p+128).toUInt64
  | _ => 0

def stageAdapter (t : Stack) (p : Nat) (k sig msg : Bytes) :=
  put (put (put t p k) (p+32) sig) (p+96) msg

theorem inputsAt {p : Nat} (t : Stack) (aligned : p%16 = 0)
    (room : p+5792 < 2^64) (gap : slide+endVM ≤ p ∨ p+5792 ≤ slide)
    (key : k.length = 32) (signature : sig.length = 64) (message : msg.length = 32) :
    Args k sig msg (stageAdapter t p k sig msg) (p+4096) slide (adapterRegs p) := by
  have away : slide+0x118d08000 ≤ p ∨ p+5792 ≤ slide := gap
  have exactAddr (n : Nat) (h : n < 2^64) : n.toUInt64.toNat = n := by
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h]
  have r0 : (adapterRegs p 0).toNat = p := exactAddr _ (by omega)
  have r1 : (adapterRegs p 1).toNat = p+32 := exactAddr _ (by omega)
  have r2 : (adapterRegs p 2).toNat = p+96 := exactAddr _ (by omega)
  have r8 : (adapterRegs p 8).toNat = p+128 := exactAddr _ (by omega)
  refine ⟨key,signature,?_,?_,?_,by rw [message];rfl,by rw [r8];omega,by rw [r8];omega,
    by rw [r8];omega,by rw [r8];omega⟩
  · rw [r0,r8]
    refine ⟨by omega,by omega,.inl (by omega),?_⟩
    rw [stageAdapter,AffineFrame.apart _ _ _ _ _ (by omega),
      AffineFrame.apart _ _ _ _ _ (by omega),WideStack.readBack]
  · rw [r1,r8]
    refine ⟨by omega,by omega,.inl (by omega),?_⟩
    rw [stageAdapter,AffineFrame.apart _ _ _ _ _ (by omega),WideStack.readBack]
  · rw [r2,r8]
    exact ⟨by omega,by omega,.inl (by omega),WideStack.readBack ..⟩

theorem loadedAt (ok : check fileSize disk = true) (page : slide%16384 = 0)
    (fits : slide+endVM ≤ 2^64) (key : k.length = 32)
    (signature : sig.length = 64) (message : msg.length = 32)
    (initial : Stack) (resolve : Resolver) :
    ∃ t p, DeployFile.load fileSize disk slide initial resolve = some t ∧
      Image disk (stageAdapter t p k sig msg) (p+4096) slide ∧
      Args k sig msg (stageAdapter t p k sig msg) (p+4096) slide (adapterRegs p) := by
  have base := (Bool.and_eq_true_iff.mp ok).1
  have file := (DeployFile.observed base).2.1
  obtain ⟨t,loaded,text⟩ := DeployFile.mapped file slide initial resolve
  obtain ⟨p,aligned,room,gap⟩ := roomAt slide
  have away : slide+0x118d08000 ≤ p ∨ p+5792 ≤ slide := gap
  have place : Layout (p+4096) slide := by
    refine ⟨⟨page,fits,by omega,by omega,by omega,by omega⟩,by omega,?_⟩
    change slide+0x118d08000 ≤ _ ∨ _ ≤ slide+0x100000000
    omega
  refine ⟨t,p,?_,⟨ok,place,text.afterReturn ?_⟩,inputsAt _ aligned room gap key signature message⟩
  · rw [DeployFile.load,DeployStrictExit.selected base,loaded]
  · intro i lo hi
    simp (disch := omega) only [stageAdapter,WideStack.outside]

theorem prepared (ok : check fileSize disk = true) (page : slide%16384 = 0)
    (fits : slide+endVM ≤ 2^64) (key : k.length = 32)
    (signature : sig.length = 64) (message : msg.length = 32) :
    ∃ m sp r, Image disk m sp slide ∧ Args k sig msg m sp slide r := by
  obtain ⟨t,p,_,img,args⟩ := loadedAt ok page fits key signature message (fun _ => 0) (fun _ _ => 0)
  exact ⟨_,_,_,img,args⟩

#print axioms separated
#print axioms included
#print axioms concrete
#print axioms roomAt
#print axioms inputsAt
#print axioms loadedAt
#print axioms prepared
end Fastpq.Security.DeployConsumer
