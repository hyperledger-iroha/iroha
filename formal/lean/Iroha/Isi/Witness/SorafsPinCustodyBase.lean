import Iroha.Isi.Witness.SorafsPinPricing
import Iroha.Isi.SorafsPin.PromotionOpCatalog
import Iroha.Isi.SorafsPin.AccountCatalog

/-! Shared data of the signer-custody witnesses (account custody and final-promotion authority):
the committed block context at a height, a governed policy, the matching attested enrollment and
the helper that advances a world by one real, successful instruction. -/

namespace Iroha.Isi.Witness.SorafsPin.Custody
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Control

/-- Advance a world by a program; the world is returned unchanged if the program refuses (every use
below is followed by a theorem that the next instruction succeeds from the result). -/
def adv {σ : Type} (p : Prog σ Unit) (w : World σ) : World σ :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩

def emptyJournal : Journal := ⟨fun _ => none, fun _ _ => none, fun _ _ _ => none⟩

/-- Block `height` is being executed; its parent is committed; `now` is its time in ms. -/
def ctxAt (height now : Nat) : Ctx :=
  ⟨height, height - 1, now, fun h => if h = 0 then none else some (1000 + h), 1⟩

/-- Row digests are `100 + revision`; a purpose's scope is its base plus the deployment. -/
def env (base : Nat) : Env := ⟨fun r => 100 + r.rev, fun d => base + d, fun d => d != 0⟩

def deployment : Nat := 1

/-- A governed policy for one custody: signer key `k`, attester key `k + 1000`. -/
def policy (scope k : Nat) : Policy where
  binding := ⟨scope, k, 1, 3, 1, 9, 0⟩
  attKey := k + 1000
  attKeyRev := 1
  attPolRev := 1
  attPolDigest := 8
  attOther := 0
  activeFrom := 100
  activeUntil := 10000000
  maxValidity := 1000000
  maxAnchorAge := 100
  ok := true

/-- The attested record that follows the control row `rev`, observed at committed block `parents`. -/
def enrollment (p : Policy) (rev parents now : Nat) (record : Nat) : Enrollment :=
  ⟨true, p.binding, 1, 0, ⟨parents, 1000 + parents, 100 + rev⟩, now - 500, now + 500000, record, true⟩

end Iroha.Isi.Witness.SorafsPin.Custody
