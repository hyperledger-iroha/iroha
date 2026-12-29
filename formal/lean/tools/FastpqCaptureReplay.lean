import FastpqCapturePermit
import FastpqWriteProjection
import FastpqTapeInput

/-! Core's four-effect fixture. The first transfer identifies the two
global balance keys. A separate Rust trace supplies the initial balances,
physical mutation requests, comparison ranks and observed projections.
The tape supplies the intended writes. Run the four operations separately
and as a single plan with repeated keys, then emit the two row orders. -/
namespace Fastpq.Security.CaptureReplay
open CaptureLedger (World Mutation observe plan)
open WritePermits (WorldKey accepted)
open GrantLookup (Key)
open FundedTape (Tape)

private structure Keys where
  alice : Key
  bob : Key

/-- Ranks assigned by sorting the three physical keys in the Rust probe. -/
private def key (keys : Keys) : Nat → Option WorldKey
  | 0 => some (.balance keys.bob)
  | 1 => some (.balance keys.alice)
  | 2 => some (.supply keys.alice.definition)
  | _ => none

private def rank (keys : Keys) (k : WorldKey) : Nat :=
  if k = .balance keys.bob then 0 else
  if k = .balance keys.alice then 1 else
  if k = .supply keys.alice.definition then 2 else 3

private def units (n : Nat) := n * 10^28

private def parse (keys : Keys) (line : String) : Option (String × CaptureLedger.Row) := do
  let [tag,k,x,y] := line.splitOn "\t" | none
  return (tag,⟨← key keys (← k.toNat?),units (← x.toNat?),units (← y.toNat?)⟩)

private def group (records : List (String × CaptureLedger.Row)) (tag : String) :=
  (records.filter fun p => p.1 == tag).map Prod.snd

private def request (r : CaptureLedger.Row) : Option (Mutation × Bool) :=
  match r.key with
  | .balance k => some (.balance k (some r.after),true)
  | .supply d => some (.supply d r.after,true)
  | .retire _ => none

private def replay (keys : Keys) (w : World) (t : Tape)
    (writes sorted : List CaptureLedger.Row) : IO (List CaptureLedger.Row × List CaptureLedger.Row × World) := do
  let some changes := writes.mapM request | throw (IO.userError "unrecognized write")
  let some (seen,v) := observe w changes | throw (IO.userError "Core mutation failed")
  let expected := plan t
  let actual := seen.map (fun a => a.write)
  let order := WriteOrder.ordered (fun r : CaptureLedger.Row => rank keys r.key) expected
  let check := WriteProjection.check (rank keys) (CaptureLedger.project w) (CaptureLedger.project v)
  unless actual == writes && accepted expected seen && order == sorted && check expected do
    throw (IO.userError "physical writes, permit order or projections disagree")
  let a :: _ := seen | throw (IO.userError "empty write trace")
  if accepted expected (seen ++ [a]) || accepted expected seen.dropLast then
    throw (IO.userError "permit count mismatch accepted")
  for (act,i) in seen.zipIdx do
    let stale := {act.write with before := act.write.before + 1}
    let wrong := {act.write with after := act.write.after + 1}
    if accepted expected (seen.set i {act with applied := false}) ||
        accepted expected (seen.set i {act with write := stale}) ||
        accepted expected (seen.set i {act with write := wrong}) ||
        check (expected.set i stale) || check (expected.set i wrong) then
      throw (IO.userError "dropped permit or incorrect quantity accepted")
  return (actual,order,v)

private def emit (keys : Keys) (label : String) (r : CaptureLedger.Row) : IO Unit := do
  let tag ← match r.key with
    | .balance _ => pure "B"
    | .supply _ => pure "S"
    | .retire _ => throw (IO.userError "unexpected retirement")
  IO.println (String.intercalate "\t"
    [label,tag,toString (rank keys r.key),toString r.before,toString r.after])

/-- Isolate a clean callback. Usage counters are synthetic. The pending
commitment is computed from the original Core tape independently of the
newly stamped batch that must publish the next commitment. -/
private def scope (c : EffectContext.Context) (j : EffectJournal.Journal) :
    CaptureScope.Input :=
  let old := if j.count = 0 then none else some (CaptureStamp.commitment c j)
  let flags : CaptureScope.Flags := ⟨none,false,none,false,false⟩
  let n := if old.isSome then 1 else 0
  let parent : CaptureScope.View := ⟨CaptureScope.zero,fun _ => none,0,fun _ => none⟩
  let pending := {parent with count := n,commitment := fun h => if h = c.2.hash then old else none}
  let ready : CaptureScope.Journal := ⟨c.2.hash,old,n,none,CaptureStamp.commitment c j⟩
  let z := CaptureScope.zero
  let archive : CaptureScope.Archive := ⟨c.2.hash,[],z,z,z,z,z,z⟩
  ⟨false,.ready ready (.ok archive),false,none,flags,flags,none,parent,pending,
   false,false,0,false,false,false,false,true⟩

