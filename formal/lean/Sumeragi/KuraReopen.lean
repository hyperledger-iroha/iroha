import Sumeragi.KuraDurability

/-! Strict writable restart with an existing marker. Each program starts in
the indicated Rust branch, after the branch selected the marker. The audited
prefix ends at permission to continue reconciliation. The staged branch
requires equality to the new marker and ends before stage cleanup. -/
namespace Sumeragi.KuraReopen
open KuraDurability

inductive Path where | clean | audit | staged
  deriving DecidableEq, Repr

inductive Op where
  | tip | prefixCheck | confirmOwned | confirmBorrowed | promote
  | adopt | adoptStage | clearPending | clearSync
  deriving DecidableEq, Repr

def program : Path → List Op
  | .clean => [.tip,.confirmOwned,.adopt]
  | .audit => [.prefixCheck,.confirmBorrowed]
  | .staged => [.confirmOwned,.promote,.adoptStage,.clearPending,.clearSync]

private def Op.rust : Op → String
  | .tip => "self.validate_commit_marker_tip(&marker, marker.count)?;"
  | .prefixCheck => "Kura::validate_committed_block_prefix(self, &hashes, None)?;"
  | .confirmOwned => "self.confirm_commit_marker(&marker)?;"
  | .confirmBorrowed => "self.confirm_commit_marker(marker)?;"
  | .promote => "self.promote_new_da_block_rewrite_stage(&stage)?;"
  | .adopt => "self.commit_marker_count = marker.count;"
  | .adoptStage => "self.commit_marker_count = stage.new_marker.count;"
  | .clearPending => "self.commit_marker_pending = None;"
  | .clearSync => "self.fsync.clear();"

def rustRules : List (String × String) :=
  [("kuraCleanRestart",Path.clean),("kuraAuditRestart",.audit),("kuraStageRestart",.staged)].map
    fun (key,path) => (key,String.intercalate "\n" ((program path).map Op.rust))

structure Inputs where
  marker : Marker
  observation : MarkerIO
  tipOk : Bool
  prefixOk : Bool
  promotionOk : Bool

private def succeeds (i : Inputs) : Op → Bool
  | .tip => i.tipOk
  | .prefixCheck => i.prefixOk
  | .confirmOwned | .confirmBorrowed => confirm i.marker i.observation
  | .promote => i.promotionOk
  | .adopt | .adoptStage | .clearPending | .clearSync => true

/-- Log calls as they are attempted, including a failed call. The Rust question
mark returns before the next statement. Failed promotion may have partial IO. -/
def run (i : Inputs) : List Op → List Op × Bool
  | [] => ([],true)
  | op :: rest =>
    if succeeds i op then
      let r := run i rest
      (op :: r.1,r.2)
    else ([op],false)

def Confirmed (i : Inputs) : Prop :=
  i.observation.fileResynced = true ∧ i.observation.directoryResynced = true ∧
  i.observation.confirmed = some i.marker

theorem success_iff (i : Inputs) (path : Path) :
    (run i (program path)).2 = true ↔ Confirmed i ∧
      (match path with
       | .clean => i.tipOk = true
       | .audit => i.prefixOk = true
       | .staged => i.promotionOk = true) := by
  unfold Confirmed
  rw [← confirm_iff]
  cases path <;> simp [program,run,succeeds] <;> split <;> simp_all
  all_goals split <;> simp_all

/-- A failed confirmation cannot even start replacement-body promotion.
The clean count, staged count and pending flags are also untouched. -/
theorem unconfirmed (i : Inputs) (path : Path) (bad : ¬Confirmed i) :
    let r := run i (program path)
    r.2 = false ∧ .promote ∉ r.1 ∧ .adopt ∉ r.1 ∧ .adoptStage ∉ r.1 ∧
      .clearPending ∉ r.1 ∧ .clearSync ∉ r.1 := by
  have rejected : confirm i.marker i.observation ≠ true := mt (confirm_iff ..).mp bad
  cases path <;> simp [program,run,succeeds,rejected] <;> split <;> simp

/-- Under stable storage, a recovered append and a later successful reopen
refer to the same count and tip. Each operation independently confirms them. -/
theorem recoveredTip {f : Frame} {io : AppendIO} (i : Inputs) (path : Path)
    (stored : persist f io = some .exactReadback)
    (stable : io.marker.confirmed = some i.marker)
    (reopened : (run i (program path)).2 = true) :
    i.marker.count = f.height ∧ i.marker.tip = some f.headerHash ∧
    i.observation.confirmed = some f.marker ∧ Confirmed i := by
  have same : i.marker = f.marker :=
    Option.some.inj (stable.symm.trans (persist_recovered_marker stored).2.2.2)
  have ok := ((success_iff i path).mp reopened).1
  exact ⟨congrArg Marker.count same,congrArg Marker.tip same,ok.2.2.trans (congrArg some same),ok⟩

end Sumeragi.KuraReopen
