import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsMarket.Reserve.Catalog
import Iroha.Isi.SorafsMarket.Reserve.ProviderCredit

/-! Success witnesses of the reserve instructions (policy, accounts, movements, rent, lifecycle,
credit, appeals). Worlds are reached by running the instructions, block after block, from an empty
reserve. Amounts are in `10^-28` units: a one-XOR monthly rent is `10^28`. -/

namespace Iroha.Isi.Witness.SorafsMarket.Reserve
open Iroha Iroha.Isi.SorafsMarket Iroha.Isi.SorafsMarket.Reserve
open Iroha.Isi.Witness.SorafsPin.Custody (adv)

def gov : AccountId := ⟨104⟩
def upserter : AccountId := ⟨105⟩
def custody : AccountId := ⟨100⟩
def treasury : AccountId := ⟨101⟩
def ops : AccountId := ⟨102⟩
def decider : AccountId := ⟨103⟩
def owner : AccountId := ⟨110⟩
def xor : AssetDefId := ⟨1⟩

def K : Kernel := ⟨fun _ _ _ _ _ => true, fun _ _ _ _ => []⟩

/-- Block `h` at second `now`. -/
def blk (h now : Nat) : Block := ⟨h, h - 1, now * 1000⟩

def econ : Economics where
  version := 1
  rates := [(.hot, 10 ^ 26), (.warm, 10 ^ 26), (.cold, 10 ^ 26)]
  monthly := 10000
  quarterly := 30000
  annual := 120000
  tiers := [⟨.a, 10000, some 5000, 500⟩, ⟨.b, 10000, some 5000, 500⟩, ⟨.c, 10000, some 5000, 500⟩]
  topUp := 12000

def policy : Policy where
  version := 1
  revision := 1
  predecessor := none
  econ := econ
  asset := xor
  custody := custody
  treasury := treasury
  ops := ops
  decider := decider
  grace := 7
  dflt := 30
  maxDebt := 10 ^ 30
  maxMoves := 10
  maxAppeals := 3

def terms : Terms := ⟨5, owner, .a, .hot, .monthly, 100⟩

def state0 : State where
  digest := fun _ => 4242
  head := none
  events := []
  providers := []
  movements := []
  appeals := []
  owners := [(5, owner)]
  credit := []
  stake := []
  committed := [(5, 50)]
  creditHash := fun _ => 77
  poolReserve := fun _ => some false

def ledger : Ledger where
  spec := fun d => if d = xor then some ⟨none⟩ else none
  bal := fun k =>
    if k = ⟨owner, xor, .global⟩ then some (10 ^ 32)
    else if k = ⟨treasury, xor, .global⟩ then some (10 ^ 32) else none
  supply := fun d => if d = xor then 2 * 10 ^ 32 else 0
  account := fun a => a = custody || a = treasury || a = owner

def authz : Authz where
  direct := fun a => if a = gov then [governs] else if a = upserter then [upserts] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def world0 : World State := ⟨ledger, authz, state0⟩

/-- Time zero of the reserve, in seconds. -/
def t0 : Nat := 1000000

theorem setPolicy_succeeds : (SetPolicy.exec (blk 10 t0) gov policy).succeeds world0 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SetSorafsReservePolicy" := setPolicy_succeeds

/-- The reserve of a private pool is refused as custody and as treasury, and so is any policy while
the retained reserves are unreadable. -/
theorem setPolicy_pool_reserve_refused :
    let accepts := fun (pools : AccountId → Option Bool) =>
      (SetPolicy.exec (blk 10 t0) gov policy).succeeds
        { world0 with fam := { state0 with poolReserve := pools } }
    accepts (fun a => some (a == custody)) = false ∧ accepts (fun a => some (a == treasury)) = false ∧
      accepts (fun _ => none) = false ∧ accepts (fun a => some (a == owner)) = true := by
  decide +kernel

def world1 : World State := adv (SetPolicy.exec (blk 10 t0) gov policy) world0

