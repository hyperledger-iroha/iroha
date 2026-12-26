import Sumeragi.LaneSafety
import Sumeragi.FourValidatorExample

/-! Two native CommitQCs and a separate global CommitQC with one silent validator
in each instance. The second lane carries work already present in the first. -/

namespace Sumeragi.Lanes.Example

open FourValidatorExample

private def round (x : Value) : Nat → Event
  | 0 => .prepare 0 x
  | 1 => .learn 0 x
  | 2 => .commit 0 x
  | _ => .idle

private def history (x : Value) : History committee where
  events p t := if p < 3 then round x t else .idle

private theorem signed (x : Value) (t : Nat) : Certified (history x) (round x t) :=
  ⟨quorum, fun _ member => ⟨t, by simp [history, participating.mp member]⟩⟩

private theorem rules (x : Value) : HonestRules (history x) where
  signing p _ := by
    intro t
    by_cases online : p < 3
    · match t with
      | 0 | 1 | 2 | _+3 =>
        simp [history, online, round, Signer.Allowed, Signer.before, Signer.update, Signer.rank]
    · simp [history, online, Signer.Allowed]
  learned p _ t v y event := by
    by_cases online : p < 3
    · match t with
      | 0 | 1 | 2 | _+3 =>
        simp [history, online, round] at event
        all_goals obtain ⟨rfl, rfl⟩ := event
        all_goals exact signed x 0
    · simp [history, online] at event
  justified p _ t w y event := by
    by_cases online : p < 3
    · match t with
      | 0 | 1 | 2 | _+3 => simp [history, online, round] at event
    · simp [history, online] at event

private def run (x : Value) : Chain.Execution where
  committee _ := committee
  history _ := history x
  rules _ := rules x

private def laneOne : Instance := ⟨1, 7⟩
private def laneTwo : Instance := ⟨2, 8⟩

private def ref (k : Instance) : Merge := ⟨k, 1, 1, ⟨k.lane, k.incarnation⟩⟩
private def rootValue : Value := ⟨13, 47⟩
private def initial : Frontiers := fun _ => 0

private def net : Network where
  root := run rootValue
  native k := run (ref k).tip
  record _ id := if id = 1 then some ⟨7, 2, 4⟩ else if id = 2 then some ⟨8, 2, 4⟩ else none
  maxMerge _ := 1
  proposal _ := ⟨[10], [ref laneOne, ref laneTwo]⟩
  batch k _ := if k = laneOne then some ⟨2, [20, 30]⟩ else some ⟨2, [30, 40]⟩
  admits _ _ _ _ := true
  work := id
  fits _ _ _ := true

private theorem frame (k : Instance) {f : Frontiers} (front : f k = 0)
    (live : net.record [] k.lane = some ⟨k.incarnation, 2, 4⟩) :
    Read net [] 3 f (ref k) ⟨k.incarnation, 2, 4⟩ [(ref k).tip] where
  live := live
  incarnation := rfl
  active := by exact Nat.lt_succ_self 2
  continues := by simp [ref, front]
  nonempty := by simp [ref]
  bounded := by simp [ref, net]
  size := rfl
  tip := rfl
  certified := ⟨[], front.symm, .next (signed (ref k).tip 2) .stop⟩

/-- The roots of two certified native prefixes are merged by the certified global
block. Direct, first-lane and second-lane inputs occur in canonical order and
the overlapping work appears exactly once. -/
theorem twoLanes :
    Replay net [] 3 initial [(rootValue, [10, 20, 30, 40])]
      (advance (advance initial (ref laneOne)) (ref laneTwo)) := by
  have first := frame laneOne (f := initial) rfl rfl
  have second := frame laneTwo (f := advance initial (ref laneOne)) rfl rfl
  have loads := Load.cons first (Load.cons second .nil)
  exact Replay.next (n := net) (past := []) (h := 3) (v := 0) (x := rootValue) (signed rootValue 2) (by decide) loads .stop

end Sumeragi.Lanes.Example
