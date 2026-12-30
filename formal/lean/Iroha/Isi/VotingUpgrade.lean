import Iroha.Isi.Runtime.Common

/-! The voting order used by parameter publication and Global validator admission.
Network identities are represented by naturals with zero reserved. The canonical payload
decoder and the verified schedule at the executing height are inputs to the model. -/

namespace Iroha.Isi.VotingUpgrade

inductive Suite where
  | bls | mlDsa | other
  deriving DecidableEq, Inhabited

structure Order where
  network : Nat
  selectionEpoch : Nat
  source : Suite
  target : Suite
  deriving DecidableEq, Inhabited

/-- The election at E must leave room for preparation at E+1 and activation at E+2. -/
def Order.valid (o : Order) : Bool :=
  o.network != 0 && o.selectionEpoch != 0 && decide (o.selectionEpoch + 2 ≤ Runtime.u64Max) &&
    o.source == .bls && o.target == .mlDsa

/-- A candidate may register up to and including the selecting epoch. -/
def Order.admitsCandidate (o : Order) (network epoch : Nat) (incumbent candidate : Suite) : Bool :=
  o.valid && o.network == network && decide (epoch ≤ o.selectionEpoch) &&
    incumbent == o.source && candidate == o.target

theorem Order.valid_iff (o : Order) :
    o.valid = true ↔ o.network ≠ 0 ∧ o.selectionEpoch ≠ 0 ∧
      o.selectionEpoch + 2 ≤ Runtime.u64Max ∧ o.source = .bls ∧ o.target = .mlDsa := by
  simp [valid, and_assoc]

theorem Order.admitsCandidate_iff (o : Order) (network epoch : Nat) (incumbent candidate : Suite) :
    o.admitsCandidate network epoch incumbent candidate = true ↔
      o.valid = true ∧ o.network = network ∧ epoch ≤ o.selectionEpoch ∧
        incumbent = o.source ∧ candidate = o.target := by
  simp [admitsCandidate, and_assoc]

end Iroha.Isi.VotingUpgrade
