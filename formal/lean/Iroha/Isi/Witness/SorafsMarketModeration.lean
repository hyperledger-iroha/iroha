import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsMarket.Moderation.Reachable
import Iroha.Isi.SorafsMarket.Moderation.Finalize

/-! Success witnesses of the moderation instructions, for one appeal with a one-juror panel (so that
the juror ranking sorts a single element): policy, appeal intake, juror eligibility, sortition,
acceptance, activation, commit, reveal, challenge raise, resolve and expire, and finalization.

The sortition anchor of an appeal is written by the block-start schedule, not by an instruction, so
the world installs it by hand (`anchored`) between registration and sortition. Times are
milliseconds from `t0`. -/

namespace Iroha.Isi.Witness.SorafsMarket.Moderation
open Iroha Iroha.Isi.SorafsMarket Iroha.Isi.SorafsMarket.Moderation
open Iroha.Isi.Witness.SorafsPin.Custody (adv emptyLedger)

def manager : AccountId := ⟨1⟩
def appellant : AccountId := ⟨40⟩
def juror : AccountId := ⟨41⟩
def challenger : AccountId := ⟨42⟩
def escrow : AccountId := ⟨301⟩
def slashTo : AccountId := ⟨302⟩
def xor : AssetDefId := ⟨1⟩

def K : Kernel := ⟨fun _ _ _ _ _ => true, fun _ _ _ _ => []⟩

def t0 : Nat := 1000000000

def op : Opaque where
  idOk := fun n => n != 0
  reasonOk := fun n => n != 0
  policy := fun _ => 4242
  intake := fun _ => 5151
  snap := fun _ => 6161
  seed := fun a b r => a + b + r
  score := fun _ _ => 0
  sortition := fun _ _ _ _ _ => 8888
  roster := fun _ _ => 9999
  commitment := fun _ _ _ _ _ => 5555
  routeEscrow := fun _ => false

def state0 : State where
  op := op
  govAsset := xor
  govEscrow := escrow
  govSlash := slashTo
  pop := some ⟨1, 2, 3, 4, 5, 6, 7, 0⟩
  pinned := fun _ => true
  policy := none
  counters := none
  appeals := []
  deposits := []
  tokens := []
  anchors := []
  elig := []
  nullifiers := []
  cases := []
  commits := []
  reveals := []
  challenges := []
  outcomes := []
  noShows := []
  events := []
  head := none

def ledger : Ledger where
  spec := fun d => if d = xor then some ⟨none⟩ else none
  bal := fun k => if k = ⟨challenger, xor, .global⟩ then some (10 ^ 32) else none
  supply := fun d => if d = xor then 10 ^ 32 else 0
  account := fun a => a = manager || a = appellant || a = juror || a = challenger || a = escrow ||
    a = slashTo

def authz : Authz where
  direct := fun a => if a = manager then [manages] else []
  roles := fun _ => []
  rolePerms := fun _ => none

def world0 : World State := ⟨ledger, authz, state0⟩

/-- Block `h` at millisecond `t0 + d`. -/
def blk (h d : Nat) : Block := ⟨h, h - 1, t0 + d⟩

def policy : Policy :=
  ⟨1, 1, none, xor, escrow, slashTo, bondAmount, 2500, graceMs, 4, 8, 2, 8, 7000000000, 3, 5, 10⟩

theorem setPolicy_succeeds : (SetPolicy.exec (blk 10 0) manager policy).succeeds world0 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SetSorafsModerationPolicy" := setPolicy_succeeds

def world1 : World State := adv (SetPolicy.exec (blk 10 0) manager policy) world0

def key : Key := (11, 1)

/-- Registration closes at 1 000 s, acceptance at 2 000 s, commits at 3 000 s, challenges at
4 000 s, resolution one grace day later and reveals 1 000 s after that. -/
def intake : Intake :=
  ⟨1, 11, 1, 12, 13, 14, 15, 16, 17, 4242, none, appellant, 1, 0, 1, [appellant],
    t0 + 1000000, t0 + 2000000, t0 + 3000000, t0 + 4000000, t0 + 4000000 + graceMs,
    t0 + 5000000 + graceMs⟩

