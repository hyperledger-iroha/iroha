import FastpqBundleWork

/-! Replay the two Rust counter tests, then check every overflow position
and the work loop at the public-transfer cap. Synthetic counter vectors
exercise arithmetic independently of proof admission. -/
-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn deep_work_mapping_retains_exact_counts_and_rejects_underflow(
-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn successful_result_accessors_and_work_addition_preserve_every_counter(
namespace Fastpq.Security.BundleWorkReplay
open BundleWork

private def synthetic : VerifierReport.Work := ⟨506351,1,540,5433,5983,10,30920,385,128⟩

private def rustCases : IO Unit := do
  let expected : Counters := ⟨506351,1,77,77,386,5433,1,1⟩
  unless fromDeep synthetic == some expected do throw (IO.userError "wrong DEEP projection")
  for n in [0,127,153] do
    unless (fromDeep {synthetic with leaves := n}).isNone do
      throw (IO.userError s!"accepted leaf count {n}")
  unless fromDeep {synthetic with leaves := 154} == some {expected with friLeaves := 0} do
    throw (IO.userError "subtraction boundary")
  let c : Counters := ⟨1,2,3,4,5,6,7,8⟩
  let twice : Counters := ⟨2,4,6,8,10,12,14,16⟩
  unless addWork c c == some twice do throw (IO.userError "wrong sum")
  let late := {zero with terminalDegreeChecks := radix-1}
  unless (addWork twice late).isNone && committed twice late == twice do
    throw (IO.userError "terminal counter overflow committed")

private def overflowOrder : IO Unit := do
  let c : Counters := ⟨1,2,3,4,5,6,7,8⟩
  let fields : List Field :=
    [.proofBytes,.transcripts,.rowLeaves,.oracleLeaves,.friLeaves,.parentHashes,
      .airEvaluations,.terminalDegreeChecks]
  for target in fields do
    let before := put c (radix - get c target) target
    let .error (hit,tmp) := stage before c order | throw (IO.userError "missed overflow")
    unless hit == target && committed before c == before && (addWork before c).isNone do
      throw (IO.userError s!"overflow in {repr target}")
    for g in fields do
      let prior := (fields.takeWhile (· != target)).contains g
      let predicted := if prior then 2 * get c g else get before g
      unless get tmp g == predicted do
        throw (IO.userError s!"wrong temporary field {repr g} before {repr target}")
    let just := put c (radix - 1 - get c target) target
    let some out := addWork just c | throw (IO.userError "rejected exact maximum")
    unless get out target == radix - 1 do throw (IO.userError "wrong exact maximum")

private def loopCases : IO Unit := do
  let w := {synthetic with bytes := 500084}
  let roots := List.range 128
  let reports := roots.map (fun r => some (r,w))
  let expected : Counters := ⟨64010752,128,9856,9856,49408,695424,128,128⟩
  unless maxChildren == 128 && run reports == some ⟨expected,roots⟩ do
    throw (IO.userError "wrong full bundle count or row order")
  unless run [] == some initial do throw (IO.userError "empty prefix")
  let pre := [some (31,w),some (4,w),some (31,w)]
  unless run pre == some ⟨⟨1500252,3,231,231,1158,16299,3,3⟩,[31,4,31]⟩ do
    throw (IO.userError "wrong prefix or dropped duplicate root")
  for failed in [none,some (1,{w with leaves := 153}),some (1,{w with bytes := radix-1})] do
    unless (run (pre ++ failed::reports)).isNone do
      throw (IO.userError "failure after prefix produced a bundle")

private def validate : IO Unit := do
  rustCases
  overflowOrder
  loopCases
  IO.println "Bundle work projection, all eight overflow sites, prefixes and 128 children passed."

#eval validate

end Fastpq.Security.BundleWorkReplay
