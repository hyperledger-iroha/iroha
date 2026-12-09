import Sumeragi.DispatchSemantics

/-! Normal control paths from the pinned production Core MIR. -/
namespace Sumeragi.CompiledDispatch

def handle : EventTag → Bool → List Op
  | .tick, false => [.clock, .observe, .sampleLoad, .invoke .tick [], .finish, .take]
  | .message, false => [.clock, .observe, .sampleLoad, .invoke .message [0, 1], .finish, .take]
  | .payloadBuilt, false => [.clock, .observe, .sampleLoad, .invoke .payloadBuilt [0, 1], .finish, .take]
  | .payloadAuthored, false => [.clock, .observe, .sampleLoad, .invoke .payloadAuthored [0, 1], .finish, .take]
  | .proposalAdmissionRecovered, false => [.clock, .observe, .sampleLoad, .invoke .proposalAdmissionRecovered [0, 1], .finish, .take]
  | .signingFailed, false => [.clock, .observe, .sampleLoad, .invoke .signingFailed [0, 1, 2, 3], .finish, .take]
  | .controlWitnessBuilt, false => [.clock, .observe, .sampleLoad, .invoke .controlWitnessBuilt [0, 1, 2], .finish, .take]
  | .applicationControlBuilt, false => [.clock, .observe, .sampleLoad, .invoke .applicationControlBuilt [0], .finish, .take]
  | .payloadReady, false => [.clock, .observe, .sampleLoad, .invoke .payloadReady [0], .finish, .take]
  | .executed, false => [.clock, .observe, .sampleLoad, .invoke .executed [0, 1, 2], .finish, .take]
  | .bodyAvailable, false => [.clock, .observe, .sampleLoad, .invoke .bodyAvailable [0], .finish, .take]
  | .manifestRejected, false => [.clock, .observe, .sampleLoad, .invoke .manifestRejected [0], .finish, .take]
  | .blockApplied, false => [.clock, .observe, .sampleLoad, .invoke .blockApplied [0, 1, 2, 3], .finish, .take]
  | .publicationRecoveryRequired, false => [.clock, .observe, .sampleLoad, .reject .recovery 0, .finish, .take]
  | .applyDiverged, false => [.clock, .observe, .sampleLoad, .reject .diverged 0, .finish, .take]
  | .work, false => [.clock, .observe, .sampleLoad, .setWork 0, .finish, .take]
  | _, true => [.clock, .observe, .serve, .take]

def finish : Bool → Bool → List Maintenance
  | false, false => [.observe, .processSync, .requestSync, .observe, .requestProposal, .driveControl]
  | false, true => [.observe, .processSync, .requestSync, .observe]
  | true, false => [.observe, .observe, .requestProposal, .driveControl]
  | true, true => [.observe, .observe]

def halt : Bool → List HaltOp
  | false => [.observe, .saveReason, .publishHalt]
  | true => [.observe]

end Sumeragi.CompiledDispatch
