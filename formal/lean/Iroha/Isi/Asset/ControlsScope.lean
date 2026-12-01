import Iroha.Isi.Asset.Controls

/-! A delegated change of the DAY field should preserve owner-governed WEEK limits.
The checked transition below uses only the control setter's pure authorization and preparation. -/
namespace Iroha.Isi.Asset.Controls

private def weeklyCap : Limit := ⟨.week,some 50⟩
private def dailyCap : Limit := ⟨.day,some 10⟩
private def weekUse : Usage := ⟨.week,0,40⟩
private def priorWeek (d : AssetDefId) : Record :=
  {definition := d,limits := [weeklyCap],usages := [weekUse]}

/-- For an authorized DAY-only change, canonical input with WEEK cap 50 and 40 already
used produces exactly one DAY limit, cap 10, and no remaining WEEK usage. -/
theorem delegated_day_scope_counterexample (w : World State) (owner delegate holder : AccountId)
    (d : AssetDefId) (token : Perm) (nonGenesis : w.fam.genesis = false)
    (ownerRow : w.fam.owner d = some owner) (distinct : owner ≠ delegate)
    (scope : scopedPerm w holder d (.limits [dailyCap]) = .ok token)
    (granted : holds w delegate token = true)
    (existsHolder : w.ledger.account holder = true)
    (prior : w.fam.raw holder = .ok (some [priorWeek d])) :
    (do let _ ← authority w (.limits [dailyCap]) delegate holder d
        prepare w holder d (.limits [dailyCap])) =
      .ok {definition := d,limits := [dailyCap],usages := [],updated := some w.fam.now} := by
  have shape : ownerShape w (.limits [dailyCap]) delegate d = .ok () := rfl
  have authorized : authority w (.limits [dailyCap]) delegate holder d = .ok () := by
    simp [authority,shape,ownerRow,lookup,nonGenesis,distinct,scope,granted,check,
      Bind.bind,Except.bind]
  have decoded : decodeStore (.ok (some [priorWeek d])) = .ok [priorWeek d] := by rfl
  have one : canonicalLimits [dailyCap] = .ok [dailyCap] := by
    simp [canonicalLimits,check,Bind.bind,Except.bind,Pure.pure,Except.pure,dailyCap]
  simp [authorized,prepare,existsHolder,prior,decoded,one,check,Bind.bind,Except.bind,
    Pure.pure,Except.pure]
  change (current [priorWeek d] d).definition = d ∧ _
  simp [current,priorWeek,weekUse,dailyCap]
  rfl

end Iroha.Isi.Asset.Controls
