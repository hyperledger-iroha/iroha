import Iroha.Isi.Amx.Balances
import Iroha.Isi.Asset.ControlsTypes
import Iroha.Isi.Asset.ControlsReceipt

/-! Retail settlement for the conserved-movement submodel. Rust queues a transcript and assigns
absolute balances to treasuries, then assigns the projected source balance once. Core's movement
represents those writes when the source wallet matches the selected physical balance, source and
treasury are distinct, all earning policies name that definition, and each checked amount fits
its spec. Outside this domain its movement is a different operation. The checks immediately
before `move` make this domain explicit. No Rust refinement theorem is asserted. -/

namespace Iroha.Isi.Asset.Maintenance

structure Reserve where
  stored : AssetKey
  protocol : Nat
  privateIvm : Bool
  pool : Option Nat
  program : Option Nat
  bootstrap : Nat

def reserved (key : AssetKey) (rows : Nat → Except Err (Option Reserve)) : Except Err Bool := do
  let mut seen := false
  for protocol in [0,1,2] do
    if let some row ← rows protocol then
      check (row.privateIvm == (protocol == 2) && row.pool.any (· != 0) &&
        (if row.privateIvm then row.program.any (· != 0) else row.program.isNone) &&
        row.bootstrap != 0 && row.stored == key && row.protocol == protocol && !seen)
      seen := true
  return seen

structure Transcript where
  source : AssetKey
  treasury : AccountId
  receiptId : Nat
  amount : Nat
  sourceBefore : Nat
  treasuryBefore : Nat

structure Indices where
  /-- All physical asset keys, sufficient to iterate the post-removal balance partitions. -/
  keys : List AssetKey
  holder : AssetDefId × AccountId → Bool
  nonzero : AssetDefId × AccountId → Bool
  partition : AssetKey → Bool
  count : AssetDefId → Nat
  domain : AssetDefId → Option Nat
  domainAsset : Nat × AssetKey → Bool
  metadata : AssetKey → Option (List (String × String))
  mutations : Nat

def touched (idx : Indices) (l : Ledger) (k : AssetKey) (existsBefore : Bool) (next : Nat) : Indices := Id.run do
  let ak := (k.definition,k.account)
  if next == 0 then
    let idx := {idx with metadata := replace idx.metadata k none}
    if !existsBefore then return idx
    let keys := idx.keys.filter (· != k)
    let same := keys.filter (fun j => j.account == k.account && j.definition == k.definition)
    return {idx with
      keys
      holder := if same.any (fun j => (l.bal j).isSome) then idx.holder else replace idx.holder ak false
      nonzero := replace idx.nonzero ak (same.any (fun j => l.amount j != 0))
      partition := replace idx.partition k false
      count := if idx.partition k then replace idx.count k.definition (idx.count k.definition - 1) else idx.count
      domainAsset := (idx.domain k.definition).elim idx.domainAsset (fun d => replace idx.domainAsset (d,k) false)
      mutations := idx.mutations + 1}
  let idx := {idx with nonzero := replace idx.nonzero ak true, mutations := idx.mutations + 1}
  if existsBefore then return idx
  return {idx with
    keys := k :: idx.keys
    holder := replace idx.holder ak true
    partition := replace idx.partition k true
    count := if idx.partition k then idx.count else replace idx.count k.definition (idx.count k.definition + 1)
    domainAsset := (idx.domain k.definition).elim idx.domainAsset (fun d => replace idx.domainAsset (d,k) true)}

structure State where
  controls : Controls.State
  now : Nat
  height : Nat
  wallets : AccountId → Except Err (Option Wallet)
  /-- Optional protected registry after identity and canonical decoding. -/
  registry : Except Err (Option (List Policy))
  reserve : AssetKey → Nat → Except Err (Option Reserve)
  hashes : Hashes
  evidence : Evidence
  closedThrough : Except Err (Option Nat)
  frontier : AccountId × Nat → Except Err (Option Nat)
  indices : Indices
  credits : List (Policy × Nat × Nat)
  transcripts : List Transcript
  amx : Amx.Balances

def controlWorld (w : World State) : World Controls.State := ⟨w.ledger,w.authz,w.fam.controls⟩

structure Plan where
  before : Wallet
  after : Wallet
  policies : List Policy
  receipts : List Receipt

def plan (w : World State) (k : AssetKey) : Except Err (Option Plan) := do
  let some recd ← w.fam.wallets k.account | return none
  let policies ← lookup (← w.fam.registry) .policy
  if !(policies.getLast?.any (fun p => p.definition == k.definition)) then return none
  let isReserve ← reserved k (w.fam.reserve k)
  let available := !isReserve && recd.balance != 0 && w.ledger.account k.account &&
    ((Controls.decodeStore (w.fam.controls.raw k.account)).toOption.any fun store =>
      let r := Controls.current store k.definition
      r.outgoing && !r.blacklisted)
  let (after,receipts) ← project policies recd w.fam.now available
  return some ⟨recd,after,policies,receipts⟩

