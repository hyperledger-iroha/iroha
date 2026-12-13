import Iroha.Core.Witness
import Iroha.Isi.Runtime.BoundaryHistory

/-! Success witnesses of the runtime boundary instructions: ratifying the adoption anchor and
raising a startup floor. The committee is four validators, each of which signs. -/

namespace Iroha.Isi.Witness.RuntimeBoundary
open Iroha.Isi.Runtime Iroha.Isi.Runtime.Boundary

def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def crypto : Crypto := ⟨fun _ _ => true, fun _ _ => true⟩

def statements : List Statement := [⟨1, 0⟩, ⟨2, 0⟩, ⟨3, 0⟩, ⟨4, 0⟩]

def record : Record := ⟨7, 3, 12, 27, 99⟩

/-- Five committed blocks, a committee of four, keyed lifecycle State with no boundary. -/
def fresh : World State :=
  ⟨emptyLedger, emptyAuthz,
    ⟨7, 6, 1000, [10, 11, 12, 13, 14], [1, 2, 3, 4], true, true, some ⟨100, 50⟩, some record, []⟩⟩

theorem ratify_succeeds : (ratify crypto ⟨1⟩ record statements).succeeds fresh = true := by
  decide +kernel

theorem absent_approval_refuses :
    (ratify crypto ⟨1⟩ record statements).succeeds
      { fresh with fam := { fresh.fam with approval := none } } = false := by
  decide +kernel

theorem replaced_approval_refuses :
    (ratify crypto ⟨1⟩ record statements).succeeds
      { fresh with fam := { fresh.fam with approval := some { record with rest := 98 } } } = false := by
  decide +kernel

witness "iroha.runtime.boundary.anchor.v1" := ratify_succeeds

/-- After the anchor at height 3: raise a floor at height 4 (recovery window 100 ≤ 1050 - 500). -/
def anchored : World State :=
  { fresh with fam := { fresh.fam with boundaries := [.anchor record statements] } }

def floor4 : Floor := ⟨7, 4, 13, 500⟩

theorem raise_succeeds : (raise crypto ⟨1⟩ floor4 statements).succeeds anchored = true := by
  decide +kernel

witness "iroha.runtime.boundary.floor.v1" := raise_succeeds

end Iroha.Isi.Witness.RuntimeBoundary
