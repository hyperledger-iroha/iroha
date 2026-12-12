import Iroha.Isi.Privacy.ManagedStatement
import Iroha.Isi.Privacy.Bridge

namespace Iroha.Isi.Privacy.Managed.Submit
open Snapshot

structure Spent where
  digest : Nat
  batch : Batch
  deriving DecidableEq

structure State where
  common : Submission.State
  pool : Tables
  /-- Key-image namespace for FCMP++, nullifier namespace for IVM and PQ-MASP. -/
  spent : RootGroup → Nat → Option Spent
  bridge : Bridge.State
  inputSlots : Nat
  outputSlots : Nat

def bridgeLens : Lens State Bridge.State where
  get := State.bridge
  put s v := {s with bridge := v}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def fresh (c : Evidence) (x : Statement) (v : View) (s : State) : List (Bool × Err) :=
  let ins := x.inputs
  let outs := (x.outputs c).map Prod.fst
  ins.zipIdx.flatMap (fun (n,i) =>
    let old := s.spent x.group n
    [(n != 0 && !(ins.take i).contains n,.malformed),
     (old.all (fun r => r.digest == v.config.digest && r.batch.valid x.group.protocol),.policy),
     (old.isNone,.alreadyExists)]) ++
  outs.zipIdx.flatMap (fun (n,i) =>
    [(n != 0 && !(outs.take i).contains n,.malformed), (!v.rows.any (·.key == n),.alreadyExists)])

def inputChecks (c : Evidence) (a : AccountId) (x : Statement) (v : View) (w : World State) :=
  let old := v.head.latest
  let bound := match x.body with
    | .fcmp l p .. => x.epoch != old.epoch || match v.config.accumulator with
      | .fcmp f => f.rootLayers == l && f.point == p
      | _ => false
    | .ivm _ _ n _ | .masp _ _ n => n.boundEpoch == x.epoch
  let reserve := v.config.bootstrap.reserve
  let directional := match x.body with | .ivm _ _ _ val => val.direction != .balanced | _ => false
  [(x.asset == v.config.bootstrap.asset,.policy),((w.ledger.spec x.asset).isSome,.notFound),
   (v.history.any (·.toLink == old.toLink),.policy),
   (v.history.any (·.toLink == x.anchor c),.policy), (bound,.policy),
   (reserve.all (fun r => w.ledger.account r.account),.notFound),
   (!directional || reserve.any (fun r => a != r.account),.unauthorized)] ++ fresh c x v w.fam

def batch (c : Evidence) (e : Submission.Envelope Statement) (s : State) : Batch :=
  ⟨e.statementDigest,s.common.ctx.height,s.common.budget.txActions,e.statement.inputs.length,
   (e.statement.outputs c).length⟩

def outputRows (c : Evidence) (e : Submission.Envelope Statement) (v : View) (s : State) : List Item :=
  (e.statement.outputs c).zipIdx.map fun ((key,tuple),i) =>
    ⟨key,tuple,v.config.digest,v.rows.length+i,.verified (v.head.latest.epoch+1) i (batch c e s)⟩

/-- Rebuild the successor from the same entire ordered row set authenticated by load.
No membership anchor participates in appending to the mutation head. -/
def successor (c : Evidence) (e : Submission.Envelope Statement) (v : View) (s : State) :=
  restored c.tree e.statement.group (v.rows ++ outputRows c e v s)

def nativeChecks (c : Evidence) (e : Submission.Envelope Statement) (v : View) (s : State) :=
  let x := e.statement
  let g := x.group
  let f := successor c e v s
  let reserve := v.config.bootstrap.reserve
  [(f.isSome && decide (v.head.latest.epoch < u64Max),Err.verification),
   (match x.body with
    | .ivm _ _ _ b => s.bridge.route.admits ⟨⟨0⟩,x.asset,b.scope⟩
    | _ => true,.policy)] ++
  Submission.verifierChecks g.protocol c.common e s.common (activeLimits s.common x c) (fields c e s.common) ++
  [(encryptedBindings c x,.verification),
   (c.verifies e (s.common.genesis.getD 0) s.common.consensus.current,.verification),
   (f.any (fun z => z.historyRoot c.tree != v.head.latest.root && z.historyRoot c.tree != 0),.policy),
   (match x.body with
    | .ivm _ _ _ b => reserve.any (fun r => r.scope == b.scope)
    | _ => reserve.isNone,.policy),
   ((batch c e s).valid g.protocol,.policy),
   (sizeBound v.config (v.head.latest.epoch+1) (v.rows.length+(x.outputs c).length),.arithmetic),
   (g.protocol == .fcmp || decide (x.inputs.length ≤ s.inputSlots ∧ (x.outputs c).length ≤ s.outputSlots),.arithmetic),
   (decide (v.rows.length + (x.outputs c).length ≤ u64Max),.arithmetic),
   (s.common.consensus.retention != 0,.policy),
   (decide (min (v.history.length+1) s.common.consensus.retention ≤ u32Max),.arithmetic)]

def bridgeTransfer (a : AccountId) (x : Statement) (v : View) : Option Reserve.Transfer := do
  let .ivm _ _ _ val := x.body | none
  let r ← v.config.bootstrap.reserve
  let k := {r with account := a}
  let owner : Pools.Owner := ⟨x.group,v.config.digest⟩
  let amount := val.amount * 10^maxScale
  match val.direction with
  | .balanced => none
  | .intoPool => some ⟨k,r,amount,owner,.deposit⟩
  | .outOfPool => some ⟨r,k,amount,owner,.withdraw⟩