theorem register_succeeds :
    (Register.exec (blk 11 (t0 + 10)) ops 4242 terms).succeeds world1 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::RegisterSorafsReserveAccount" := register_succeeds

def world2 : World State := adv (Register.exec (blk 11 (t0 + 10)) ops 4242 terms) world1

/-- Provider 5 asks to top its partition up by 0.5 XOR (revision 1 to 2). -/
def topUp (amount : Nat) : Reserve.Request := ⟨1, 5, .topUp, amount, 4242, 1⟩

theorem request_succeeds :
    (Request.exec (blk 12 (t0 + 20)) owner (topUp (5 * 10 ^ 27))).succeeds world2 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::RequestSorafsReserveMovement" := request_succeeds

def world3 (amount : Nat) : World State :=
  adv (Request.exec (blk 12 (t0 + 20)) owner (topUp amount)) world2

def approve : Decide := ⟨1, 4242, 2, true, [1, 2, 3]⟩

theorem decide_succeeds :
    (Decide.exec K (blk 13 (t0 + 30)) decider approve).succeeds (world3 (5 * 10 ^ 27)) = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::DecideSorafsReserveMovement" := decide_succeeds

/-- Under-funded partition (0.5 XOR against a 1 XOR monthly rent). -/
def world4 : World State := adv (Decide.exec K (blk 13 (t0 + 30)) decider approve) (world3 (5 * 10 ^ 27))

/-- One month later the owner pays the uncovered half of one period's rent to the treasury. -/
def tRent : Nat := t0 + 10 + 2592000 + 100

theorem charge_succeeds :
    (Charge.exec K (blk 20 tRent) ops ⟨5, 4242, 3, 1⟩).succeeds world4 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::ChargeSorafsReserveRent" := charge_succeeds

/-- Fully funded partition (2 XOR): the stage moves from warning to active. -/
def funded : World State :=
  adv (Decide.exec K (blk 13 (t0 + 30)) decider approve) (world3 (2 * 10 ^ 28))

theorem advance_succeeds :
    (Advance.exec (blk 14 (t0 + 40)) ops ⟨5, 4242, 3, 0⟩).succeeds funded = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::AdvanceSorafsReserveLifecycle" := advance_succeeds

theorem draw_succeeds :
    (Draw.exec K (blk 15 (t0 + 50)) ops ⟨5, 4242, 3, 10 ^ 27⟩).succeeds funded = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::DrawSorafsReserveCredit" := draw_succeeds

def drawn : World State := adv (Draw.exec K (blk 15 (t0 + 50)) ops ⟨5, 4242, 3, 10 ^ 27⟩) funded

theorem repay_succeeds :
    (Repay.exec K (blk 16 (t0 + 60)) owner ⟨5, 4242, 4, 5 * 10 ^ 26⟩).succeeds drawn = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::RepaySorafsReserveCredit" := repay_succeeds

def appeal : Reserve.Submit := ⟨1, 5, 4242, 3, .active, [7, 8], none⟩

theorem appeal_succeeds : (Submit.exec (blk 17 (t0 + 70)) owner appeal).succeeds funded = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SubmitSorafsReserveAppeal" := appeal_succeeds

def appealed : World State := adv (Submit.exec (blk 17 (t0 + 70)) owner appeal) funded

theorem judge_succeeds :
    (Judge.exec (blk 18 (t0 + 80)) decider ⟨1, 4242, 4, true, [9]⟩).succeeds appealed = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::DecideSorafsReserveAppeal" := judge_succeeds

/-- The bond of the owner-funded part of the 2 XOR partition (no principal drawn). -/
def credit : Credit := ⟨2 * 10 ^ 28, 0, 0, none, 0⟩

theorem upsert_succeeds : (Upsert.exec upserter 5 none credit).succeeds funded = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::UpsertProviderCredit" := upsert_succeeds

end Iroha.Isi.Witness.SorafsMarket.Reserve
