import FastpqDeployTapePrefix
import FastpqDeployTapeRetained

/-! Move a completed effect and its five original allocation charges.
The kind discriminant here is the wire tag accepted by decode_kind,
independent of the optimized in-memory enum layout. Common fields are
the results of the field walk. Balances and quantities are moved out
of the retained destination after all required slots are present.
Retirement consumes only the fixed asset.

TODO: derive the balance and quantity field visits and the common
field results from the enclosing Norito traversal. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct EffectCustody {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct ChargedEffect {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct EffectDestination {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::fn decode_kind(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::fn finish_kind(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl<const I: usize> DecodeField<I, Quantity> for KindFields<'_> {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub unsafe fn into_allocation_parts(self) -> (Quantity, AllocationCharge) {
namespace Fastpq.Security.DeployTapePairs
open FundedTape (Op Effect Values Quantity)
open DeployTapeDigitGrant (Lease)
open DeployTapeRetained (Owned Visit close)
open DeployTapePrefix (base width)
open DeployTapeEncode (quantity quantities)
set_option maxHeartbeats 500000
set_option maxRecDepth 8192

abbrev Owners := Fin 5 → Owned
abbrev Charges := Fin 5 → Option Lease

structure Row where
  effect : Effect
  charges : Charges

def values (x : Owners) : Values :=
  ⟨(x 0).value,(x 1).value,(x 2).value,(x 3).value,(x 4).value⟩

def moved (x : Owners) : Charges := fun k => some (x k).lease

def rebuild (op : Op) (x : Owners) : Op :=
  match op with
  | .transfer i l j r _ => .transfer i l j r (values x)
  | .mint i l _ => .mint i l (values x)
  | .burn i l _ => .burn i l (values x)
  | .retire a => .retire a

def complete (e : Effect) (x : Owners) : Row :=
  ⟨{e with op := rebuild e.op x},match e.op with
    | .retire _ => fun _ => none
    | _ => moved x⟩

theorem charges (e : Effect) (x : Owners) (k : Fin 5) :
    (complete e x).charges k = if base e.op < 440 then some (x k).lease else none := by
  cases e with
  | mk _ _ _ op => cases op <;> rfl

theorem five {i : Nat} {v : Values} {x : Owners}
    (same : ∀ k : Fin 5, (x k).value = quantities i v (i+40*k.val)) : values x = v := by
  have slot (j : Nat) (h : j < 5) :
      (x ⟨j,h⟩).value = quantities i v (i+40*j) := same _
  have a := slot 0 (by decide)
  have b := slot 1 (by decide)
  have c := slot 2 (by decide)
  have d := slot 3 (by decide)
  have e := slot 4 (by decide)
  simp [quantities] at a b c d e
  change (x 0).value = v.amount at a
  change (x 1).value = v.before₀ at b
  change (x 2).value = v.after₀ at c
  change (x 3).value = v.before₁ at d
  change (x 4).value = v.after₁ at e
  rw [values,a,b,c,d,e]


theorem effect (e : Effect) (x : Owners)
    (same : ∀ k : Fin 5, base e.op < 440 →
      (x k).value = quantity e.op (base e.op + 40*k.val)) :
    (complete e x).effect = e := by
  cases e with
  | mk n a p op =>
    cases op with
    | retire => rfl
    | transfer i l j r v =>
      have h := five (i:=240) (v:=v) (x:=x) (fun k => same k (by change 240 < 440; decide))
      simp only [complete,rebuild,h]
    | mint i l v =>
      have h := five (i:=128) (v:=v) (x:=x) (fun k => same k (by change 128 < 440; decide))
      simp only [complete,rebuild,h]
    | burn i l v =>
      have h := five (i:=128) (v:=v) (x:=x) (fun k => same k (by change 128 < 440; decide))
      simp only [complete,rebuild,h]

theorem «matches» (e : Effect) (x : Owners)
    (same : base e.op < 440 → ∀ k : Fin 5,
      (x k).value = quantity e.op (base e.op + 40*k.val)) :
    (complete e x).effect = e :=
  effect e x (fun k h => same h k)

def kind : Op → UInt32
  | .transfer .. => 0
  | .mint .. => 1
  | .burn .. => 2
  | .retire .. => 3

abbrev Balance := SourceAdmission.Hash × GrantLookup.Key

structure Destination where
  first : Option Balance := none
  second : Option Balance := none
  slots : Fin 5 → Option Owned := fun _ => none
  retired : Option FundedKey.Asset := none

def fresh : Destination := {}

def filled (e : Effect) (x : Owners) : Destination :=
  match e.op with
  | .transfer i l j r _ => ⟨some (i,l),some (j,r),fun k => some (x k),none⟩
  | .mint i l _ | .burn i l _ => ⟨some (i,l),none,fun k => some (x k),none⟩
  | .retire a => {retired := some a}

def gather (s : Fin 5 → Option Owned) : Option Owners := do
  let a ← s 0
  let b ← s 1
  let c ← s 2
  let d ← s 3
  let e ← s 4
  return fun k => match k.val with
    | 0 => a | 1 => b | 2 => c | 3 => d | _ => e

theorem gathered (x : Owners) : gather (fun k => some (x k)) = some x := by
  simp only [gather,bind,Option.bind,pure]
  congr 1
  funext k
  match k with
  | ⟨0,_⟩ | ⟨1,_⟩ | ⟨2,_⟩ | ⟨3,_⟩ | ⟨4,_⟩ => rfl

/-- Return the remaining parser alongside the value and its ledger.
The caller of finish_kind has already excluded tags above three. -/
def finishKind (tag : UInt32) (d : Destination) : Option (Op × Charges × Destination) := do
  if tag == 3 then
    let a ← d.retired
    return (.retire a,fun _ => none,{d with retired := none})
  let first ← d.first
  if tag == 0 then
    let second ← d.second
    let x ← gather d.slots
    return (.transfer first.1 first.2 second.1 second.2 (values x),moved x,
      {d with first := none,second := none,slots := fun _ => none})
  let x ← gather d.slots
  let op := if tag == 1 then Op.mint first.1 first.2 (values x)
            else Op.burn first.1 first.2 (values x)
  return (op,moved x,{d with first := none,slots := fun _ => none})

def finish (e : Effect) (d : Destination) : Option (Row × Destination) := do
  let (op,owners,rest) ← finishKind (kind e.op) d
  return (⟨{e with op := op},owners⟩,rest)

theorem finished (e : Effect) (x : Owners) :
    finish e (filled e x) = some (complete e x,fresh) := by
  cases e with
  | mk n a p op =>
    cases op <;> simp only [finish,finishKind,kind,filled,bind,Option.bind,gathered] <;> rfl

#print axioms charges
#print axioms effect
#print axioms finished
end Fastpq.Security.DeployTapePairs
