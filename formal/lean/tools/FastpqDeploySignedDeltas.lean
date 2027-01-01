import FastpqDeployLedgerWitness

/-! Read an ordinary transfer's instruction quantity and both sorted balance
changes directly from the signed transaction and submitted statement bodies.
The reader uses the ordinal to distinguish repeated keys. For an admitted
run, the proof derives the balance equations and agreement with the
registered handler from the decoded amounts. -/
namespace Fastpq.Security.DeploySignedDeltas
open NoritoProof (Bytes)
open QuantityWords (Digit Units)
open TransferWire (splitField split_append split_single load)
open DecoderRefinement (little writeLE)
open DeployLedgerExecution (Result Published Authorized)
open IteratorExecution (Request)
open AuthenticatedExecution (Evidence)
open FieldRealization FixedAirInputs
set_option maxHeartbeats 1000000
set_option maxRecDepth 8192

private def narrow (n : Nat) (m : Nat) : Fin (m+1) :=
  ⟨n % (m+1), Nat.mod_lt _ (Nat.succ_pos _)⟩

private theorem narrow_val {m : Nat} (d : Fin (m+1)) : narrow d.val m = d :=
  Fin.ext (Nat.mod_eq_of_lt d.isLt)

private def limbs : Nat → Bytes → List Digit
  | 0, _ => []
  | n+1, raw =>
    let h := splitField raw
    narrow (little h.1) 4294967295 :: limbs n h.2

private theorem count (n : Nat) (raw : Bytes) : (limbs n raw).length = n := by
  induction n generalizing raw with
  | zero => rfl
  | succ n ih => rw [limbs,List.length_cons,ih]

private theorem limbs_eq (xs : List Digit) :
    limbs xs.length (FundedLeaf.words xs) = xs := by
  induction xs with
  | nil => rfl
  | cons d xs ih =>
    change limbs (xs.length+1) (StatementBinding.field (writeLE 4 d.val) ++
      FundedLeaf.words xs) = _
    rw [limbs,split_append]
    change narrow (little (writeLE 4 d.val)) 4294967295 :: limbs xs.length (FundedLeaf.words xs) = _
    rw [load _ _ d.isLt,narrow_val,ih]

private def project (raw : Bytes) : Units :=
  let scale := splitField (raw.drop 40)
  let w := (splitField scale.2).1
  ⟨limbs 19 w,count 19 w,narrow (little scale.1) 28⟩

private theorem project_eq (u : Units) : project (FundedLeaf.quantity u) = u := by
  have scale : u.scale.val < 256^4 := by omega
  have digits : limbs 19 (FundedLeaf.words u.limbs) = u.limbs := by
    rw [← u.width,limbs_eq]
  simp only [project,FundedLeaf.quantity,EffectContext.inner (s := FundedLeaf.schema) (by rfl),
    FundedLeaf.body,StatementBinding.word,split_append,split_single,load _ _ scale]
  exact (Units.mk.injEq ..).mpr ⟨digits,narrow_val _⟩

/-- Accept exactly a canonical 19-limb frame and return units of 10⁻²⁸. -/
def readQuantity (raw : Bytes) : Option Nat := do
  guard (raw.length = 141)
  let u := project raw
  guard (raw = FundedLeaf.quantity u)
  return TransferBridge.amount u

theorem readQuantity_eq (u : Units) :
    readQuantity (FundedLeaf.quantity u) = some (TransferBridge.amount u) := by
  simp [readQuantity,FundedLeaf.width,project_eq,guard]

theorem readQuantity_iff {raw n} : readQuantity raw = some n ↔
    ∃ u, raw = FundedLeaf.quantity u ∧ TransferBridge.amount u = n := by
  constructor
  · intro h
    by_cases same : raw = FundedLeaf.quantity (project raw)
    · exact ⟨project raw,same,Option.some.inj ((readQuantity_eq _).symm.trans
        ((congrArg readQuantity same.symm).trans h))⟩
    · by_cases width : raw.length = 141 <;> simp [readQuantity,guard,same,width] at h <;> cases h
  · rintro ⟨u,rfl,rfl⟩
    exact readQuantity_eq u

/-- Project the transfer decimal from an envelope. Full payload admission and
signature checks remain in the original ledger execution. -/
def signedQuantity (raw : Bytes) : Option Nat := do
  let envelope ← SignedWire.decode raw
  let value ← SignedAmount.payload envelope.payload
  TransferWire.quantity value

structure Change where
  index : Nat
  row : TransitionWire.Transition
  before : Nat
  afterValue : Nat
  deriving DecidableEq, Repr

