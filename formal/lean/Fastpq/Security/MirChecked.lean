import Fastpq.Security.MirCapture
import Fastpq.Security.RustLibVerifier
import Fastpq.Security.NativeCharge
import Fastpq.Security.NativeReturn
import Fastpq.Security.ConcreteAir
import Fastpq.Security.ObserverRealDevices

/-! The two models index declarations independently. For each declaration,
erasing values from the typed interpreter gives the result of running the
normal control flow parsed from the captured instructions. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits<

namespace Fastpq.Security.MirChecked
open MirTranslation MirTranslation.Extract

def origin : RustLib.Owner → Extract.Owner
  | .frame => .frame
  | .committed => .committed
  | .body => .body
  | .decoded => .decoded
  | .decode => .decode
  | .bound => .bound
  | .canonical => .canonical
  | .slot => .slot
  | .scope => .scope
  | .scoped => .scoped
  | .field => .field
  | .header => .header
  | .payload => .payload
  | .plain => .plain
  | .archive => .archive
  | .checksum => .checksum
  | .reencode => .reencode

theorem projected {A E : Type} (o : RustLib.Owner) (c : RustLib.Calls A E) :
    (RustLib.execute o c).map RustLib.project =
      start (extracted (origin o) (sourceText (origin o))) (RustLib.observed o c) := by
  rw [run_eq, RustLib.projection]
  cases o <;> rfl


/-- Search for the complete operator spelling. The highest byte of a
nonempty, printable token is nonzero. -/
def contains (line token : Nat) : Bool :=
  (after (256 ^ (token.log2 / 8 + 1), token) line).isSome

/-- The success bit alone cannot distinguish a borrowed result from a
mapped error. Match the operator and, for the two error conversions,
the target type against the original instruction. -/
def operatorAt (o : RustLib.Owner) (row : Nat × List Nat) : Bool := Id.run do
  let some tail := MirTranslation.Extract.trim (65536, mir! "bb") row.1 | return false
  let some pc := MirTranslation.Extract.num tail | return false
  let term :: prev := row.2.reverse | return false
  match RustLib.code o pc with
  | .relay .. =>
    return match RustLib.opAt o pc with
      | .branch => contains term (mir! " as Try>::branch(")
      | .mapErr => contains term (mir! "::map_err::<error::Error,") &&
        contains term (mir! ", deep_engine::binding_error)")
      | .okOr => contains term (mir! "::ok_or::<core::Error>(")
      | .asRef => contains term (mir! "::as_ref(")
      | .work => contains term (mir! ", VerifiedDeepProof::work)")
      | .erase => contains term (mir! "::map_err::<(),")
      | .isErr => contains term (mir! "::is_err(")
      | .move => term == mir! "return;" && prev.head? == some (mir! "_0 = move _4;")
  | .next .. =>
    return contains term (mir! "Zip<std::ops::RangeFrom<u8>, std::slice::IterMut") &&
      contains term (mir! " as Iterator>::next(")
  | _ => return true

set_option maxRecDepth 8192 in
set_option maxHeartbeats 4000000 in
theorem operators (o : RustLib.Owner) :
    (sourceText (origin o)).all (operatorAt o) = true := by
  cases o <;> rfl

open FieldRealization FixedAirInputs VerifierSchedule

/-- Supply the captured bound routine with the verifier's actual message
and check results. Success is equivalent to returning a row root and receipt. -/
theorem verdict (v : Verifier.Profile Base Extension) (columns : Nat → PublicData Extension)
    (x : VerifierTrace.Input) (log : Oracle.Table) (root : Nat) :
    start (extracted .bound (sourceText .bound))
      (RustLib.observed .bound (RustLib.boundCalls v columns x log root)) =
      some (RustLib.bound v columns x log root).isSome := by
  rw [run_eq, RustLib.bound_observed, RustLib.root_receipt]
  change start Blocks.boundCode _ = _
  rw [bound_inputs]
  cases VerifierDecision.run v columns x log <;> rfl

end Fastpq.Security.MirChecked
