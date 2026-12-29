import FastpqDeployTapeHeap
import FastpqDeployTapePayload

/-! Populate the active part of every operation in the same address
space as the archive. Slot alignment is relative to each allocation.
No absolute 512-byte alignment is required. The remaining bytes, even
within each effect slot, retain their original contents.

TODO: refine the quantity reader to the Rust allocation graph. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub enum FastpqExecutionEffectKindV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs::impl<'a> From<&'a FastpqExecutionEffectV1> for FastpqExecutionEffectRefV1<'a> {
namespace Fastpq.Security.DeployTapeSlots
open DeployTapeStorage (Region Memory store array view same cover apart Separate)
open DeployResult (Image)
open FundedTape (Op Effect Quantity)
open DeployTapeLoop (buffer)
set_option maxHeartbeats 420000
set_option maxRecDepth 8192

structure Layout where
  bytes : Op → Image
  quantity : Op → Nat → Quantity

def part (r : Region) (j : Nat) : Option (Op × Nat) :=
  if j%512 < 440 then (r.content.operation (512*(j/512))).map fun op => (op,j%512)
  else none

def find (a : Nat) : List Region → Option (Op × Nat)
  | [] => none
  | r::rs => if cover r a then part r (a-r.base) else find a rs

def image (l : Layout) (rs : List Region) (m : Memory) : Image := fun a =>
  match find a rs with
  | some (op,i) => l.bytes op i
  | none => (store rs m).bytes a

def quantity (l : Layout) (rs : List Region) (a : Nat) : Quantity :=
  match find a rs with
  | some (op,i) => l.quantity op i
  | none => ⟨0,0⟩

variable {rs : List Region} {r : Region} {a j : Nat} {xs : List Effect} {e : Effect}

theorem located (ok : rs.Pairwise apart) (mem : r ∈ rs) {i : Nat} (lt : i < r.size) :
    find (r.base+i) rs = part r i := by
  induction rs with
  | nil => simp at mem
  | cons s ss ih =>
    rw [List.pairwise_cons] at ok
    rcases List.mem_cons.mp mem with rfl | rest
    · have inside : cover r (r.base+i) := by unfold cover;omega
      simp only [find,inside,↓reduceIte,Nat.add_sub_cancel_left]
    · have miss : ¬ cover s (r.base+i) := by
        intro overlap
        exact DeployTapeStorage.exclusive (ok.1 r rest) overlap (by unfold cover;omega)
      simp only [find,miss,↓reduceIte]
      exact ih ok.2 rest

theorem ordinary (l : Layout) (m : Memory) (ok : rs.Pairwise apart)
    (mem : r ∈ rs) (blank : ∀ i, r.content.operation i = none) {i} (lt : i < r.size) :
    image l rs m (r.base+i) = (store rs m).bytes (r.base+i) := by
  have h : find (r.base+i) rs = none := by
    rw [located ok mem lt]
    simp [part,blank]
  simp only [image,h]

theorem unchanged {α : Type} {ys : List α} {stride : Nat} {code : Nat → α → Image}
    (l : Layout) (m : Memory) (ok : rs.Pairwise apart)
    (mem : array a stride ys code ∈ rs) {y} (hit : ys[j]? = some y) :
    same (fun i => image l rs m (a+stride*j+i)) (code j y) stride := by
  intro i lt
  change image l rs m (a+stride*j+i) = _
  rw [Nat.add_assoc]
  have h : ∀ i, (array a stride ys code).content.operation i = none := by
    intro i
    simp only [array]
    split
    · cases ys[i/stride]? <;> rfl
    · rfl
  refine (ordinary l m ok mem h (DeployTapeStorage.within hit i lt)).trans ?_
  rw [← Nat.add_assoc]
  exact DeployTapeStorage.slot ok m mem hit i lt

theorem offset (ok : rs.Pairwise apart) (mem : buffer a xs ∈ rs)
    (hit : xs[j]? = some e) (i : Nat) (lt : i < 512) :
    find (a+512*j+i) rs = if i < 440 then some (e.op,i) else none := by
  have h := located ok mem (DeployTapeStorage.within hit i lt)
  have start : (buffer a xs).content.operation (512*j) = some e.op := by
    obtain ⟨div,rem⟩ := DeployTapeStorage.offsets 512 j 0 (by decide)
    rw [Nat.add_zero] at div rem
    simp only [buffer,array,div,rem,hit,Option.bind_some,DeployTapeLoop.op,↓reduceIte]
  obtain ⟨div,rem⟩ := DeployTapeStorage.offsets 512 j i lt
  rw [Nat.add_assoc]
  exact h.trans (by simp only [part,div,rem,start,Option.map_some])

theorem active (l : Layout) (m : Memory) (ok : rs.Pairwise apart)
    (mem : buffer a xs ∈ rs) (hit : xs[j]? = some e) :
    same (fun i => image l rs m (a+512*j+i)) (l.bytes e.op) 440 ∧
      ∀ i, i < 440 → quantity l rs (a+512*j+i) = l.quantity e.op i := by
  constructor <;> intro i lt <;>
    simp only [image,quantity,offset ok mem hit i (by omega),lt,↓reduceIte]

theorem suffix (l : Layout) (m : Memory) (ok : rs.Pairwise apart)
    (mem : buffer a xs ∈ rs) (hit : xs[j]? = some e) (i : Nat) (start : 440 ≤ i)
    (lt : i < 512) : image l rs m (a+512*j+i) = DeployTapeLoop.body j e i := by
  simp only [image,offset ok mem hit i lt,show ¬ i < 440 by omega,↓reduceIte]
  exact DeployTapeStorage.slot ok m mem hit i lt

theorem common (l : Layout) (m : Memory) (ok : rs.Pairwise apart)
    (mem : buffer a xs ∈ rs) (hit : xs[j]? = some e) :
    let x := fun i => image l rs m (a+512*j+i)
    DeployContext.read x 504 4 = e.ordinal.toNat ∧
      DeployTapeLoop.hash x 440 = e.authority ∧ DeployTapeLoop.hash x 472 = e.purpose := by
  refine ⟨DeployContext.readWritten _ _ _ _ ?_ e.ordinal.toNat_lt,
    DeployTapeLoop.loaded ?_,DeployTapeLoop.loaded ?_⟩
  all_goals
    intro i hi
    rw [suffix l m ok mem hit _ (by omega) (by omega)]
    simp only [DeployTapeLoop.body,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

#print axioms located
#print axioms ordinary
#print axioms unchanged
#print axioms offset
#print axioms active
#print axioms suffix
#print axioms common
end Fastpq.Security.DeployTapeSlots
