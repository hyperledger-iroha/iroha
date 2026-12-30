import Iroha.Isi.Custody.Checked
import Iroha.Isi.Custody.Movement

/-! Social configuration, claim counters and daily/campaign budgets. Time is the block timestamp.
Telemetry and the consensus-visible RewardPaid, EscrowCreated, EscrowReleased and EscrowCancelled
events are omitted. Bare digests index the maps, but the stored escrow keeps the pepper ID too. -/
namespace Iroha.Isi.Custody.Social

structure Config where
  pool : AccountId
  escrow : AccountId
  asset : AssetDefId
  reward : Nat
  bonus : Nat
  dailyClaims : UInt32
  bindingClaims : UInt32
  dailyBudget : Nat
  cap : Nat
  halt : Bool
  denyUaids : List Nat
  denyDigests : List Nat
  startTime : Option UInt64
  endTime : Option UInt64

structure Key where
  pepper : String
  digest : Nat
  deriving DecidableEq, Inhabited
structure Binding where
  uaid : Nat
  following : Bool
  expires : UInt64
  deriving DecidableEq, Inhabited
structure Escrow where
  key : Key
  sender : AccountId
  amount : Nat
  created : UInt64
  deriving DecidableEq, Inhabited

structure State where
  bindings : Nat → Option Binding
  accountFor : Nat → Option AccountId
  daily : Nat → Option (UInt64 × UInt32)
  claims : Nat → Option UInt32
  rewardBudget : UInt64 × Nat
  campaign : Nat
  escrows : Nat → Option Escrow
  paidBonus : Nat → Option Bool

structure Context where
  cfg : Config
  now : UInt64
  kernel : Kernel
  /-- Success of canonical_numeric_movement_binding for the three distinct transcript payloads. -/
  encodeSend : Nat → Bool
  encodePayout : Nat → AssetDefId → AccountId → Nat → Bool

def day (ctx : Context) := ctx.now / 86400000

def promo (ctx : Context) : Prog State Unit := do
  require (!ctx.cfg.halt) .policy
  require (ctx.cfg.startTime.all (· ≤ ctx.now) && ctx.cfg.endTime.all (ctx.now < ·)) .policy

def recipient (ctx : Context) (digest uid : Nat) : Prog State AccountId := do
  let w ← view
  require (!ctx.cfg.denyUaids.contains uid) .policy
  require (!ctx.cfg.denyDigests.contains digest) .policy
  expect (w.fam.accountFor uid) .notFound

def checkSpec (c : Config) (q : Nat) : Prog State Unit := do
  let w ← view
  let sp ← expect (w.ledger.spec c.asset) .notFound
  require (sp.admits q) .spec

def currentDaily (ctx : Context) (s : State) (uid : Nat) : UInt32 :=
  let (d,v) := (s.daily uid).getD (0,0)
  if d = day ctx then v else 0

def updatedCounters (ctx : Context) (s : State) (uid digest : Nat) : State :=
  { s with daily := put s.daily uid (some (day ctx,currentDaily ctx s uid + 1))
           claims := put s.claims digest (some ((s.claims digest).getD 0 + 1)) }

/-- Saturating increments agree with ordinary increments because the preceding strict cap is u32. -/
def count (ctx : Context) (uid digest : Nat) : Prog State Unit := do
  let w ← view
  let old := currentDaily ctx w.fam uid
  require (old < ctx.cfg.dailyClaims) .policy
  modifyFam fun s => {s with daily := put s.daily uid (some (day ctx,old + 1))}
  let n := (w.fam.claims digest).getD 0
  require (n < ctx.cfg.bindingClaims) .policy
  modifyFam fun s => {s with claims := put s.claims digest (some (n + 1))}

