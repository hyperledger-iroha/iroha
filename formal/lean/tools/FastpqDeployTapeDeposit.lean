import FastpqDeployTapeCells
import FastpqDeployTapePreserve
import FastpqDeployTapeLedger
import FastpqDeployTapePairs

/-! Install all completed custody arrays before mounting the recovered
record. The effect's physical location indexes the completed decoder,
including the original allocation request used for the numeric fields.
The proof obtains the custody address from the tape's own ledger pointer.
The number of ledger arrays is unrestricted. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::fn finish_kind(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::ledger.push_reserved(effect.custody);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::custody.parser = None;
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::pub(super) fn take_complete(
namespace Fastpq.Security.DeployTapeDeposit
open DeployTapeAllocate (Supply Issued state)
open DeployTapeSnapshot (node heap)
open DeployArchiveRead (Full Tape)
open DeployTapeStorage (Region store array)
open DeployTapePreserve (Kept)
open DeployTapeLifetimes (Heap Reachable Retained)
open DeployTapeLedger (address)
open DeployTapeCells (Written Charges)
open DeployTapeRetained (Owned)
open DeployTapeHeap (regions)
open DeployTapeBorrow (Selected)
open DeployTapePrefix (base)
open FundedTape (Effect)
set_option maxHeartbeats 820000
set_option maxRecDepth 16384

abbrev Outputs := Nat → Owned

def requests (os : Outputs) : DeployTapeDigitPool.Requests := fun a => (os a).request

def field (u : Supply) (i j : Nat) (e : Effect) (k : Fin 5) :=
  (u.effects i).backing.base + 512*j + (base e.op + 40*k.val)

def charges (u : Supply) (os : Outputs) (i j : Nat) (e : Effect) : Charges :=
  (DeployTapePairs.complete e (fun k => os (field u i j e k))).charges

def table (u : Supply) (os : Outputs) (i : Nat) (t : Tape) : Region :=
  array (u.ledgers i).backing.base 1168 t.effects
    (fun j e => DeployTapeCells.image (charges u os i j e))

def bank (u : Supply) (r : Full) (os : Outputs) : List Region :=
  r.tapes.zipIdx.map fun p => table u os p.2 p.1

def install (u : Supply) (r : Full) (os : Outputs) : Supply :=
  {u with initial := store (bank u r os) u.initial}

variable {u : Supply} {r : Full} {lim : DeployArchiveRecord.Limits}
  {i j : Nat} {t : Tape} {item : Effect} {os : Outputs} {hist : Heap}
  {l : SourceAdmission.Leaf} {v : DeployView.Calls} {env : DeployCredit.Environment}
  {e : DeployPrepare.Entry}

theorem funded (g : Issued u r lim) (values : Outputs) : Issued (install u r values) r lim :=
  ⟨g.entries,g.leaves,g.tapes,g.nested,g.lengths,g.ownerFits⟩

theorem charge (u : Supply) (os : Outputs) (i j : Nat) (e : Effect) (k : Fin 5) :
    charges u os i j e k =
      if base e.op < 440 then some (os (field u i j e k)).lease else none :=
  DeployTapePairs.charges e _ k

theorem stored (hit : r.tapes[i]? = some t) : table u os i t ∈ bank u r os :=
  List.mem_map.mpr ⟨(t,i),List.mk_mem_zipIdx_iff_getElem?.mpr hit,rfl⟩

noncomputable section

def backing (g : Issued u r lim) (os : Outputs) := state (funded g os)

def arrays (g : Issued u r lim) (os : Outputs) := regions (backing g os) r

def memory (g : Issued u r lim) (os : Outputs) :=
  heap (backing g os) r (requests os)

def reader (g : Issued u r lim) (os : Outputs) :=
  (node (backing g os) r (requests os)).m

structure History (g : Issued u r lim) (os : Outputs) (h : Heap) : Prop where
  reach : Reachable h
  owners : Retained (arrays g os) (requests os) h
  ledgers : Kept (arrays g os) (bank u r os) h

theorem deposited {g : Issued u r lim} (steps : History g os hist)
    (found : r.tapes[i]? = some t) (row : t.effects[j]? = some item) :
    Written (memory g os).bytes ((u.ledgers i).backing.base+1168*j) (charges u os i j item) := by
  intro off lt
  unfold memory heap
  rw [DeployTapeBorrow.data]
  exact DeployTapePreserve.slot steps.reach steps.owners (DeployTapeLocations.heap _ _)
    steps.ledgers (stored found) row u.initial off lt

theorem rowBytes {g : Issued u r lim} (steps : History g os hist)
    (ready : DeployTapeUnified.Ready (arrays g os) (requests os))
    (hit : Selected (backing g os) r (requests os) i t l v env e)
    (row : t.effects[j]? = some item) :
    Written (memory g os).bytes (address (reader g os) e j) (charges u os i j item) := by
  have ptr : reader g os (e.effects+184) = (u.ledgers i).backing.base :=
    (DeployTapeLedger.ledger (funded g os) ready hit).1
  rw [address,ptr]
  exact deposited steps hit.tape row

theorem reads {g : Issued u r lim}
    (ready : DeployTapeUnified.Ready (arrays g os) (requests os)) :
    reader g os = DeployContext.read64 (memory g os).bytes :=
  DeployTapeSnapshot.words ready

#print axioms funded
#print axioms charge
#print axioms stored
#print axioms deposited
#print axioms rowBytes
#print axioms reads
end
end Fastpq.Security.DeployTapeDeposit
