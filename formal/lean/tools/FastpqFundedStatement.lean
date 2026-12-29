import FastpqFundedSelection
import FastpqFundedUnits

/-! Generate the selected entry's quantities, addresses and leaf function.
Other keys participate in the same allocation, including non-balance keys.
The registry incarnation, other keys and common scale are supplied by the
entry census. Remaining source facts and roots come from the caller.
TODO: extract the census, normalized rows and order from the original tape,
and connect the allocation model to the compiled funded preparer. -/
namespace Fastpq.Security.FundedStatement
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open GrantLookup (Key)
open FundedIntervals (Table)
open FundedDictionary (dictionary commitment locate build)
open FundedUnits (normalize exact_value)
open EffectSelection (amount)
open EffectExecution (Entry)
open IteratorExecution (Request)
set_option maxHeartbeats 1300000
set_option maxRecDepth 8192

structure Census where
  incarnation : Hash
  otherKeys : List Bytes
  scale : Fin 29
  maxKeys : Nat
  maxSteps : Nat

structure Input where
  left : Key
  right : Key
  quantity : Nat
  debitBefore : Nat
  debitAfter : Nat
  creditBefore : Nat
  creditAfter : Nat

structure Output where
  table : Table
  entry : Entry

def identifier (c : Census) := StatementBinding.name c.incarnation.toList

def keys (c : Census) (x : Input) :=
  PortKey.encode c.incarnation x.left :: PortKey.encode c.incarnation x.right :: c.otherKeys

def prepare (c : Census) (x : Input) : Option Output := do
  let q ← normalize c.scale x.quantity
  let a ← normalize c.scale x.debitBefore
  let b ← normalize c.scale x.debitAfter
  let y ← normalize c.scale x.creditBefore
  let z ← normalize c.scale x.creditAfter
  let t ← build (keys c x) c.maxKeys c.maxSteps
  let p ← locate t (PortKey.encode c.incarnation x.left)
  let r ← locate t (PortKey.encode c.incarnation x.right)
  return ⟨t,⟨identifier c,.transfer,q,⟨p,a,b⟩,⟨r,y,z⟩⟩⟩

structure Ready (c : Census) (x : Input) (o : Output) : Prop where
  assigned : build (keys c x) c.maxKeys c.maxSteps = some o.table
  valid : FundedIntervals.Valid o.table
  debit : dictionary o.table c.incarnation o.entry.first.path = some x.left.project
  credit : dictionary o.table c.incarnation o.entry.second.path = some x.right.project
  aliasing : o.entry.first.path = o.entry.second.path ↔ x.left = x.right
  leftHash : ∀ u, commitment o.table o.entry.first.path u =
    FundedLeaf.commit (PortKey.encode c.incarnation x.left) u
  rightHash : ∀ u, commitment o.table o.entry.second.path u =
    FundedLeaf.commit (PortKey.encode c.incarnation x.right) u
  transfer : o.entry.kind = .transfer
  asset : o.entry.asset = identifier c
  values : amount o.entry.amount = x.quantity ∧
    amount o.entry.first.before = x.debitBefore ∧
    amount o.entry.first.afterValue = x.debitAfter ∧
    amount o.entry.second.before = x.creditBefore ∧
    amount o.entry.second.afterValue = x.creditAfter
  scales : o.entry.amount.scale = c.scale ∧ o.entry.first.before.scale = c.scale ∧
    o.entry.first.afterValue.scale = c.scale ∧ o.entry.second.before.scale = c.scale ∧
    o.entry.second.afterValue.scale = c.scale

theorem ready {c x o} (pass : prepare c x = some o) : Ready c x o := by
  obtain ⟨q,hq,h⟩ := Option.bind_eq_some_iff.mp pass
  obtain ⟨a,ha,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨b,hb,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨y,hy,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨z,hz,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨t,ht,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨p,hp,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨r,hr,h⟩ := Option.bind_eq_some_iff.mp h
  cases h
  have valid := (FundedDictionary.built ht).1
  obtain ⟨l,lf⟩ := FundedDictionary.resolved valid hp
  obtain ⟨m,mf⟩ := FundedDictionary.resolved valid hr
  refine ⟨ht,valid,l,m,?_,lf,mf,rfl,rfl,
    ⟨(exact_value hq).2,(exact_value ha).2,(exact_value hb).2,(exact_value hy).2,(exact_value hz).2⟩,
    ⟨(exact_value hq).1,(exact_value ha).1,(exact_value hb).1,(exact_value hy).1,(exact_value hz).1⟩⟩
  change p = r ↔ x.left = x.right
  constructor
  · rintro rfl
    exact GrantLookup.key_eq.mp (Option.some.inj (l.symm.trans m))
  · intro eq
    rw [eq] at hp
    exact Option.some.inj (hp.symm.trans hr)

/-- The gate reads the debit output when the credit shares its path. -/
def initial (e : Entry) : EffectExecution.State :=
  fun i => if i = e.first.path then e.first.before else e.second.before

def install (q : Request) (c : Census) (x : Input) (o : Output) : Request :=
  {q with ctx := {q.ctx with request := {q.ctx.request with
    source := x.left.project, destination := x.right.project,
    key := dictionary o.table c.incarnation, incarnation := identifier c,
    before := initial o.entry, entry := o.entry, hash := commitment o.table}}}

open FieldRealization FixedAirInputs
open ComputedPayment (budget)
open PaymentChildren (decoder)
noncomputable section

/-- In the submitted statement both pairs of limbs use the selected
incarnation and normalized quantities, even with repeated paths. -/
theorem leaves {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (calls : Oracle.Table)
    {q c x o cfg ptr tls state d} (gen : prepare c x = some o)
    (ok : ChargedSelection.execute v p h raw f (decoder (budget cfg) ptr tls)
      (install q c x o) calls = some (d,state)) :
    let u := q.candidate.source.fixed.statement.updates
    let a := FundedLeaf.commit (PortKey.encode c.incarnation x.left)
    let b := FundedLeaf.commit (PortKey.encode c.incarnation x.right)
    (u 0).path = o.entry.first.path ∧ (u 1).path = o.entry.second.path ∧
    (u 0).oldLeaf = a o.entry.first.before ∧ (u 0).newLeaf = a o.entry.first.afterValue ∧
    (u 1).oldLeaf = b o.entry.second.before ∧ (u 1).newLeaf = b o.entry.second.afterValue := by
  have proof := ready gen
  have upd := (FundedSelection.observed v p h raw f calls ok).updates
  change q.candidate.source.fixed.statement.updates =
    EffectExecution.pair (commitment o.table) o.entry at upd
  dsimp only
  rw [upd]
  exact ⟨rfl,rfl,proof.leftHash _,proof.leftHash _,proof.rightHash _,proof.rightHash _⟩

end
end Fastpq.Security.FundedStatement