theorem count_ok {ctx uid digest w w'} {u : Unit} :
    (count ctx uid digest).run w = .ok (u,w') ↔
    currentDaily ctx w.fam uid < ctx.cfg.dailyClaims ∧
    (w.fam.claims digest).getD 0 < ctx.cfg.bindingClaims ∧
    w' = {w with fam := updatedCounters ctx w.fam uid digest} := by
  isi_ok [count, updatedCounters]

def today (ctx : Context) (s : State) : Nat :=
  if s.rewardBudget.1 = day ctx then s.rewardBudget.2 else 0

def budget (ctx : Context) (q : Nat) : Prog State Unit := do
  if q = 0 then pure () else
    let w ← view
    let d ← expect (checkedAdd (today ctx w.fam) q) .arithmetic
    require (d ≤ ctx.cfg.dailyBudget) .policy
    modifyFam fun s => {s with rewardBudget := (day ctx,d)}
    let c ← expect (checkedAdd w.fam.campaign q) .arithmetic
    require (ctx.cfg.cap == 0 || c ≤ ctx.cfg.cap) .policy
    modifyFam fun s => {s with campaign := c}

def BudgetAllows (ctx : Context) (s : State) (q : Nat) : Prop :=
  q = 0 ∨ (representable (today ctx s + q) = true ∧ today ctx s + q ≤ ctx.cfg.dailyBudget ∧
    representable (s.campaign + q) = true ∧ (ctx.cfg.cap = 0 ∨ s.campaign + q ≤ ctx.cfg.cap))

def budgetAfter (ctx : Context) (s : State) (q : Nat) : State :=
  if q = 0 then s else {s with rewardBudget := (day ctx,today ctx s + q), campaign := s.campaign + q}

theorem budget_ok {ctx q w w'} {u : Unit} :
    (budget ctx q).run w = .ok (u,w') ↔
      BudgetAllows ctx w.fam q ∧ w' = {w with fam := budgetAfter ctx w.fam q} := by
  cases u
  by_cases h : q = 0
  · simp [budget, h, BudgetAllows, budgetAfter]; exact eq_comm
  · simp only [budget, BudgetAllows, h, false_or, budgetAfter, if_false]
    isi_ok [checkedAdd_eq_some]
    all_goals grind

def sendMove (ctx : Context) (key : Key) (src dst : AccountId) (q : Nat) : Prog State Unit := do
  require (ctx.encodeSend key.digest) .malformed
  kernelMove ctx.kernel "social-send" ctx.cfg.asset src dst q

def rewardMove (ctx : Context) (key : Key) (dst : AccountId) (q : Nat) : Prog State Unit := do
  let w ← view
  require ((w.fam.bindings key.digest).isSome && (q == ctx.cfg.reward || q == ctx.cfg.bonus)) .policy
  require (ctx.encodePayout key.digest ctx.cfg.asset dst q) .malformed
  kernelMove ctx.kernel "social-reward" ctx.cfg.asset ctx.cfg.pool dst q

def escrowMove (ctx : Context) (key : Key) (dst : AccountId) (q : Nat) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.escrows key.digest) .notFound
  let bound := (w.fam.bindings key.digest).bind fun b => w.fam.accountFor b.uaid
  require (q == r.amount && (dst == r.sender || bound == some dst)) .policy
  require (ctx.encodePayout key.digest ctx.cfg.asset dst q) .malformed
  kernelMove ctx.kernel "social-escrow" ctx.cfg.asset ctx.cfg.escrow dst q

def bonus (ctx : Context) (k : Key) (sender : AccountId) : Prog State Unit := do
  let w ← view
  if (w.fam.paidBonus k.digest).getD false || ctx.cfg.bonus == 0 then pure () else
    checkSpec ctx.cfg ctx.cfg.bonus
    budget ctx ctx.cfg.bonus
    rewardMove ctx k sender ctx.cfg.bonus
    modifyFam fun s => {s with paidBonus := put s.paidBonus k.digest (some true)}

theorem budget_within {ctx q} : (budget ctx q).Within Effects.transfers := by unfold budget; effects

theorem bonus_within {ctx key a} : (bonus ctx key a).Within Effects.transfers := by
  unfold bonus checkSpec rewardMove; effects [budget_within,kernelMove_within rfl]

end Iroha.Isi.Custody.Social
