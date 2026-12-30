import Iroha.Isi.Privacy.OrchardSnapshot
import Iroha.Isi.Privacy.Bridge
import Iroha.Isi.Privacy.Submission

/-! Orchard and Ironwood derive the successor from the current frontier even when a spend
authenticates an older retained anchor. The signer supplies or receives a directional public
leg in the pool's exact balance partition. -/
namespace Iroha.Isi.Privacy.Orchard

structure Action where
  nullifier : Nat
  randomizedKey : Nat
  commitment : Nat
  ephemeralKey : Nat
  encrypted : List UInt8
  outgoing : List UInt8
  valueCommitment : Nat

structure Statement where
  asset : AssetDefId
  scope : Scope
  pool : Nat
  anchor : Nat
  anchorEpoch : Nat
  actions : List Action
  direction : Option Reserve.Direction
  amount : Nat
  expiry : Nat

abbrev Envelope := Submission.Envelope Statement

structure Native extends Submission.Crypto Statement, Hashes where
  reserveHash : AssetKey → Option Nat
  nullifierCanonical : Nat → Bool
  /-- Native bundle framing, field/point decoding, authorization signatures and Halo2 proof.
  Both fixed protocol profiles bind the ordered public action data and consensus limits. -/
  verify : Pools.Kind → Envelope → Nat → Limits → Bool

structure State where
  runtime : Submission.State
  tables : Tables
  bridge : Bridge.State

def bridgeLens : Lens State Bridge.State where
  get := State.bridge
  put s b := {s with bridge := b}
  get_put := by intros; rfl
  put_get := by intros; rfl
  put_put := by intros; rfl

def statementChecks (p : Statement) (l : Limits) : List (Bool × Err) :=
  [(p.scope != .dataspace ⟨0⟩ && p.pool != 0 && p.anchor != 0 && p.anchorEpoch != 0 && p.expiry != 0, .malformed),
   (p.direction.isNone == (p.amount == 0) && decide (p.amount < 2^63), .malformed),
   (decide (0 < p.actions.length ∧ p.actions.length ≤ min 2 (min l.maxNullifiersPerAction l.maxCommitmentsPerAction)), .policy),
   (p.actions.all (fun a => a.encrypted.length == 580 && a.outgoing.length == 80) &&
      decide (p.actions.map Action.nullifier).Nodup && decide (p.actions.map Action.commitment).Nodup, .malformed)]

def previous (s : State) (k : Pools.Kind) (e : Envelope) := rowAt s.tables (group k e.statement.pool)
def next (c : Native) (s : State) (k : Pools.Kind) (e : Envelope) :=
  advance c.toHashes (previous s k e) (e.statement.actions.map Action.commitment)

def entry (c : Native) (s : State) (k : Pools.Kind) (e : Envelope) : Entry :=
  let r := previous s k e
  let n := (next c s k e).getD r
  ⟨n.epoch,n.root,.proof r.digest e.statementDigest s.runtime.ctx.height s.runtime.budget.txActions r.epoch r.root⟩

def head (c : Native) (s : State) (k : Pools.Kind) (e : Envelope) : Head :=
  let g := group k e.statement.pool
  let hist := s.tables.history g
  let n := hist.length + 1 - s.runtime.consensus.retention
  let old := (s.tables.heads g).getD default
  ⟨entry c s k e,((hist.take n).getLast?.map Entry.key).orElse (fun _ => old.anchor), old.count+1-n⟩

def guardSpent (c : Native) (t : Tables) (g : RootGroup) (d n : Nat) : List (Bool × Err) :=
  [(c.nullifierCanonical n, .malformed)] ++ match t.spent g n with
  | none => []
  | some (.verified origin statement height _) => [(origin != 0 && statement != 0 && height != 0 && origin == d, .policy),(false,.alreadyExists)]
  | some .other => [(false,.policy)]

def checks (k : Pools.Kind) (c : Native) (a : AccountId) (e : Envelope) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  let p := e.statement
  let g := group k p.pool
  let r := previous s k e
  let cap := s.runtime.consensus.retention
  Submission.preflight k.protocol c.toCrypto a e s.runtime ++
    snapChecks c.toHashes k p.pool s.runtime.consensus.current.retainedRootCount s.tables ++
    [(p.asset == r.reserve.definition, .policy), ((w.ledger.spec p.asset).isSome, .notFound),
     (w.ledger.account r.reserve.account, .notFound), (a != r.reserve.account || p.direction.isNone, .policy)] ++
    p.actions.flatMap (fun x => guardSpent c s.tables g r.digest x.nullifier) ++
    Submission.verifierChecks k.protocol c.toCrypto e s.runtime
      [(decide (p.actions.length ≤ (Submission.currentLimits s.runtime k.protocol).values.headD 0), .policy)]
      (statementChecks p s.runtime.consensus.current) ++
    [(p.scope == r.reserve.scope && retained s.tables g p.anchorEpoch p.anchor, .policy),
     (decide (s.runtime.ctx.height ≤ p.expiry), .policy), ((next c s k e).isSome, .policy),
     (c.verify k e (s.runtime.genesis.getD 0) s.runtime.consensus.current, .verification),
     ((p.actions.map Action.nullifier).all (fun n => (s.tables.spent g n).isNone), .alreadyExists),
     ((entry c s k e).valid, .policy), (cap != 0 && (s.tables.history g).all
        (fun h => decide (h.epoch < (entry c s k e).epoch)), .policy), ((head c s k e).valid, .policy)]

def transfer (k : Pools.Kind) (a : AccountId) (e : Envelope) (s : State) : Option Reserve.Transfer :=
  e.statement.direction.map fun d =>
    let r := previous s k e
    let user := {r.reserve with account := a}
    let endpoints := if d == .deposit then (user,r.reserve) else (r.reserve,user)
    ⟨endpoints.1,endpoints.2,e.statement.amount * 10^maxScale,⟨group k e.statement.pool,r.digest⟩,d⟩

def charged (c : Native) (e : Envelope) (s : State) :=
  {s with runtime := Submission.charge s.runtime ((c.frame e).getD 0)}

def updated (k : Pools.Kind) (c : Native) (e : Envelope) (s : State) : Tables :=
  let g := group k e.statement.pool
  let r := previous s k e
  let hist := s.tables.history g
  let spent := s.tables.spent g
  let ns := e.statement.actions.map Action.nullifier
  let record : Spent := .verified r.digest e.statementDigest s.runtime.ctx.height s.runtime.budget.txActions
  {row := putRow s.tables.row g (next c s k e)
   heads := putRow s.tables.heads g (some (head c s k e))
   history := putRow s.tables.history g (hist.drop (hist.length+1-s.runtime.consensus.retention) ++ [entry c s k e])
   spent := putRow s.tables.spent g (fun n => if ns.contains n then some record else spent n)}

def publicLeg (c : Native) (a : AccountId) (d : Nat) : Option Reserve.Transfer → Prog State Unit
  | none => pure ()
  | some t => (Bridge.exec c.reserveHash a d t).lift bridgeLens

def exec (k : Pools.Kind) (c : Native) (a : AccountId) (e : Envelope) : Prog State Unit := do
  let w ← view
  checkAll (checks k c a e w)
  setFam (charged c e w.fam)
  publicLeg c a e.statementDigest (transfer k a e w.fam)
  modifyFam fun s => {s with tables := updated k c e w.fam}

end Iroha.Isi.Privacy.Orchard
