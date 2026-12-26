import Iroha.Isi.Custody.NativeWorld
import Iroha.Isi.Custody.EscrowNumeric
import Iroha.Isi.Custody.ConditionalAttest
import Iroha.Isi.Custody.EscrowOpening

/-! The native capability owner composed with the typed numeric state. Preparation of a
retained split rereads the authoritative row for each leg. Both legs run in one overlay. -/
namespace Iroha.Isi.Custody.EscrowNative
open Escrow
open NativeWorld (nl el)
abbrev W := World NativeWorld.State

def localView (w : W) : World Escrow.State := ⟨w.ledger,w.authz,NativeWorld.escrowView w.fam⟩

def fundingTerms (s : NativeWorld.State) (r : Row) : Option EscrowNumeric.Bytes := do
  let e := NativeWorld.escrowView s
  guard (r.custody == e.context.custodyFor r.id r.definition)
  guard (e.tables.rows r.id).isNone
  s.codec.encFunding r.id (sourceKey r r.seller) (sourceKey r r.custody) r.amount

def fund (r : Row) : Prog NativeWorld.State Unit := do
  let w ← view
  let binding ← expect (fundingTerms w.fam r) .policy
  nl (EscrowNumeric.execute .funding r.seller (sourceKey r r.seller) (sourceKey r r.custody)
    r.amount ⟨w.fam.codec,binding⟩)

structure Retained where
  mode : EscrowNumeric.Mode
  signer : AccountId
  bytes : EscrowNumeric.Bytes

def retention (s : NativeWorld.State) (r : Row) (a : AccountId) (q : Nat) : Option Retained := do
  let e := NativeWorld.escrowView s
  let prior := e.tables.rows r.id
  guard (Capture.guard e.context.runtime (prior.map (captureRow e.context.openingHash)) (e.captures r.id))
  let old ← prior
  guard (r.definition == old.definition && r.custody == old.custody)
  guard (a == old.seller || old.buyer == some a)
  guard (q ≤ old.remaining)
  let bytes ← s.codec.encRetained r.id (sourceKey r r.custody) (sourceKey r a) q old.remaining old.status
  return ⟨if a == old.seller then .payerReturn else .custody,old.seller,bytes⟩

def pay (r : Row) (a : AccountId) (q : Nat) : Prog NativeWorld.State Unit := do
  let w ← view
  let t ← expect (retention w.fam r a q) .policy
  nl (EscrowNumeric.execute t.mode t.signer (sourceKey r r.custody) (sourceKey r a) q ⟨w.fam.codec,t.bytes⟩)

def legs (r : Row) : Legs → Prog NativeWorld.State Unit
  | [] => pure ()
  | (a,q) :: more => do pay r a q; legs r more

def finish (r n : Row) (ls : Legs) : Prog NativeWorld.State Unit := do
  legs r ls
  el (write n)

def fresh (m : Mode) (t : Terms) (a : AccountId) : Prog NativeWorld.State Unit := do
  let w ← view
  let p ← expect (prepareFresh (localView w) m t a) .policy
  el (ensureAccount p.row.custody)
  fund p.row
  let n ← view
  let v := localView n
  require (!p.checkUid || checkOpening v.fam.uid v.fam.tables v.ledger p.row p.limit) .policy
  el (write p.row (some p.cap))

def exitExec (x : Exit) (id : Escrow.Id) (a : AccountId) : Prog NativeWorld.State Unit := do
  let w ← view
  let v := localView w
  el (generic v.fam id)
  require (x.prePermission v.authz a) .policy
  let r ← expect (v.fam.tables.rows id) .policy
  let out ← expect (x.plan v.fam.context.now a r) .policy
  finish r out.1 out.2

def attest (id : Escrow.Id) (e : Evidence) (a : AccountId) : Prog NativeWorld.State Unit := do
  let w ← view
  let v := localView w
  el (generic v.fam id)
  let r ← expect (v.fam.tables.rows id) .policy
  let o ← expect (evidenceAdmitted r v.fam.context.now e) .policy
  let n ← expect (attested r v.fam.context.now e a o) .policy
  let out ← expect (attestPlan n v.fam.context.now) .policy
  finish r out.1 out.2

end Iroha.Isi.Custody.EscrowNative
