import Iroha.Isi.Registry.MultisigApproval
import Iroha.Isi.Registry.DeferredFee
import Iroha.Isi.Registry.Backing

/-! Deferred dispatch on a quorum-reaching approval. The executor is supplied as a family
of actual Core programs so arbitrary inner instructions can change the ledger and every
shared table. The proposal's exact bytes are interpreted in list order, with the multisig
subject as authority. Per-ISI execution and its executor instrumentation belong to the
supplied program. The external environment can contain the other ISI families' tables. -/
namespace Iroha.Isi.Registry.MultisigExecute
open Metadata
open Multisig (Bytes Proposal)
open MultisigApproval (Inputs Decision)
open MultisigPropose (Codec)

structure State (extra : Type) where
  approval : MultisigApproval.State
  fee : DeferredFee.Tables
  stack : List (AccountId × Nat)
  scopes : List (Option DeferredCapture.Expectation)
  rest : extra

abbrev Executor (extra : Type) := AccountId → Bytes → Prog (State extra) Unit

def projected (w : World (State x)) : World MultisigApproval.State := ⟨w.ledger,w.authz,w.fam.approval⟩

def expectation (dec : Inputs) (s : MultisigApproval.State) (p : Proposal) :=
  ((s.proposals.base.consents (p.account,p.id)).bind dec.consentRow).bind MultisigApproval.Consent.captured

def entering (c : Codec) (dec : Inputs) (fee : DeferredFee.Codec) (owner : AccountId) (p : Proposal)
    (s : State x) : State x :=
  let a := s.approval
  let ps := a.proposals
  let b := ps.base
  let active := DeferredCapture.enabled ps.context == some true
  let t : Multisig.Terminal := ⟨p,.finalized,b.now⟩
  {s with approval := {a with proposals := {ps with base := Multisig.finish c.proposal owner t b}}
          fee := DeferredFee.bindMarker fee s.fee p.body
          stack := s.stack ++ [(owner,p.id)]
          scopes := if active then s.scopes ++ [expectation dec a p] else s.scopes}

def entryGuards (c : Codec) (fee : DeferredFee.Codec) (owner : AccountId) (p : Proposal)
    (w : World (State x)) : Guards :=
  let s := w.fam
  let b := s.approval.proposals.base
  DeferredFee.policyChecks s.fee w.ledger b.height b.now ++ DeferredFee.markerChecks fee s.fee b.now p.body ++
    [(!s.stack.contains (owner,p.id),.policy),(decide (s.stack.length < 64),.policy)] ++
    Multisig.storeGuards c.proposal owner ⟨p,.finalized,b.now⟩ b

def children (run : Executor x) (owner : AccountId) : List Bytes → Prog (State x) Unit
  | [] => pure ()
  | b :: tail => do run owner b; children run owner tail

def Dispatch (run : Executor x) (owner : AccountId) : List Bytes → World (State x) → World (State x) → Prop
  | [], w, v => v = w
  | b :: tail, w, v => ∃ mid, (run owner b).run w = .ok ((),mid) ∧ Dispatch run owner tail mid v

theorem children_ok (run : Executor x) (a bs) (w v : World (State x)) {u : Unit} :
    (children run a bs).run w = .ok (u,v) ↔ Dispatch run a bs w v := by
  cases u
  induction bs generalizing w v with
  | nil => isi_ok [children,Dispatch]
  | cons b rest ih =>
    simp only [children,bind_ok_iff,Dispatch,ih]
    constructor
    · rintro ⟨⟨⟩,m,h,t⟩; exact ⟨m,h,t⟩
    · rintro ⟨m,h,t⟩; exact ⟨(),m,h,t⟩

theorem children_within (run : Executor x) {fx} (good : ∀ a b, (run a b).Within fx) (a bs) :
    (children run a bs).Within fx := by
  induction bs with
  | nil => exact Prog.Within.pure _
  | cons b _ ih => exact Prog.Within.bind (good a b) (fun _ => ih)

def executedBytes (dec : Inputs) (s : State x) (p : Proposal) (h : Nat) :=
  dec.outcomeBytes p.account p.id p.bodyHash true s.approval.proposals.base.height h

/-- The inner instructions ran in between, so the outcome checks the reservation again. -/
def exitGuards (c : Codec) (dec : Inputs) (p : Proposal) (s : State x) : Guards :=
  (Multisig.unreserved c.proposal s.approval.proposals.base p.id,.verification) ::
  match s.approval.proposals.base.callHash with
  | none => []
  | some h =>
    let bs := executedBytes dec s p h
    [(bs.isSome,.malformed),((s.approval.outcomes (MultisigApproval.outcomeKey c h p)).all (fun b => bs == some b),.policy)]

def leaving (c : Codec) (dec : Inputs) (p : Proposal) (depth : Nat) (s : State x) : State x :=
  let a := s.approval
  let outcomes := match a.proposals.base.callHash with
    | none => a.outcomes
    | some h => Multisig.fill a.outcomes (MultisigApproval.outcomeKey c h p) (executedBytes dec s p h)
  {s with approval := {a with outcomes}, stack := s.stack.dropLast, scopes := s.scopes.take depth}

def commit (run : Executor x) (c : Codec) (dec : Inputs) (fee : DeferredFee.Codec) (owner : AccountId)
    (p : Proposal) : Prog (State x) Unit := do
  let w ← view
  checks (entryGuards c fee owner p w)
  setFam (entering c dec fee owner p w.fam)
  children run owner p.body
  let v ← view
  checks (exitGuards c dec p v.fam)
  setFam (leaving c dec p w.fam.scopes.length v.fam)

def Done (run : Executor x) (c : Codec) (dec : Inputs) (fee : DeferredFee.Codec) (owner : AccountId)
    (p : Proposal) (w v : World (State x)) : Prop :=
  (∀ g ∈ entryGuards c fee owner p w, g.1 = true) ∧
  ∃ post, Dispatch run owner p.body {w with fam := entering c dec fee owner p w.fam} post ∧
    (∀ g ∈ exitGuards c dec p post.fam, g.1 = true) ∧ v = {post with fam := leaving c dec p w.fam.scopes.length post.fam}

theorem commit_ok (run : Executor x) (c dec fee owner p) (w v : World (State x)) {u : Unit} :
    (commit run c dec fee owner p).run w = .ok (u,v) ↔ Done run c dec fee owner p w v := by
  cases u; isi_ok [commit,Done,checks_ok,children_ok]

theorem commit_within (run : Executor x) {fx : Effects} (hf : fx.fam = true)
    (good : ∀ a b, (run a b).Within fx) (c dec fee owner p) :
    (commit run c dec fee owner p).Within fx := by
  exact Prog.Within.bind Prog.Within.view (fun _ => Prog.Within.bind (checks_within _) (fun _ =>
    Prog.Within.bind (Prog.Within.setFam hf _) (fun _ => Prog.Within.bind (children_within run good _ _) (fun _ =>
    Prog.Within.bind Prog.Within.view (fun _ => Prog.Within.bind (checks_within _) (fun _ => Prog.Within.setFam hf _))))))

end Iroha.Isi.Registry.MultisigExecute