theorem submit_succeeds : (Submit.exec (blk 11 100) appellant intake).succeeds world1 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SubmitSorafsModerationAppeal" := submit_succeeds

def world2 : World State := adv (Submit.exec (blk 11 100) appellant intake) world1

def reg : Register := ⟨key, ⟨1, 77, .general, 10000000⟩, fun _ _ _ _ _ => true⟩

theorem register_succeeds : (Register.exec (blk 12 200) juror reg).succeeds world2 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::RegisterSorafsModerationJurorEligibility" := register_succeeds

/-- The anchor block 5 captured after registration closed. -/
def anchored (w : World State) : World State :=
  { w with fam := { w.fam with appeals := w.fam.appeals.map (fun e =>
      (e.1, { e.2 with anchor := some ⟨5, 1005, t0 + 1500000⟩ })) } }

def world3 : World State := anchored (adv (Register.exec (blk 12 200) juror reg) world2)

def chain : Chain := ⟨blk 13 1800000, fun h => if h = 5 then some 1005 else none⟩

def sort : Sortition := ⟨key, [juror], [], 6161, 1005⟩

theorem sortition_succeeds : (Sortition.exec chain manager sort).succeeds world3 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::FinalizeSorafsModerationSortition" := sortition_succeeds

def world4 : World State := adv (Sortition.exec chain manager sort) world3

theorem accept_succeeds : (Accept.exec (blk 14 1900000) juror ⟨key, 8888⟩).succeeds world4 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::AcceptSorafsModerationJurorAssignment" := accept_succeeds

def world5 : World State := adv (Accept.exec (blk 14 1900000) juror ⟨key, 8888⟩) world4

theorem activate_succeeds :
    (Activate.exec (blk 15 2100000) manager ⟨key, 8888⟩).succeeds world5 = true := by decide +kernel

witness "iroha.instruction.v1::sorafs::ActivateSorafsModerationCase" := activate_succeeds

def world6 : World State := adv (Activate.exec (blk 15 2100000) manager ⟨key, 8888⟩) world5

def ctx : Ctx := ⟨11, 16, 12, 9999, 13, none⟩

theorem commit_succeeds :
    (SubmitCommit.exec (blk 16 2200000) juror ⟨ctx, 1, juror, 5555, true⟩).succeeds world6 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SubmitSorafsModerationCommit" := commit_succeeds

def world7 : World State := adv (SubmitCommit.exec (blk 16 2200000) juror ⟨ctx, 1, juror, 5555, true⟩) world6

def reveal : RevealArgs := ⟨ctx, 1, juror, .uphold, List.replicate 16 7, true⟩

def tReveal : Nat := 4000000 + graceMs + 1000

theorem reveal_succeeds : (SubmitReveal.exec (blk 17 tReveal) juror reveal).succeeds world7 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::SubmitSorafsModerationReveal" := reveal_succeeds

def world8 : World State := adv (SubmitReveal.exec (blk 17 tReveal) juror reveal) world7

theorem finalize_succeeds :
    (Finalize.exec K (blk 18 (5000000 + graceMs + 1000)) manager key).succeeds world8 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::FinalizeSorafsModerationCase" := finalize_succeeds

/-- A challenge that carries the 150 XOR bond. -/
def raise : Raise := ⟨key, 21, .other 1, none, 22, 23⟩

theorem raise_succeeds : (Raise.exec K (blk 17 3100000) challenger raise).succeeds world7 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::RaiseSorafsModerationChallenge" := raise_succeeds

def world9 : World State := adv (Raise.exec K (blk 17 3100000) challenger raise) world7

theorem resolve_succeeds :
    (Resolve.exec K (blk 18 3200000) manager ⟨key, 21, .rejected⟩).succeeds world9 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::ResolveSorafsModerationChallenge" := resolve_succeeds

theorem expire_succeeds :
    (Expire.exec K (blk 18 (4000000 + graceMs + 1)) challenger ⟨key, 21⟩).succeeds world9 = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::ExpireSorafsModerationChallenge" := expire_succeeds

end Iroha.Isi.Witness.SorafsMarket.Moderation