structure Deltas where
  quantity : Nat
  debit : Change
  credit : Change
  deriving DecidableEq, Repr

def readLeg (s : TransitionStatement.Statement) (ordinal : Nat) (leg : Fin 2) :
    Option Change := do
  let j := TransitionRows.position s.tape.effects ordinal leg
  let row ← s.transitions[j]?
  guard (row.operation = .transfer)
  let x ← readQuantity row.pre
  let y ← readQuantity row.post
  return ⟨j,row,x,y⟩

/-- Read both legs even if the normalized quantity or key is repeated. -/
def read (signed statement : Bytes) (ordinal : Nat) : Option Deltas := do
  let q ← signedQuantity signed
  let s ← TransitionStatement.read statement
  let debit ← readLeg s ordinal 0
  let credit ← readLeg s ordinal 1
  return ⟨q,debit,credit⟩

/-- A row at its exact occurrence in the submitted payload, with its
decoded balances and its update in the candidate's fixed statement. -/
structure Posted (q : Request) (z : Result) (leg : Fin 2) (x : Change) : Prop where
  location : x.index = TransitionRows.position z.snapshot.data.effects q.ctx.ordinal.toNat leg
  bytes : q.data.rows[x.index]? = some (TransitionWire.body x.row)
  operation : x.row.operation = .transfer
  pre : readQuantity x.row.pre = some x.before
  post : readQuantity x.row.post = some x.afterValue
  initial : x.before =
    TransferBridge.amount (TransitionRows.side z.recd.output.entry leg).before
  final : x.afterValue =
    TransferBridge.amount (TransitionRows.side z.recd.output.entry leg).afterValue
  update : TransitionRows.update x.row (TransitionRows.side z.recd.output.entry leg).path =
    q.candidate.source.fixed.statement.updates leg

private theorem chosen {q : Request} {z : Result} {b : FundedOrigin.Choice}
    (exactData : TransitionReceipt.Exact q z.snapshot.data z.product)
    (selected : TransitionReceipt.Selected q z.snapshot.data z.product b)
    (ordinal : b.effect.ordinal = q.ctx.ordinal) (entry : b.entry = z.recd.output.entry)
    (kind : b.effect.op.kind = .transfer) (leg : Fin 2) :
    ∃ x, readLeg (TransitionMaterial.build q.offered z.snapshot.data z.product)
      q.ctx.ordinal.toNat leg = some x ∧ Posted q z leg x := by
  let u := z.recd.output.entry
  let t := TransitionRows.transition b.effect u leg
  let j := TransitionRows.position z.snapshot.data.effects q.ctx.ordinal.toNat leg
  let side := TransitionRows.side u leg
  have op : t.operation = .transfer := by
    change TransitionWire.operation b.effect.op.kind = _
    rw [kind]; rfl
  obtain ⟨_,hit,update⟩ := selected.2.2.2.2 leg
  rw [hit,Option.map_some,Option.some.injEq,entry] at update
  rw [ordinal,entry] at hit
  have pre : readQuantity t.pre = some (TransferBridge.amount side.before) := readQuantity_eq _
  have post : readQuantity t.post = some (TransferBridge.amount side.afterValue) :=
    readQuantity_eq _
  refine ⟨⟨j,t,TransferBridge.amount side.before,TransferBridge.amount side.afterValue⟩,
    ?_,⟨rfl,?_,op,pre,post,rfl,rfl,update⟩⟩
  · let s := TransitionMaterial.build q.offered z.snapshot.data z.product
    change s.transitions[TransitionRows.position s.tape.effects q.ctx.ordinal.toNat leg]? =
      some t at hit
    change readLeg s q.ctx.ordinal.toNat leg = _
    simp only [readLeg,hit,op,pre,post,Option.bind_eq_bind,Option.bind_some,guard,
      ite_true,Option.pure_def]
    rfl
  · rw [exactData.offered]
    change (((TransitionMaterial.build q.offered z.snapshot.data z.product).transitions.map
      TransitionWire.body)[j]?) = _
    rw [List.getElem?_map,hit]
    rfl

private theorem signed {q : Request} {z : Result} {cost : FundedTape.Limits}
    {b : FundedOrigin.Choice} {d : Evidence}
    (check : FundedBinding.Checked (DeployLedgerExecution.base q z) z.snapshot.data.effects cost b)
    (link : SignedAmount.Bound (DeployLedgerExecution.base q z) b z.recd d) :
    signedQuantity q.signedBytes = some d.action.quantity := by
  obtain ⟨env,wire,payload,_,_⟩ := link.wire
  have valid := EffectWire.valid (check.inputs _ (List.mem_of_getElem? check.effect))
  change SignedWire.decode q.signedBytes = some env at wire
  simp only [signedQuantity,wire,Option.bind_eq_bind,Option.bind_some,← payload,link.signed,
    ← link.canonical,EffectQuantity.quantity valid.1,link.quantity]

