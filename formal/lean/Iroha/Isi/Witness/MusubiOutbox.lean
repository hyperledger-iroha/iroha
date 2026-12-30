import Iroha.Core.Witness
import Iroha.Isi.Musubi.Catalog
import Iroha.Isi.Musubi.Outbox

/-! Success witnesses of the pin outbox: account 1 advances its high-water mark from nothing to
inventory 7 of session 1 as a signed direct instruction on the global root, and later checks the
mark against a certified floor. The retained transaction origin carries the instruction hash. -/

namespace Iroha.Isi.Witness.MusubiOutbox
open Iroha Iroha.Isi.Musubi.Outbox Iroha.Isi.Nexus

def me : AccountId := ⟨1⟩

def crypto : Crypto := ⟨fun n => n == 1, fun _ => 42, fun _ => 43⟩

def hashes : List Nat := [11, 12, 13, 14, 15, 16, 17, 18, 19, 20]

def originOf (hash : Nat) (isCheck : Bool) : Origin := ⟨5, 6, 0, hash, isCheck⟩

def state0 : State :=
  ⟨10, 1, hashes, hashes.map (· + 100), some (originOf 42 false), some 5, some 6, some 6, some 0,
    true, []⟩

def ledger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def authz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def w0 : World State := ⟨ledger, authz, state0⟩

def advance : Advance := ⟨1, me, 1, 0, 0, 7⟩

theorem advance_succeeds : (Advance.exec crypto me advance).succeeds w0 = true := by decide +kernel
witness "iroha.musubi.v1.pin_outbox.advance" := advance_succeeds

/-- The check is the next instruction of its own transaction. -/
def w1 : World State :=
  let w := match (Advance.exec crypto me advance).run w0 with
    | .ok (_, w) => w
    | .error _ => w0
  { w with fam := { w.fam with origin := some (originOf 43 true) } }

/-- The floor is block 5, with its hash and receipt identity. -/
def check : Check :=
  ⟨1, me, 1, 7, 3, ⟨5, 15, 115⟩, some ⟨1, me, 1, 1, 7, 10, 5⟩⟩

theorem check_succeeds : (Check.exec crypto me check).succeeds w1 = true := by decide +kernel
witness "iroha.musubi.v1.pin_outbox.check" := check_succeeds

end Iroha.Isi.Witness.MusubiOutbox
