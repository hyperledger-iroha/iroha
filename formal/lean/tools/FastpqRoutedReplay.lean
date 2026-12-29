import FastpqRoutedDebit

/-! Replay the same natural-number inputs as the isolated Rust selectors.
The only input file contains request and world data. Returned keys and
user checks are derived by RoutedDebit.run. -/
namespace Fastpq.Security.RoutedReplay
open ResolvedAuthority (Entry Hint Leg Policy Snapshot)
open TransferPolicy (Asset Permission World)

private def scope : Nat → Hint
  | 0 => none
  | n+1 => some (UInt64.ofNat n)

private def hint : Nat → Option Hint
  | 0 => none
  | n+1 => some (scope n)

private def snapshot (policy ambient : Nat) : Snapshot :=
  let kind : Option Policy := match policy with
    | 1 => some .global
    | 2 => some .restricted
    | 3 => some (.confined 1)
    | _ => none
  ⟨kind,scope ambient⟩

/-- A grant belongs to the debit subject. The transcript account gets
no implicit permission when the two are different. Even grant codes are
read from the subject's role and odd codes from the direct permission set. -/
private def world (subject owner grant custody : Nat) : World :=
  let token : Permission := if grant ≤ 2 then .definition 7
    else .asset ⟨owner,7,scope ((grant - 3) / 2)⟩
  let role := grant > 0 && grant % 2 == 0
  { privateFees := custody == 1
    custody := some (owner,7)
    direct := fun actor => if actor = subject then
      some (if grant % 2 = 1 then [token] else []) else none
    roles := fun actor => if actor == subject && role then [1] else []
    grants := fun id => if id == 1 && role then some [token] else none }

private def parse (row : List Nat) : Option (Leg × Entry × World) := do
  let [kind,actor,transcript,owner,requested,policy,ambient,first,common,route,
    admit,postPolicy,postAmbient,second,postRoute,bilateral,partition,genesis,
    preGrant,postGrant,preCustody,postCustody] := row | none
  guard (kind ≤ 4 && actor > 0 && transcript > 0 && owner > 0 && admit ≤ 2)
  guard ([policy,postPolicy,requested,ambient,postAmbient].all (· ≤ 3))
  guard (first ≤ 4 && second ≤ 4 && preGrant ≤ 10 && postGrant ≤ 10)
  guard ([common,route,postRoute,bilateral,partition,genesis,preCustody,postCustody].all (· ≤ 1))
  let entry : Entry := match kind with
    | 0 => .typed (.exactUser actor)
    | 1 => .typed (.genesis actor)
    | 2 => .typed .protocol
    | 3 => .userSource transcript
    | _ => .protocolAuthorized
  let permissions := world (if kind = 3 then transcript else actor) owner
  let leg : Leg := {
    ctx := ⟨permissions preGrant preCustody,genesis == 1,⟨owner,7,scope requested⟩,
      snapshot policy ambient⟩
    mode := if bilateral = 1 then .bilateral else .ambient
    common := common == 1
    route := route == 1
    first := hint first
    admit := fun _ => if admit = 0 then none else some (admit == 2)
    post := snapshot postPolicy postAmbient
    postRoute := postRoute == 1
    second := hint second
    partition := partition == 1 }
  return (leg,entry,permissions postGrant postCustody)

private def code (key : Asset) := (key.scope.map (fun d => d.toNat + 1)).getD 0

def replay : IO Unit := do
  let some path ← IO.getEnv "FASTPQ_ROUTED_ROWS"
    | throw (IO.userError "set FASTPQ_ROUTED_ROWS to the routed debit inputs")
  let lines ← IO.FS.lines path
  if lines.isEmpty then throw (IO.userError "empty routed debit inputs")
  for line in lines do
    let some row := (line.splitOn " ").mapM String.toNat?
      | throw (IO.userError "expected natural fields")
    let some (leg,entry,post) := parse row | throw (IO.userError "bad routed debit row")
    let (out,calls) := RoutedDebit.run leg entry post
    let matchesInput := fun (key : Asset) =>
      key.account == leg.ctx.event.account && key.definition == leg.ctx.event.definition
    unless out.all matchesInput && calls.all (fun c => matchesInput c.key) && calls.length ≤ 3 do
      throw (IO.userError "unexpected routed key or call count")
    let trace := calls.flatMap fun c => [c.actor,code c.key,c.post.toNat]
    let result := (out.map fun k => code k + 1).getD 0
    let fields := result :: (trace ++ List.replicate (9-trace.length) 0)
    IO.println (String.intercalate " " (fields.map toString))

end Fastpq.Security.RoutedReplay
#eval Fastpq.Security.RoutedReplay.replay
