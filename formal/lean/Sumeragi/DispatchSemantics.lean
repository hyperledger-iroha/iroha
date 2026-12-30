/-! Observable instructions for three Sumeragi Core methods. Numeric operands
of a handler invocation refer to fields of the current Rust event, in declaration
order. An observation is an actual read of the Core's halt state. -/
namespace Sumeragi.CompiledDispatch

inductive EventTag where
  | tick | message | payloadBuilt | payloadAuthored | proposalAdmissionRecovered
  | signingFailed | controlWitnessBuilt | applicationControlBuilt | payloadReady
  | executed | bodyAvailable | manifestRejected | blockApplied
  | publicationRecoveryRequired | applyDiverged
  deriving DecidableEq, Repr

inductive Failure where | recovery | diverged
  deriving DecidableEq, Repr

inductive Op where
  | clock | observe | serve | finish | take
  | invoke (handler : EventTag) (fields : List Nat)
  | reject (reason : Failure) (heightField : Nat)
  deriving DecidableEq, Repr

inductive Maintenance where | observe | processSync | requestSync | requestProposal | driveControl | retirePrepareReplay
  deriving DecidableEq, Repr

inductive HaltOp where | observe | saveReason | publishHalt
  deriving DecidableEq, Repr

end Sumeragi.CompiledDispatch
