/-! Observable instructions for three Sumeragi Core methods. Numeric operands
of a handler invocation refer to fields of the current Rust event, in declaration
order. An observation is an actual read of the Core's halt state. -/
namespace Sumeragi.CompiledDispatch

inductive EventTag where
  | tick | message | payloadBuilt | payloadAuthored | proposalAdmissionRecovered
  | signingFailed | controlWitnessBuilt | applicationControlBuilt | payloadReady
  | executed | bodyAvailable | manifestRejected | blockApplied
  | publicationRecoveryRequired | applyDiverged | work
  deriving DecidableEq, Repr

inductive Failure where | recovery | diverged
  deriving DecidableEq, Repr

/-- `sampleLoad` is the call of `Core::sample_load` (§2.1 load attestation) that precedes
every non-halted dispatch; `setWork i` stores event field `i` as the driver's work report. -/
inductive Op where
  | clock | observe | serve | finish | take | sampleLoad
  | setWork (field : Nat)
  | invoke (handler : EventTag) (fields : List Nat)
  | reject (reason : Failure) (heightField : Nat)
  deriving DecidableEq, Repr

inductive Maintenance where | observe | processSync | requestSync | requestProposal | driveControl
  deriving DecidableEq, Repr

inductive HaltOp where | observe | saveReason | publishHalt
  deriving DecidableEq, Repr

end Sumeragi.CompiledDispatch
