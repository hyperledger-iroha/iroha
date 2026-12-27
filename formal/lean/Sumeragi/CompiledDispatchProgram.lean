import Sumeragi.DispatchSemantics

/-! Normal control paths from the pinned production Core MIR. -/
namespace Sumeragi.CompiledDispatch

def handle : EventTag → Bool → List Op
  | .tick, false => [.clock, .observe, .invoke .tick [], .finish, .take]
  | .message, false => [.clock, .observe, .invoke .message [0, 1], .finish, .take]
  | .payloadBuilt, false => [.clock, .observe, .invoke .payloadBuilt [0, 1], .finish, .take]
  | .payloadAuthored, false => [.clock, .observe, .invoke .payloadAuthored [0, 1], .finish, .take]
  | .proposalAdmissionRecovered, false => [.clock, .observe, .invoke .proposalAdmissionRecovered [0, 1], .finish, .take]
  | .signingFailed, false => [.clock, .observe, .invoke .signingFailed [0, 1, 2, 3], .finish, .take]
  | .controlWitnessBuilt, false => [.clock, .observe, .invoke .controlWitnessBuilt [0, 1, 2], .finish, .take]
  | .applicationControlBuilt, false => [.clock, .observe, .invoke .applicationControlBuilt [0], .finish, .take]
  | .payloadReady, false => [.clock, .observe, .invoke .payloadReady [0], .finish, .take]
  | .executed, false => [.clock, .observe, .invoke .executed [0, 1, 2], .finish, .take]
  | .bodyAvailable, false => [.clock, .observe, .invoke .bodyAvailable [0], .finish, .take]
  | .manifestRejected, false => [.clock, .observe, .invoke .manifestRejected [0], .finish, .take]
  | .blockApplied, false => [.clock, .observe, .invoke .blockApplied [0, 1, 2, 3], .finish, .take]
  | .publicationRecoveryRequired, false => [.clock, .observe, .reject .recovery 0, .finish, .take]
  | .applyDiverged, false => [.clock, .observe, .reject .diverged 0, .finish, .take]
  | _, true => [.clock, .observe, .serve, .take]

def finish : Bool → Bool → List Maintenance
  | false, false => [.observe, .processSync, .requestSync, .observe, .requestProposal, .driveControl, .retirePrepareReplay]
  | false, true => [.observe, .processSync, .requestSync, .observe, .retirePrepareReplay]
  | true, false => [.observe, .observe, .requestProposal, .driveControl, .retirePrepareReplay]
  | true, true => [.observe, .observe, .retirePrepareReplay]

def halt : Bool → List HaltOp
  | false => [.observe, .saveReason, .publishHalt]
  | true => [.observe]

end Sumeragi.CompiledDispatch