private def capture (keys : Keys) (w : World) (t : Tape) (writes : List CaptureLedger.Row) :
    IO World := do
  let c ← TapeInput.readContext
  let some file ← IO.getEnv "FASTPQ_CORE_JOURNAL" | throw (IO.userError "missing Core journal")
  let some line := ((← IO.FS.readFile file).trimAscii.toString.splitOn "\n").getLast?
    | throw (IO.userError "missing tape row")
  let ["tape",raw,frame,digest] := line.splitOn "\t" | throw (IO.userError "bad tape row")
  let mut inputs : List CaptureProducer.Input := []
  let mut j := EffectJournal.new (EffectContext.frame c)
  for (e,i) in t.zipIdx do
    let some acts := ((writes.drop (2*i)).take 2).mapM request | throw (IO.userError "bad actions")
    let source : CaptureStamp.Source := ⟨keys.alice.account,e.purpose,[e.op]⟩
    inputs := inputs ++ [⟨source,acts,none,scope c j⟩]
    let some next := EffectJournal.append EffectWire.frame j e | throw (IO.userError "bad prefix")
    j := next
  let make := fun xs => CaptureProducer.certify (view := CaptureProducer.inventory [keys.alice])
    c w false xs (CaptureProducer.covered _ _)
  let some cert := make inputs | throw (IO.userError "callback history refused")
  let p := cert.packet
  let start := CaptureStamp.start c (CaptureProducer.inventory [keys.alice] w) false
  let some projected := CapturePermit.execute c start p.batches
    | throw (IO.userError "MIR permit replay refused")
  unless EffectTape.body ⟨c,projected.effects⟩ == EffectTape.body p.data &&
      EffectJournal.digest projected.journal == EffectJournal.digest p.finalState.journal do
    throw (IO.userError "MIR permits changed the published result")
  let some first := p.batches.head? | throw (IO.userError "missing plan")
  let some (change,_) := first.actions.head? | throw (IO.userError "missing write")
  let dropped := {first with actions := first.actions.set 0 (change,false)}
  if (CapturePermit.execute c start (p.batches.set 0 dropped)).isSome then
    throw (IO.userError "MIR accepted an unacknowledged permit")
  let some stored := (CaptureArchive.files [p]).lookup c.2.hash | throw (IO.userError "absent tape")
  unless PaymentDigest.hex stored == raw do throw (IO.userError "archived body differs from Core")
  unless PaymentDigest.hex (EffectTape.frame p.data) == frame do
    throw (IO.userError "nominal frame differs from Core")
  unless PaymentDigest.hex (EffectJournal.digest p.finalState.journal).toList == digest do
    throw (IO.userError "published journal digest differs from Core")
  let first::second::rest := inputs | throw (IO.userError "missing second operation")
  let stale := {second with scope := first.scope}
  if (make (first::stale::rest)).isSome then
    throw (IO.userError "stale pending commitment accepted")
  return projected.ledger

private def run : IO Unit := do
  let t ← TapeInput.load
  let [a,b,c,d] := t | throw (IO.userError "expected four Core operations")
  let .transfer token alice other bob _ := a.op | throw (IO.userError "expected transfer")
  let keys : Keys := ⟨alice,bob⟩
  unless token == other && alice.definition == bob.definition && alice.account != bob.account &&
      alice.scope.isNone && bob.scope.isNone && (t.map fun e => e.ordinal.toNat) == [0,1,2,3] &&
      (t.all fun e => e.asset == a.asset && e.authority == FundedAuthority.digest alice.account) do
    throw (IO.userError "inconsistent capture identities")
  let .mint _ _ _ := b.op | throw (IO.userError "expected mint")
  let .burn _ _ _ := c.op | throw (IO.userError "expected burn")
  let .transfer _ _ lastToken _ _ := d.op | throw (IO.userError "expected final transfer")
  unless lastToken == token do throw (IO.userError "changed destination incarnation")
  let some path ← IO.getEnv "FASTPQ_CORE_PORTS" | throw (IO.userError "missing Core trace")
  let lines := (← IO.FS.readFile path).trimAscii.toString.splitOn "\n"
  let some records := lines.mapM (parse keys) | throw (IO.userError "invalid trace")
  let writes := group records "write"
  let singles := group records "sort1"
  let sorted := group records "sort4"
  let states := group records "state4"
  let [payer,recipient,supply] := states | throw (IO.userError "missing balances")
  unless records.length == 30 && writes.length == 8 && singles.length == 8 && sorted.length == 8 &&
      group records "state1" == states && states ==
        [⟨.balance alice,units 10,units 11⟩,⟨.balance bob,0,units 3⟩,
          ⟨.supply alice.definition,units 10,units 14⟩] do
    throw (IO.userError "unrecognized Core fixture")
  -- Bob has no physical record at the start. His first preimage is zero.
  let initial : World := ⟨fun k => if k = alice then some payer.before else none,
    fun id => if id = alice.definition then supply.before else 0,
    fun id => if id = alice.definition then some token else none⟩
  let mut world := initial
  for (e,i) in t.zipIdx do
    let (_,_,next) ← replay keys world [e] ((writes.drop (2*i)).take 2)
      ((singles.drop (2*i)).take 2)
    world := next
  let (actual,order,whole) ← replay keys initial t writes sorted
  let published ← capture keys initial t writes
  for v in [world,whole,published] do
    unless v.balances alice == some payer.after && v.balances bob == some recipient.after &&
        v.supply alice.definition == supply.after && v.token alice.definition == some token do
      throw (IO.userError "final Core balances or asset identity disagree")
  for r in actual do emit keys "write" r
  for r in order do emit keys "sort" r

#eval run
end Fastpq.Security.CaptureReplay
