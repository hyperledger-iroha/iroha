import FastpqDeployTapeConcrete

/-! A complete archive read validates the width and decimal scale of
each active quantity in every slot. Inactive queries return a canonical
zero. This makes the native quantity reader's preconditions consequences
of the same read that produced the selected tape. -/

-- Rust: crates/iroha_primitives/src/numeric.rs::pub struct Quantity(Numeric);
-- Rust: crates/iroha_primitives/src/numeric.rs::pub const MAX_MANTISSA_BITS: usize = 512;
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub enum FastpqExecutionEffectKindV1 {
namespace Fastpq.Security.DeployTapeAmounts
open DeployTapeStorage (Region array bare)
open DeployTapeHeap (State regions)
open DeployTapeConcrete (layout)
open DeployArchiveRead (Full Media)
open DeployTapeEncode (quantity quantities)
open FundedTape (Values Op Quantity Effect)
open EffectQuantity (Valid)
set_option exponentiation.threshold 608
set_option maxHeartbeats 480000
set_option maxRecDepth 8192

theorem zero : Valid ⟨0,0⟩ := by
  simp [Valid,FundedBinding.canonical]

def Good (v : Values) := Valid v.amount ∧ Valid v.before₀ ∧ Valid v.after₀ ∧
  Valid v.before₁ ∧ Valid v.after₁

theorem fields {e : Effect} (ok : FundedBinding.valid e = true) : Good e.op.values := by
  have h := (FundedBinding.valid_iff e).mp ok
  simp only [Good,Valid,FundedBinding.canonical,decide_eq_true_eq]
  obtain ⟨⟨a,b,c,d,f⟩,_,all⟩ := h
  exact ⟨⟨a,all _ (by simp)⟩,⟨b,all _ (by simp)⟩,⟨c,all _ (by simp)⟩,
    ⟨d,all _ (by simp)⟩,⟨f,all _ (by simp)⟩⟩

theorem five {v : Values} (good : Good v) (start i : Nat) :
    Valid (quantities start v i) := by
  obtain ⟨a,b,c,d,f⟩ := good
  unfold quantities
  repeat' first | assumption | exact zero | split

theorem payload {op : Op} (good : Good op.values) (i : Nat) : Valid (quantity op i) := by
  cases op with
  | transfer | mint | burn => exact five good _ i
  | retire => exact zero

def Owned (r : Region) :=
  ∀ i op, r.content.operation i = some op → Good op.values

theorem unused {α : Type} {a stride : Nat} {ys : List α} {code} :
    Owned (array a stride ys code) := by
  intro i op hit
  simp only [array] at hit
  split at hit
  · cases ys[i/stride]? <;> simp_all
  · cases hit

theorem buffer {xs : List Effect} (good : ∀ e ∈ xs, FundedBinding.valid e = true)
    (a : Nat) : Owned (DeployTapeLoop.buffer a xs) := by
  intro i op hit
  simp only [DeployTapeLoop.buffer,array] at hit
  split at hit
  · obtain ⟨e,row,eq⟩ := Option.bind_eq_some_iff.mp hit
    have selected := fields (good _ (List.mem_of_getElem? row))
    exact (Option.some.inj eq : e.op = op) ▸ selected
  · cases hit

theorem active {r : Region} (bounded : Owned r) (i j : Nat) (op : Op)
    (hit : DeployTapeSlots.part r i = some (op,j)) : Good op.values := by
  unfold DeployTapeSlots.part at hit
  split at hit
  · obtain ⟨x,read,eq⟩ := Option.map_eq_some_iff.mp hit
    obtain ⟨rfl,_⟩ := Prod.mk.inj eq
    exact bounded _ _ read
  · cases hit

theorem lookup {rs : List Region} (bounded : ∀ r ∈ rs, Owned r) (a : Nat) :
    Valid (DeployTapeSlots.quantity layout rs a) := by
  have go : ∀ op i, DeployTapeSlots.find a rs = some (op,i) → Good op.values := by
    intro op i
    induction rs with
    | nil => simp [DeployTapeSlots.find]
    | cons r rs ih =>
      rw [List.forall_mem_cons] at bounded
      rw [DeployTapeSlots.find]
      split
      · exact active bounded.1 _ _ _
      · exact ih bounded.2
  unfold DeployTapeSlots.quantity
  cases hit : DeployTapeSlots.find a rs with
  | none => exact zero
  | some p => exact payload (go _ _ hit) _

noncomputable section
variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {file : Media} {r : Full}

theorem ownership (read : DeployArchiveRead.recover c lim file = some r) (s : State) :
    ∀ reg ∈ regions s r, Owned reg := by
  have valid := (DeployArchiveRead.decoded.mp (DeployArchiveRead.accepted.mp read).parse).2.2.2
  intro reg mem
  simp only [regions,List.mem_cons] at mem
  rcases mem with rfl|rfl|rfl|rfl|tail
  · intro i op hit;cases hit
  · exact unused
  · exact unused
  · exact unused
  · obtain ⟨⟨t,i⟩,mem,rfl⟩ := List.mem_map.mp tail
    have row := List.mk_mem_zipIdx_iff_getElem?.mp mem
    exact buffer (valid t (List.mem_of_getElem? row)).2 _

theorem all (read : DeployArchiveRead.recover c lim file = some r) (s : State) (a : Nat) :
    Valid (DeployTapeSlots.quantity layout (regions s r) a) := lookup (ownership read s) a

#print axioms zero
#print axioms fields
#print axioms five
#print axioms payload
#print axioms unused
#print axioms buffer
#print axioms active
#print axioms lookup
#print axioms ownership
#print axioms all
end
end Fastpq.Security.DeployTapeAmounts