structure Matched (q : Request) (z : Result) (d : Evidence) (x : Deltas) : Prop where
  amount : x.quantity = d.action.quantity
  positive : 0 < x.quantity
  first : Posted q z 0 x.debit
  second : Posted q z 1 x.credit
  distinct : x.debit.index ≠ x.credit.index
  beforeSource : x.debit.before = z.recd.plan.delta.beforeSource
  afterSource : x.debit.afterValue = z.recd.plan.delta.afterSource
  beforeDestination : x.credit.before = z.recd.plan.delta.beforeDestination
  afterDestination : x.credit.afterValue = z.recd.plan.delta.afterDestination
  debit : Iroha.checkedSub x.debit.before x.quantity = some x.debit.afterValue
  credit : Iroha.checkedAdd x.credit.before x.quantity = some x.credit.afterValue
  self : z.recd.plan.source = z.recd.plan.destination →
    x.credit.before = x.debit.afterValue ∧ x.credit.afterValue = x.debit.before

def Bound (q : Request) (z : Result) (d : Evidence) : Prop :=
  ∃ x, read q.signedBytes (EffectFrame.payload q.data) q.ctx.ordinal.toNat = some x ∧
    Matched q z d x

theorem bound {v : Verifier.Profile Base Extension} {h : StatementVerifier.Program}
    {q : Request} {cost : FundedTape.Limits} {z : Result} {d : Evidence}
    (pub : Published q cost z d) (auth : Authorized v h q cost z d) : Bound q z d := by
  obtain ⟨_,_,_,_,stmt,b,select,_,entry,_,_,link,choice⟩ := pub
  have check := FundedBinding.checked select
  have amount := signed (q := q) (z := z) check link
  have kind : b.effect.op.kind = .transfer := by
    obtain ⟨_,_,_,_,hop,_,_⟩ := check.transfer
    rw [hop]; rfl
  obtain ⟨l,left,first⟩ := chosen (q := q) (z := z) stmt choice link.ordinal entry kind 0
  obtain ⟨r,right,second⟩ := chosen (q := q) (z := z) stmt choice link.ordinal entry kind 1
  have distinct : l.index ≠ r.index := by
    rw [first.location,second.location]
    intro eq
    have hit : z.snapshot.data.effects[q.ctx.ordinal.toNat]? = some b.effect := check.effect
    exact (by decide : (0 : Fin 2) ≠ 1) ((TransitionRows.distinct hit hit 0 1).mp eq).2
  obtain ⟨_,_,_,_,_,_,_,ready,_,_,⟨_,_,run⟩,_,_⟩ := auth
  obtain ⟨_,aa,ab,ba,bb⟩ := ready.values
  have a : l.before = z.recd.plan.delta.beforeSource := first.initial.trans aa
  have a' : l.afterValue = z.recd.plan.delta.afterSource := first.final.trans ab
  have c : r.before = z.recd.plan.delta.beforeDestination := second.initial.trans ba
  have c' : r.afterValue = z.recd.plan.delta.afterDestination := second.final.trans bb
  obtain ⟨_,sub,seq,add⟩ := run.equations
  have debit : Iroha.checkedSub l.before d.action.quantity = some l.afterValue := by
    rw [a,a']; exact sub
  have credit : Iroha.checkedAdd r.before d.action.quantity = some r.afterValue := by
    rw [c,c']; exact add
  refine ⟨⟨d.action.quantity,l,r⟩,?_,
    ⟨rfl,run.positive,first,second,distinct,a,a',c,c',debit,credit,?_⟩⟩
  · simp only [read,amount,stmt.parsed,Option.bind_eq_bind,Option.bind_some,left,right,
      Option.pure_def]
  · intro same
    simp only [same,↓reduceIte] at seq
    have next : r.before = l.afterValue := c.trans (seq.trans a'.symm)
    have diff := Iroha.checkedSub_eq_some.mp debit
    have sum := Iroha.checkedAdd_eq_some.mp credit
    exact ⟨next,show r.afterValue = l.before by omega⟩

#print axioms readQuantity_eq
#print axioms readQuantity_iff
#print axioms bound
end Fastpq.Security.DeploySignedDeltas
