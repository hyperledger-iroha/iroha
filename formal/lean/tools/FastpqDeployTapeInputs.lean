import FastpqDeployTapePools
import FastpqDeployTapeWindow
import FastpqDeployTapeWalk
import FastpqDeployTapePushes
import FastpqDeployTapeFinalVisit

/-! The original file supplies the mantissa and scale on every uncached
visit. A refusal may occur before the mantissa callback, at work admission,
or before the scale is available. The successful visit takes its fields
from the same bytes. Cached callbacks never supply a new owner.

TODO: derive availability flags, work, allocation and callback order from
the machine trace. The file value here is stable across the visits. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl QuantityDestination {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn decode_payload(&mut self, bytes: &[u8]) -> Result<(), Error> {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::custody.quantities[i] = Some(charge);
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn decode_payload_retained(
namespace Fastpq.Security.DeployTapeInputs
open DeployTapeAllocate (Supply Issued)
open DeployTapeDeposit (Outputs charges)
open DeployTapeBacking (Input)
open DeployTapeRetained (Owned Visit close)
open DeployTapeFinalVisit (fields Observed)
open DeployTapePrefix (base)
open DeployTapePushes (Visits valueAt)
open DeployArchiveRead (Full Tape)
open DeployArchiveRecord (Context Limits)
open DeployTapePools (Recovered)
open NoritoProof (Bytes)
open FundedTape (Effect)
set_option maxHeartbeats 820000
set_option maxRecDepth 16384

def field (raw : Bytes) (i j : Nat) (k : Fin 5) : Option Bytes := do
  let payload ← DeployTapeWindow.tape raw i
  DeployTapeWalk.select payload j k

structure Attempt where
  input : Input
  mantissa : Bool
  work : Bool
  scale : Bool

structure Plan where
  earlier : List Attempt
  input : Input
  work : Bool

def attempt (b : Bytes) (a : Attempt) : Visit :=
  ⟨a.input,if a.mantissa then some (fields b).1 else none,a.work,
    if a.scale then some (fields b).2 else none⟩

def last (b : Bytes) (p : Plan) : Visit :=
  ⟨p.input,some (fields b).1,p.work,some (fields b).2⟩

def visits (b : Bytes) (p : Plan) := p.earlier.map (attempt b) ++ [last b p]

def decode (raw : Bytes) (i j : Nat) (k : Fin 5) (p : Plan) : Option Owned :=
  (field raw i j k).bind fun b => close (visits b p)

abbrev Schedule := Nat → Nat → Fin 5 → Plan

/-- The fields that completed before promotion are the retained objects
at their effect destinations. This condition constrains the outcome of
the executable visit sequence, without assigning it a value or charge. -/
def Filled (u : Supply) (r : Full) (os : Outputs) (raw : Bytes) (plan : Schedule) :=
  ∀ i t, r.tapes[i]? = some t → ∀ j e, t.effects[j]? = some e →
  ∀ k : Fin 5, base e.op < 440 →
  decode raw i j k (plan i j k) = some (os (DeployTapeDeposit.field u i j e k))

def slots (u : Supply) (os : Outputs) (i j : Nat) (e : Effect) :=
  fun k : Fin 5 => os (DeployTapeDeposit.field u i j e k)

theorem finalSource (q : FundedTape.Quantity) (valid : EffectQuantity.Valid q) (p : Plan) :
    Observed (visits (EffectQuantity.body q) p) q :=
  DeployTapeFinalVisit.observedBody (v := last (EffectQuantity.body q) p) valid
    (by simp [visits]) rfl rfl

variable {P : Type} [DecidableEq P] {c : Context P} {u : Supply}
  {r : Full} {lim : Limits} {g : Issued u r lim} {os : Outputs} {t : Tape}
  {raw : Bytes} {budget i j : Nat} {stable : Bool} {e : Effect} {plan : Schedule}

theorem source (ok : Recovered c g os budget raw stable)
    (hit : r.tapes[i]? = some t) (row : t.effects[j]? = some e) (k : Fin 5) :
    field raw i j k = if base e.op < 440 then some (EffectQuantity.body (valueAt e k))
      else none := by
  obtain ⟨span,parsed⟩ := DeployTapeWindow.borrowed ok hit
  change DeployTapeWindow.tape raw i = _ at span
  simp only [field,span,bind,Option.bind_some]
  exact DeployTapeWalk.selected parsed row k

theorem completed (ok : Recovered c g os budget raw stable)
    (done : Filled u r os raw plan) (hit : r.tapes[i]? = some t)
    (row : t.effects[j]? = some e) (k : Fin 5) (on : base e.op < 440) :
    close (visits (EffectQuantity.body (valueAt e k)) (plan i j k)) =
      some (slots u os i j e k) ∧ EffectQuantity.Valid (valueAt e k) := by
  have dec := done i t hit j e row k on
  simp only [decode,source ok hit row k,on,↓reduceIte,Option.bind_some] at dec
  have valid := (DeployArchiveRead.decoded.mp (DeployArchiveRead.accepted.mp ok).parse).2.2.2
  have good := (valid t (List.mem_of_getElem? hit)).2 _ (List.mem_of_getElem? row)
  exact ⟨dec,DeployTapeAmounts.payload (DeployTapeAmounts.fields good) _⟩

theorem inputs (ok : Recovered c g os budget raw stable)
    (done : Filled u r os raw plan) (hit : r.tapes[i]? = some t)
    (row : t.effects[j]? = some e) : Visits e (slots u os i j e) := by
  intro k on
  obtain ⟨accepted,valid⟩ := completed ok done hit row k on
  exact ⟨_,accepted,valid,finalSource _ valid _⟩

theorem promoted (ok : Recovered c g os budget raw stable)
    (done : Filled u r os raw plan) (hit : r.tapes[i]? = some t)
    (row : t.effects[j]? = some e) :
    DeployTapePairs.finish e (DeployTapePairs.filled e (slots u os i j e)) =
      some (⟨e,charges u os i j e⟩,DeployTapePairs.fresh) := by
  rw [DeployTapePairs.finished]
  have equal := DeployTapePushes.value (inputs ok done hit row)
  exact congrArg (fun fx => some (DeployTapePairs.Row.mk fx (charges u os i j e),
    DeployTapePairs.fresh)) equal

theorem bounded (ok : Recovered c g os budget raw stable)
    (done : Filled u r os raw plan) (hit : r.tapes[i]? = some t)
    (row : t.effects[j]? = some e) (k : Fin 5) {w : DeployTapeDigitGrant.Lease}
    (has : charges u os i j e k = some w) : DeployTapeCells.Fits w := by
  rw [DeployTapeDeposit.charge] at has
  split at has
  · rename_i on
    cases Option.some.inj has
    obtain ⟨accepted,_⟩ := completed ok done hit row k on
    exact DeployTapeCells.fits (DeployTapeRetained.acquired accepted).1
  · contradiction

#print axioms finalSource
#print axioms source
#print axioms completed
#print axioms inputs
#print axioms promoted
#print axioms bounded
end Fastpq.Security.DeployTapeInputs
