import Iroha.Isi.Registry.MultisigPropose
import Iroha.Isi.Registry.MultisigCancel

/-! Native multisig approval up to the call to deferred-instruction fee admission. Expiry
and below-quorum approvals terminate here, with exact persisted proposal, terminal and
approval-outcome bytes. Reaching quorum instead returns the checked proposal to the
fee/dispatch phase. It has not executed an inner instruction at this point. -/

namespace Iroha.Isi.Registry.MultisigApproval
open Metadata
open Multisig (Bytes Proposal Terminal storeGuards finish)
open MultisigPropose (Codec)

structure Consent where
  owner : AccountId
  hash : Nat
  captured : Option DeferredCapture.Expectation

structure Inputs where
  consentRow : Bytes → Option Consent
  outcomeBytes : AccountId → Nat → Nat → Bool → UInt64 → Nat → Option Bytes

structure State where
  proposals : MultisigPropose.State
  outcomes : Multisig.ExecutionKey → Option Bytes

def current (c : DeferredCapture.Context) : Bool :=
  let a := c.canonical
  let b := c.executing
  let hosts := fun (s : DeferredCapture.Selection) => s.active.filter (DeferredCapture.typed c.published · .host)
  a.kernel == b.kernel && a.services == b.services && a.commitment == b.commitment &&
    a.binds == b.binds && hosts a == hosts b

def checkConsent (c : Codec) (dec : Inputs) (s : State) (p : Proposal) : Bool := Id.run do
  let s := s.proposals
  let ctx := {s.context with height := s.base.height}
  let some active := DeferredCapture.enabled ctx | return false
  if !active then return true
  let some record := (s.base.consents (p.account,p.id)).bind dec.consentRow | return false
  if record.owner != p.account || record.hash != c.hash p.body then return false
  match record.captured with
  | some e => return DeferredCapture.checkAt e ctx.canonical ctx.height &&
                     DeferredCapture.checkAt e ctx.executing ctx.height
  | none => return current ctx

def qualified (c : Codec) (s : State) (z : Authz) (a owner : AccountId) :=
  let row := MultisigPropose.spec c s.proposals owner
  a == owner || row.spec.members.any (fun (m,_) => m == a) ||
    (z.roles a).contains (MultisigIdentity.role c.identity s.proposals.names row.home owner)

def approve (a : AccountId) (p : Proposal) : Proposal :=
  {p with approvals := (a :: p.approvals.filter (· != a)).mergeSort (fun x y => x.id ≤ y.id)}

def approvedWeight (spec : MultisigIdentity.AccountSpec) (p : Proposal) :=
  ControllerPolicy.weight (spec.members.filter (fun (a,_) => p.approvals.contains a))

inductive Decision where
  | expired | pending | execute
  deriving DecidableEq

def decision (c : Codec) (s : State) (a : AccountId) (p : Proposal) : Decision :=
  if s.proposals.base.now ≥ p.expires then .expired else
    let spec := (MultisigPropose.spec c s.proposals p.account).spec
    if approvedWeight spec (approve a p) < spec.quorum.toNat then .pending else .execute

def outcomeKey (c : Codec) (hash : Nat) (p : Proposal) : Multisig.ExecutionKey :=
  (hash,c.proposal.accountHash p.account,c.proposal.idText p.id)

def outcomeChecks (c : Codec) (dec : Inputs) (s : State) (p : Proposal) : Guards :=
  (Multisig.unreserved c.proposal s.proposals.base p.id,.verification) ::
  match s.proposals.base.callHash with
  | none => []
  | some h =>
    let bytes := dec.outcomeBytes p.account p.id p.bodyHash false s.proposals.base.height h
    [(bytes.isSome,.malformed), ((s.outcomes (outcomeKey c h p)).all (fun old => bytes == some old),.policy)]

def withOutcome (c : Codec) (dec : Inputs) (s : State) (p : Proposal) : State :=
  match s.proposals.base.callHash with
  | none => s
  | some h =>
    let bytes := dec.outcomeBytes p.account p.id p.bodyHash false s.proposals.base.height h
    {s with outcomes := Multisig.fill s.outcomes (outcomeKey c h p) bytes}