def save (c : Evidence) (e : Submission.Envelope Statement) (v : View) (f : Frontier) (s : State) : State :=
  let x := e.statement
  let g := x.group
  let epoch := v.head.latest.epoch+1
  let b := batch c e s
  let cf := {v.config with accumulator := f,epoch}
  let r : Root := ⟨⟨epoch,f.historyRoot c.tree⟩,cf.digest,g.protocol,.verified v.head.latest.toLink b⟩
  let n := v.history.length+1 - s.common.consensus.retention
  let anchor := ((v.history.take n).getLast?.map Root.toLink).orElse (fun _ => v.head.anchor)
  let history := (v.history ++ [r]).drop n
  let head := ⟨r,history.length,anchor⟩
  let items := v.rows ++ outputRows c e v s
  let t := s.pool
  {s with
    common := Submission.charge s.common ((c.common.frame e).getD 0)
    pool := {t with config := putRow t.config g (some cf), heads := putRow t.heads g (some head),
                    history := putRow t.history g history,
                    notes := if g.protocol == .fcmp then t.notes else putRow t.notes g items,
                    fcmp := if g.protocol == .fcmp then putRow t.fcmp g items else t.fcmp}
    spent := putRow s.spent g (fun n => if x.inputs.contains n then some ⟨cf.digest,b⟩ else s.spent g n)}

def pay (c : Evidence) (a : AccountId) (e : Submission.Envelope Statement) (v : View) : Prog State Unit :=
  match bridgeTransfer a e.statement v with
  | none => pure ()
  | some t => (Bridge.exec c.tree.reserveDigest a e.statementDigest t).lift bridgeLens

/-- Stage common admission, restore and verify, run any public transfer, then persist the exact
private successor. The budget/intent fields are disjoint from the asset lens. -/
def run (role : Protocol) (c : Evidence) (a : AccountId) (e : Submission.Envelope Statement) : Prog State Unit := do
  let w ← view
  checkAll (Submission.preflight role c.common a e w.fam.common)
  require (e.statement.group.protocol == role) .malformed
  let v ← expect (load c.tree w.fam.pool e.statement.group w.fam.common.consensus.current.retainedRootCount) .policy
  checkAll (inputChecks c a e.statement v w ++ nativeChecks c e v w.fam)
  let f ← expect (successor c e v w.fam) .verification
  pay c a e v
  modifyFam (save c e v f)

def Admitted (role : Protocol) (c : Evidence) (a : AccountId) (e : Submission.Envelope Statement)
    (w w' : World State) : Prop :=
  (∀ g ∈ Submission.preflight role c.common a e w.fam.common, g.1 = true) ∧
  e.statement.group.protocol = role ∧ ∃ v,
  load c.tree w.fam.pool e.statement.group w.fam.common.consensus.current.retainedRootCount = some v ∧
  (∀ g ∈ inputChecks c a e.statement v w ++ nativeChecks c e v w.fam, g.1 = true) ∧ ∃ f,
  successor c e v w.fam = some f ∧ ∃ mid, (pay c a e v).run w = .ok ((),mid) ∧
  w' = {mid with fam := save c e v f mid.fam}

theorem ok_iff (role c a e) (w w' : World State) :
    (run role c a e).run w = .ok ((),w') ↔ Admitted role c a e w w' := by
  unfold Admitted
  isi_ok [run,checkAll_ok]
  have unitWitness (P : Unit → Prop) : (∃ u, P u) ↔ P () := by
    constructor
    · rintro ⟨⟨⟩,h⟩; exact h
    · intro h; exact ⟨(),h⟩
  simp [unitWitness]

theorem withinPay (c a e v) : (pay c a e v).Within Effects.transfers := by
  unfold pay
  split
  · exact .pure _
  · exact .lift _ (Bridge.effects_bounded _ _ _ _)

theorem withinFamily (role c a e) : (run role c a e).Within Effects.transfers := by
  unfold run
  effects [checkAll_within,withinPay]

theorem authorized (h : (run role c a e).run w = .ok ((),w')) :
    ∃ b src, w.fam.common.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
    a = src.signer ∧ w.fam.common.directIndex = some src.instructionIndex := by
  apply Submission.bound_source
  exact ((ok_iff ..).1 h).1 (Submission.bound w.fam.common a e.ctx.intent (c.common.signedHash e),.unauthorized)
    (by simp [Submission.preflight])

theorem conservation (h : (run role c a e).run w = .ok ((),w')) : w'.ledger.supply = w.ledger.supply :=
  (withinFamily role c a e).supply_eq rfl rfl rfl h

theorem spent_after (h : (run role c a e).run w = .ok ((),w')) {n} (member : n ∈ e.statement.inputs) :
    (w'.fam.spent e.statement.group n).isSome := by
  obtain ⟨_,_,v,_,_,f,_,mid,_,rfl⟩ := (ok_iff ..).mp h
  simp [save,putRow,member]

theorem anchor_retained (h : (run role c a e).run w = .ok ((),w')) :
    ∃ v, load c.tree w.fam.pool e.statement.group w.fam.common.consensus.current.retainedRootCount = some v ∧
    v.history.any (·.toLink == e.statement.anchor c) = true := by
  obtain ⟨_,_,v,hv,hg,_⟩ := (ok_iff ..).mp h
  exact ⟨v,hv,hg (_,Err.policy) (by simp [inputChecks])⟩

end Iroha.Isi.Privacy.Managed.Submit