def minorUnit : Nat := 10^26

/-- Apply the user holding limit and, where an assessed payment is pending,
the monetary maximum to the entire potential post-decision credit. -/
def creditFits (s : State) (k : AssetKey) (next : Nat) (limit : Option Nat) : Bool :=
  let (held, retail) := s.amx.reservedCredit k
  let total := next + held
  limit.all (total ≤ ·) && (!retail || decide (total ≤ (2^64 - 1) * minorUnit))

/-- Ordinary treasury collections also respect previously reserved AMX credits. -/
def treasuryFits (w : World State) (k : AssetKey) (next : Nat) : Bool :=
  !(w.fam.amx.reservedCredit k).2 || (w.ledger.account k.account &&
    (Controls.decodeStore (w.fam.controls.raw k.account)).toOption.any fun store =>
      creditFits w.fam k next ((store.find? (·.definition == k.definition)).bind Controls.Record.holding))

def collect (key : AssetKey) (p : Policy) (r : Receipt) (sourceBefore : Nat) : Prog State Unit := do
  let w ← view
  let dst := w.fam.amx.paymentAsset p.treasury p.definition
  let before := w.ledger.amount dst
  require (before % minorUnit == 0 && before / minorUnit < 2^64) .arithmetic
  let id ← readResult (w.fam.hashes.receiptId key.account r.start r.effective)
  require (r.collected ≤ sourceBefore && before / minorUnit + r.collected < 2^64) .arithmetic
  -- Domain on which Core.move implements the two absolute write ports.
  require (treasuryFits w dst (before + r.collected * minorUnit) &&
    key != dst && key.definition == dst.definition &&
    w.ledger.amount key == sourceBefore * minorUnit) .policy
  move key dst (r.collected * minorUnit)
  modifyFam fun s => {s with
    indices := touched s.indices w.ledger dst (w.ledger.bal dst).isSome (before / minorUnit + r.collected)
    credits := s.credits ++ [(p,r.start,r.collected)]
    transcripts := s.transcripts ++ [⟨key,p.treasury,id,r.collected,sourceBefore,before / minorUnit⟩]}

def applyReceipts (k : AssetKey) (ps : List Policy) : Nat → List Receipt → Prog State Unit
  | _, [] => pure ()
  | b, r :: rs => do
    let p ← expect (ps.find? (fun p => p.revision == r.revision)) .policy
    if r.collected > 0 then collect k p r b
    let w ← view
    let ev ← readResult (storeReceipt w.fam.hashes w.fam.evidence w.fam.height p k.account r)
    setFam {w.fam with evidence := ev}
    applyReceipts k ps (b - r.collected) rs

def frontierKey (r : Wallet) : Option (AccountId × Nat) :=
  if r.closed.isNone || r.active != 0 then some (r.account,r.start) else none

def writeWallet (s : State) (r : Wallet) : Except Err State := do
  let old := (← s.wallets r.account).bind frontierKey
  let new := frontierKey r
  if let some (_,period) := new then check ((← s.closedThrough).all (· < period))
  if let some key := old then check ((← s.frontier key) == some 1)
  let mut frontier := s.frontier
  if old != new then
    if let some key := new then
      match s.frontier key with
      | .ok none => pure ()
      | _ => throw .alreadyExists
    if let some key := old then frontier := replace frontier key (.ok none)
    if let some key := new then frontier := replace frontier key (.ok (some 1))
  return {s with frontier, wallets := replace s.wallets r.account (.ok (some r))}

def settle (k : AssetKey) : Prog State Unit := do
  let w ← view
  let some p ← readResult (plan w k) | return
  applyReceipts k p.policies p.before.balance p.receipts
  if p.receipts.any (fun r => r.collected > 0) then
    let m ← view
    setFam {m.fam with indices := touched m.fam.indices m.ledger k (w.ledger.bal k).isSome p.after.balance}
  let m ← view
  let s ← readResult (writeWallet m.fam p.after)
  setFam s

theorem collect_within (k p r b) : (collect k p r b).Within Effects.transfers := by
  unfold collect
  effects [readResult_within]

theorem applyReceipts_within (k ps b rs) : (applyReceipts k ps b rs).Within Effects.transfers := by
  induction rs generalizing b with
  | nil => exact Prog.Within.pure _
  | cons _ _ ih =>
    unfold applyReceipts
    effects [readResult_within,collect_within,ih]

theorem settle_within (k) : (settle k).Within Effects.transfers := by
  unfold settle
  effects [readResult_within,applyReceipts_within]

theorem settle_supply (k w w') (ok : (settle k).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (settle_within k).supply_eq rfl rfl rfl ok

end Iroha.Isi.Asset.Maintenance
