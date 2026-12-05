import Sumeragi.Availability
import Sumeragi.Chain
import Sumeragi.ChainGrowth
import Sumeragi.CommitSelection
import Sumeragi.ViewDeadline
import Sumeragi.Durability
import Sumeragi.DriverCommitPublication
import Sumeragi.DriverPreparePublication
import Sumeragi.DriverPrepareWitness
import Sumeragi.DriverPublication
import Sumeragi.DriverReplay
import Sumeragi.DriverVoteFrame
import Sumeragi.IngressQuorum
import Sumeragi.PublishedVote
import Sumeragi.VoteAuthentication
import Sumeragi.VoteReplay
import Sumeragi.Finality
import Sumeragi.Pacemaker
import Sumeragi.QuorumArithmetic
import Sumeragi.PacemakerRefinement
import Sumeragi.SigningRefinement
import Sumeragi.CommitWorker
import Sumeragi.CertifiedApply
import Sumeragi.ApplyReplay
import Sumeragi.CertifiedStore
import Sumeragi.KuraReopen
import Sumeragi.NativeApply
import Sumeragi.PublicationAgreement
import Sumeragi.ArchiveRetry
import Sumeragi.NodeApplication
import Sumeragi.DriverFairness
import Sumeragi.CompiledAgreement
import Sumeragi.CompiledSignerKeys
import Sumeragi.CertificateBitmap
import Sumeragi.RouteControls
import Sumeragi.CrashFeedback
import Sumeragi.JoinedReplay
import Sumeragi.FeedbackAgreement
import Sumeragi.TipWindowControls
import Sumeragi.NativeApplyControls
import Sumeragi.StoreReplay
import Sumeragi.PrepareReservation
import Sumeragi.Recovery
import Sumeragi.SafetyWitness
import Sumeragi.LivenessWitness
import Sumeragi.LaneSafetyWitness
import Sumeragi.LaneLiveness
import Sumeragi.TraceAgreement
import Sumeragi.TraceControls
import Lean

/-! Safety and conditional liveness of the Sumeragi protocol model. Building this
target also checks the transitive axiom dependencies of its theorems, including
private lemmas and concrete executions. -/

run_cmd Sumeragi.auditImportedProofs