def live (c : Codec) (s : State) (owner : AccountId) (i : Nat) : Proposal :=
  Multisig.Cancel.proposal c.proposal s.proposals.base owner i

def before (c : Codec) (dec : Inputs) (a owner : AccountId) (i hash : Nat) (w : World State) : Guards :=
  let s := w.fam
  let b := s.proposals.base
  let p := live c s owner i
  let read := MultisigIdentity.read c.identity s.proposals.names w.ledger owner
  [(w.ledger.account owner,.notFound)] ++ read ++ read ++ [(qualified c s w.authz a owner,.unauthorized)] ++
    Multisig.Cancel.readGuards c.proposal b owner i ++ [(p.bodyHash == hash,.verification)] ++
    match decision c s a p with
    | .expired => storeGuards c.proposal owner ⟨p,.expired,b.now⟩ b ++ outcomeChecks c dec s p
    | .pending => [(checkConsent c dec s p,.policy)] ++
      -- The live row was checked above; storing the new row rechecks it and requires monotone approvals.
      Multisig.rowGuards c.proposal (Multisig.liveKey c.proposal owner i,
        (Multisig.Cancel.rowAt c.proposal b owner i).getD []) ++
      [(p.approvals.all (approve a p).approvals.contains,.policy), ((c.encode (approve a p)).isSome,.malformed)] ++
      outcomeChecks c dec s p
    | .execute => [(checkConsent c dec s p,.policy)]

def after (c : Codec) (dec : Inputs) (a owner : AccountId) (i : Nat) (w : World State) : State :=
  let s := w.fam
  let ps := s.proposals
  let b := ps.base
  let p := live c s owner i
  match decision c s a p with
  | .expired =>
    withOutcome c dec {s with proposals := {ps with base := finish c.proposal owner ⟨p,.expired,b.now⟩ b}} p
  | .pending =>
    let key := Multisig.liveKey c.proposal owner i
    let rows := b.live.map (fun kv => if kv.1 = key then (key,(c.encode (approve a p)).getD []) else kv)
    withOutcome c dec {s with proposals := {ps with base := {b with live := rows}}} p
  | .execute => s

def prepare (c : Codec) (dec : Inputs) (a owner : AccountId) (i hash : Nat) : Prog State Decision := do
  let w ← view
  checks (before c dec a owner i hash w)
  let p := live c w.fam owner i
  let d := decision c w.fam a p
  setFam (after c dec a owner i w)
  return d

theorem prepare_ok {c dec a owner i hash w w' d} :
    (prepare c dec a owner i hash).run w = .ok (d,w') ↔
    (∀ g ∈ before c dec a owner i hash w, g.1 = true) ∧
    d = decision c w.fam a (live c w.fam owner i) ∧ w' = {w with fam := after c dec a owner i w} := by
  isi_ok [prepare, checks_ok] <;> grind

theorem prepare_within (c dec a owner i hash) : (prepare c dec a owner i hash).Within Effects.tables := by
  unfold prepare; effects [checks_within]

theorem prepare_authority {c dec a owner i hash w w' d}
    (h : (prepare c dec a owner i hash).run w = .ok (d,w')) : qualified c w.fam w.authz a owner = true :=
  (prepare_ok.1 h).1 (qualified c w.fam w.authz a owner,.unauthorized) (by simp [before])

theorem quorum_before_execution {c dec a owner i hash w w'}
    (h : (prepare c dec a owner i hash).run w = .ok (.execute,w')) :
    let p := live c w.fam owner i
    let spec := (MultisigPropose.spec c w.fam.proposals p.account).spec
    w.fam.proposals.base.now < p.expires ∧ spec.quorum.toNat ≤ approvedWeight spec (approve a p) := by
  have hd := (prepare_ok.1 h).2.1
  simp only [decision] at hd
  split at hd; · cases hd
  split at hd; · cases hd
  exact ⟨UInt64.not_le.mp (by assumption), Nat.le_of_not_gt (by assumption)⟩

theorem exactly_one_subject (a : AccountId) (p : Proposal) :
    ((approve a p).approvals.count a) = 1 := by
  simp only [approve]
  rw [(List.mergeSort_perm _ _).count_eq a]
  simp [List.count_eq_zero]

end Iroha.Isi.Registry.MultisigApproval
