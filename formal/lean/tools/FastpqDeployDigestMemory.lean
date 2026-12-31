import FastpqDeployDigestBlocks

/-! Prove both return records and isolate the writes from every
saved word, the original key and signature, and the mapped image. -/
namespace Fastpq.Security.DeployFlow.Digest
open WideStack (Stack get put)
open GuardSave (CPU)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployConsumer (Image)
set_option maxHeartbeats 1100000
set_option maxRecDepth 22000

def record (a : CPU) :=
  inner a.mem (a.sp+208) (a.sp+223) (a.sp+560) 255

def finished (a : CPU) := relay (record a) (a.sp+560) (a.sp+944)

def Unchanged (a : CPU) (m : Stack) : Prop :=
  ∀ i, (i < a.sp+560 ∨ a.sp+593 ≤ i) → (i < a.sp+944 ∨ a.sp+977 ≤ i) → m i = a.mem i

variable {s cache : Nat} {disk m : Stack} {a : CPU}
  {kp sigp tx dst : UInt64} {k sig : Bytes} {h : Hash}

theorem recorded (a : CPU) : Unchanged a (record a) :=
  fun i f _ => inner_out i f

theorem done (a : CPU) : Unchanged a (finished a) :=
  fun i f g => (relay_out i g).trans (recorded a i f g)

theorem Unchanged.range (eq : Unchanged a m) {p n : Nat}
    (f : p+n ≤ a.sp+560 ∨ a.sp+593 ≤ p) (g : p+n ≤ a.sp+944 ∨ a.sp+977 ≤ p) :
    get m p n = get a.mem p n := by
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  exact eq _ (by omega) (by omega)

theorem Unchanged.saved (eq : Unchanged a m) {p : Nat}
    (f : p+8 ≤ a.sp+560 ∨ a.sp+593 ≤ p) (g : p+8 ≤ a.sp+944) :
    load m p = load a.mem p := by
  unfold load
  rw [eq.range f (Or.inl g)]

theorem Unchanged.text (eq : Unchanged a m) (x : Input disk s cache a kp sigp tx dst k sig h)
    (i : Nat) (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) : m i = a.mem i := by
  have := x.away
  exact eq i (by omega) (by omega)

theorem Unchanged.image (eq : Unchanged a m) (x : Input disk s cache a kp sigp tx dst k sig h) :
    Image disk m (a.sp+784-528-1216) s :=
  ⟨x.image.accepted,x.image.layout,x.image.text.afterReturn (eq.text x)⟩

theorem buffered (a : CPU) (b : CPU) (mem : b.mem = record a) (ptr : (b.reg 19).toNat = a.sp+944) :
    Unchanged a (staged b).mem := by
  intro i f g
  simp (disch := simp only [WideStack.get,List.length_map,List.length_range];omega)
    only [staged,ptr,WideStack.outside,mem]
  exact recorded a i f g

theorem both (x : Input disk s cache a kp sigp tx dst k sig h) :
    record a (a.sp+560) = 255 ∧ get (record a) (a.sp+561) 32 = (HashWriter.mark h).toList ∧
    finished a (a.sp+944) = 0 ∧ get (finished a) (a.sp+945) 32 = (HashWriter.mark h).toList := by
  have eq : get (record a) (a.sp+561) 32 = (HashWriter.mark h).toList :=
    marked (p:=a.sp+208) (d:=a.sp+560) (tag:=255) (by omega) x.raw
  exact ⟨inner_tag,eq,relay_tag,
    (relayed (m:=record a) (p:=a.sp+560) (d:=a.sp+944) (by omega)).trans eq⟩

#print axioms recorded
#print axioms done
#print axioms Unchanged.range
#print axioms Unchanged.saved
#print axioms Unchanged.text
#print axioms Unchanged.image
#print axioms buffered
#print axioms both
end Fastpq.Security.DeployFlow.Digest
