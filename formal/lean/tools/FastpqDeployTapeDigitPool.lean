import FastpqDeployTapeDigitGrant
import FastpqDeployTapeLocations
import FastpqDeployTapeReader

/-! A header belongs inside a live 512-byte effect. Only its digit storage
is a separate allocation. The zero-length vector has no exclusive bytes.
The premises concern original pool replies and disjoint allocations.
Separation of every pair of headers follows from the effect layout. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct QuantityDestination {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn decode_payload_retained(
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn bind_complete(digits: ChargedBuffer<NativeBigDigit>, scale: u32) -> ChargedQuantity {
namespace Fastpq.Security.DeployTapeDigitPool
open DeployTapeStorage (Region Separate apart valid)
open DeployTapeConcrete (layout)
open DeployTapeSlots (quantity)
open DeployTapeMagnitude (locations active allocations limbs fields)
open DeployTapeLocations (Whole owned)
open DeployTapeBacking (Input base)
open DeployTapeDigits (pack)
open DeployTapeDigitGrant (acquire)
set_option maxHeartbeats 550000
set_option maxRecDepth 8192

abbrev Requests := Nat → Input

def count (rs : List Region) (a : Nat) := (pack (quantity layout rs a)).length
def ptr (rs : List Region) (x : Requests) (a : Nat) := base (x a) (count rs a)
def data (rs : List Region) (x : Requests) (a : Nat) :=
  limbs (ptr rs x a) (quantity layout rs a)
def field (rs : List Region) (x : Requests) (a : Nat) :=
  fields a (ptr rs x a) (quantity layout rs a)

structure Live (rs : List Region) (x : Requests) : Prop where
  issued : ∀ a, active rs a = true → ∃ w, acquire (x a) (count rs a) = .ok w
  external : ∀ a, active rs a = true → ∀ t ∈ rs, apart (data rs x a) t
  distinct : ∀ a b, active rs a = true → active rs b = true → a ≠ b →
    apart (data rs x a) (data rs x b)

variable {rs : List Region} {x : Requests} {a b : Nat}

theorem on (mem : a ∈ locations rs) : active rs a = true :=
  (List.mem_filter.mp mem).2

theorem invert {r t : Region} (h : apart r t) : apart t r := h.symm

theorem externalField (ok : Separate rs) (whole : Whole rs) (live : Live rs x)
    (p : active rs a = true) (q : active rs b = true) :
    apart (data rs x a) (field rs x b) := by
  obtain ⟨t,mem,left,right⟩ := owned ok whole q
  have sep := live.external a p t mem
  unfold apart at sep ⊢
  change (data rs x a).base + (data rs x a).size ≤ b ∨ b+40 ≤ (data rs x a).base
  omega

theorem pair (ok : Separate rs) (whole : Whole rs) (live : Live rs x) :
    (allocations rs (ptr rs x)).Pairwise apart := by
  unfold allocations
  rw [List.pairwise_flatMap]
  constructor
  · intro i mem
    have ab := invert (externalField ok whole live (on mem) (on mem))
    change [field rs x i,data rs x i].Pairwise apart
    simp [ab]
  · apply List.Pairwise.imp_of_mem _ (DeployTapeLocations.nodup ok.1)
    intro i j mi mj ne s ms t mt
    have p := on mi
    have q := on mj
    change s ∈ [field rs x i,data rs x i] at ms
    change t ∈ [field rs x j,data rs x j] at mt
    simp at ms mt
    rcases ms with rfl|rfl <;> rcases mt with rfl|rfl
    · exact DeployTapeLocations.disjoint ok.1 whole p q ne
    · exact invert (externalField ok whole live q p)
    · exact externalField ok whole live p q
    · exact live.distinct _ _ p q ne

theorem kept (live : Live rs x) (p : active rs a = true) :
    valid (data rs x a) := by
  obtain ⟨w,h⟩ := live.issued a p
  exact (DeployTapeDigitGrant.extent (q := quantity layout rs a) h).1

theorem separate (ok : Separate rs) (whole : Whole rs) (live : Live rs x) :
    Separate (allocations rs (ptr rs x)) := by
  refine ⟨pair ok whole live,?_⟩
  intro r mem
  obtain ⟨i,has,inside⟩ := List.mem_flatMap.mp mem
  change r ∈ [field rs x i,data rs x i] at inside
  rcases List.mem_cons.mp inside with rfl|tail
  · exact DeployTapeLocations.validField ok whole (on has) _ _
  · rw [List.mem_singleton.mp tail]
    exact kept live (on has)

def placement (ok : Separate rs) (whole : Whole rs) (live : Live rs x) :
    DeployTapeReader.Placement rs :=
  ⟨ptr rs x,separate ok whole live,fun _ _ => DeployTapeBacking.baseFits _ _⟩

#print axioms on
#print axioms invert
#print axioms externalField
#print axioms pair
#print axioms kept
#print axioms separate
#print axioms placement
end Fastpq.Security.DeployTapeDigitPool
