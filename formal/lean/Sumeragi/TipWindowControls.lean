import Sumeragi.TipWindow

/-! Two consecutive installs before the first application notice. The small
identities stand for already certified blocks and their decoded headers. -/
namespace Sumeragi.TipWindow.Controls

open AppliedNotice CertifiedApply

private def cfg : Config := ⟨⟨⟨7,30⟩,4,2,1,8,90⟩,[0,1,2,3],1⟩
private def valid (c : Config) := c == cfg
private def keys : List UInt64 := [1,2,3]
private def slots : Window := fun i => if i ∈ keys then some (.ready cfg) else none
private def genesis : CommitInstall.Tip := ⟨1,⟨11,21⟩,none,true,none,none,none⟩
private def boot : State := ⟨1,noticeTip genesis,slots⟩
private def parent : VotePool.QC := ⟨⟨.commit,1,7,2,0,⟨12,22⟩⟩,[0,1,2],32⟩
private def child : VotePool.QC := ⟨⟨.commit,1,7,3,0,⟨13,23⟩⟩,[0,2,3],33⟩
private def firstTip := genesis.fromQC parent none
private def first := afterCommit boot genesis parent none
private def both := afterCommit first firstTip child none
private def live := prune both

private theorem bounded : Bounded boot := by
  refine checkedInitial (tip := noticeTip genesis) (slots := slots) (keys := keys) (count := 3) ?_ rfl
  intro i slot hit
  unfold slots at hit
  split at hit
  · assumption
  · contradiction

private theorem installed : Run boot [] first [parent] 0 :=
  Run.commit .beginRun genesis parent none cfg rfl rfl rfl rfl

private theorem delayed : Run first [parent] live [parent,child] 0 :=
  (Run.commit .beginRun firstTip child none cfg rfl rfl rfl rfl).enter

private def headers : Headers :=
  ⟨fun i => if i = 13 then 3 else 2, id, fun _ => cfg.epoch.id⟩
private def appliedParent : AppliedNotice.Event := ⟨2,12,12,.continuation (.ready cfg)⟩
private def appliedChild : AppliedNotice.Event := ⟨3,13,13,.continuation (.ready cfg)⟩
private def changes : List (UInt64 × Slot) := [(4,.ready cfg)]
private def advancedState := publish live appliedParent (some changes)

/-- No notice has arrived. Pruning removes the genesis slot but keeps the
parent, and there is still no configuration admitting a third install. -/
private theorem parentFront :
    Run boot [] live [parent,child] 0 ∧
    live.slots 1 = none ∧ live.slots 2 = some (.ready cfg) ∧
    live.tip = ⟨3,13,some 12⟩ ∧ live.slots 4 = none ∧
    consume headers valid live appliedParent = some changes := by
  obtain ⟨_,_,anchor,_,trace⟩ := Run.headAfter (qc := parent) (boot := boot)
    .beginRun rfl bounded genesis none cfg rfl rfl rfl rfl rfl delayed
  refine ⟨trace,rfl,rfl,rfl,(trace.bounded bounded).noThird 4 (by decide),?_⟩
  exact accepted.mpr ⟨rfl,rfl,rfl,anchor.accepts rfl rfl,rfl⟩

/-- An early child and a different parent hash both fail. The alternate
header agrees with its event on height and hash, isolating the tip check. -/
private theorem rejected :
    consume headers valid live appliedChild = none ∧
    consume headers valid live {appliedParent with header := 99,blockHash := 99} = none :=
  ⟨rfl,rfl⟩

/-- The child was installed with one older result outstanding. Only the
parent is consumed. Height four opens, the duplicate fails and the child
is now eligible at the front of the surviving queue. -/
private theorem childFront :
    Run boot [] advancedState [child] 1 ∧ advancedState.applied = 2 ∧
    advancedState.slots 4 = some (.ready cfg) ∧
    consume headers valid advancedState appliedParent = none ∧
    LiveTip (firstTip.fromQC child none) advancedState.tip ∧
    consume headers valid advancedState appliedChild = some [(5,.ready cfg)] := by
  obtain ⟨_,_,_,_,_,ok⟩ := parentFront
  have later : Run both [parent,child] advancedState [child] 1 :=
    Run.applyNotice (Run.enter .beginRun) headers valid appliedParent changes rfl rfl ok
  obtain ⟨_,_,anchor,_,trace⟩ := installed.headAfter (qc := child)
    rfl bounded firstTip none cfg rfl rfl rfl rfl rfl later
  have refused := duplicate ok
  rw [ok] at refused
  exact ⟨trace,rfl,rfl,refused,anchor,rfl⟩

end Sumeragi.TipWindow.Controls
