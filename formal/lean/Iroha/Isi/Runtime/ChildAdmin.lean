import Iroha.Isi.Runtime.AttestSupport

/-! AuthorizeChildRuntimeActionV1: a threshold certificate of the committed child administrators
schedules or cancels a change set of the data-space root, or rotates the administrator policy.
Canonical identities, size bounds and signatures are parameters. -/

namespace Iroha.Isi.Runtime.ChangeSets

structure Endorsement where
  changeSet : Nat
  signer : Nat
  rest : Nat
  deriving DecidableEq

inductive Action
  | schedule (cs : ChangeSet) (provenance : List Endorsement)
  | cancel (id : Nat)
  | rotate (p : AdminPolicy)

structure Plan where
  root : ChildRoot
  policyId : Nat
  revision : Nat
  nonce : Nat
  validFrom : Nat
  validUntil : Nat
  action : Action
  /-- Canonical frame within its byte bound. -/
  sized : Bool

structure Sig where
  signer : Nat
  payload : Nat

structure Cert where
  plan : Plan
  sigs : List Sig
  sized : Bool

structure Keys where
  policyId : AdminPolicy → Nat
  signed : Plan → Sig → Bool
  endorsed : Endorsement → Bool
  fingerprint : Cert → Nat
  attFingerprint : Attestation → Nat

def ascending : List Nat → Bool
  | [] => true
  | [_] => true
  | a :: b :: l => decide (a < b) && ascending (b :: l)

def rootOk (r : ChildRoot) : Bool := r.dataspace != 0 && r.instanceId != 0

def noticeOk (p : AdminPolicy) : Bool :=
  decide (p.activation.blocks ≤ p.disable.blocks) && decide (p.activation.ms ≤ p.disable.ms) &&
    decide (p.activation.cushion ≤ p.disable.cushion)

def provenanceOk : Option (List Nat × Nat) → Bool
  | none => true
  | some (signers, t) => decide (signers.length ≤ 64) && !signers.isEmpty && ascending signers &&
      t != 0 && decide (t ≤ signers.length)

/-- `ChildRuntimeAdminPolicyV1::validate`. -/
def policyOk (p : AdminPolicy) : Bool :=
  p.revision != 0 && !p.admins.isEmpty && decide (p.admins.length ≤ 64) && ascending p.admins &&
    p.threshold != 0 && decide (p.threshold ≤ p.admins.length) &&
    p.activation.blocks != 0 && noticeOk p && provenanceOk p.provenance && p.sized

def actionOk (root : ChildRoot) (revision : Nat) : Action → Bool
  | .schedule cs prov => cs.network == root.network && cs.root == .dataspace root.dataspace &&
      decide (2 ≤ cs.effective) && decide (prov.length ≤ 64)
  | .cancel _ => true
  | .rotate next => policyOk next && decide (revision + 1 ≤ u64Max) && next.revision == revision + 1

/-- `ChildRuntimeAdminPlanV1::validate`. -/
def planOk (p : Plan) : Bool :=
  rootOk p.root && p.revision != 0 && p.policyId != 0 && p.validFrom != 0 &&
    decide (p.validFrom < p.validUntil) && actionOk p.root p.revision p.action && p.sized

/-- `direct::consume`: the sole original signed instruction, consumed before any check. -/
def consumeGuards (tag digest : Nat) (s : State) : Guards :=
  [(s.childEntry.isSome, .unauthorized),
   (s.ordinary && s.childEntry.any (fun e => e.1 == tag), .policy),
   (s.childEntry.any (fun e => e.2 == digest), .policy)]

/-- `committed_authority`. -/
def authorityGuards (s : State) : Guards :=
  [(s.ordinary, .policy), (s.childService, .closed), (s.identity.isSome, .policy),
   (s.foundation, .policy), (s.admin.isSome, .policy),
   (s.admin.all (fun m => rootOk m.root && policyOk m.policy), .malformed),
   (s.admin.all (fun m => s.identity == some m.root), .policy)]

/-- `verify_against`. -/
def certificateGuards (k : Keys) (cert : Cert) (m : Admin) (height : Nat) : Guards :=
  let p := cert.plan
  [(rootOk m.root && policyOk m.policy, .malformed), (p.root == m.root, .policy),
   (p.revision == m.policy.revision && p.policyId == k.policyId m.policy, .policy),
   (p.nonce == m.nextNonce && m.nextNonce != u64Max, .policy),
   (decide (p.validFrom ≤ height) && decide (height < p.validUntil), .policy),
   (!cert.sigs.isEmpty && decide (cert.sigs.length ≤ 64) && ascending (cert.sigs.map Sig.signer), .malformed),
   (cert.sized, .malformed), (planOk p, .malformed), (cert.sigs.all (k.signed p), .verification),
   (decide (m.policy.threshold ≤ cert.sigs.length), .unauthorized),
   (cert.sigs.all (fun g => m.policy.admins.contains g.signer), .unauthorized)]

def noticeFor (p : AdminPolicy) (cs : ChangeSet) : Notice := if cs.disables then p.disable else p.activation

def endorsedBy (k : Keys) (signers : List Nat) (cs : ChangeSet) (es : List Endorsement) : Nat :=
  ((es.filter (fun e => e.changeSet == cs.id && signers.contains e.signer && k.endorsed e)).map
    Endorsement.signer).eraseDups.length

def provenanceMet (k : Keys) (p : AdminPolicy) (cs : ChangeSet) (es : List Endorsement) : Bool :=
  match p.provenance with
  | some (signers, t) => decide (t ≤ endorsedBy k signers cs es)
  | none => es.isEmpty

def ownRoot (m : Admin) (cs : ChangeSet) : Bool :=
  cs.network == m.root.network && cs.root == .dataspace m.root.dataspace

/-- `prepare_action` after the certificate. -/
def actionGuards (c : Crypto) (k : Keys) (index : List Nat) (m : Admin) (s : State) : Action → Guards
  | .schedule cs prov =>
    [(decide (s.height ≤ cs.effective) &&
        decide ((noticeFor m.policy cs).blocks ≤ cs.effective - s.height), .policy),
     ((s.records cs.id).isNone, .alreadyExists), (provenanceMet k m.policy cs prov, .verification),
     (index.all (fun i => (s.records i).all (fun r => r.status != .scheduled || ownRoot m r.changeSet)), .policy),
     (c.projects .committed s.selection (due s index cs.effective) cs, .policy),
     (validWindow cs.effective (if cs.spartan then 1 else m.policy.window), .policy)]
  | .cancel id =>
    [((s.records id).isSome, .notFound),
     ((s.records id).all (fun r => r.status == .scheduled && ownRoot m r.changeSet), .policy)]
  | .rotate _ => []

/-- The committed tables after the action. -/
def applyAction (m : Admin) (s : State) (a : Action) : State :=
  let spent := { m with nextNonce := m.nextNonce + 1 }
  let s := { s with childEntry := none }
  match a with
  | .schedule cs _ =>
    { s with
      records := put s.records cs.id (some ⟨cs, .scheduled, s.nowMs, s.height, s.nowMs, noticeFor m.policy cs,
        (if cs.spartan then 1 else m.policy.window), []⟩)
      containments := reviewed s cs
      admin := some spent }
  | .cancel id =>
    { s with
      records := put s.records id ((s.records id).map (fun r => { r with status := .cancelled s.height }))
      admin := some spent }
  | .rotate p => { s with admin := some { spent with policy := p } }

def authorizeTag : Nat := 0
def attestTag : Nat := 1

def authorizeGuards (c : Crypto) (k : Keys) (index : List Nat) (cert : Cert) (s : State) : Guards :=
  consumeGuards authorizeTag (k.fingerprint cert) s ++ authorityGuards s ++
  match s.admin with
  | some m => certificateGuards k cert m s.height ++
      [(decide (m.nextNonce + 1 ≤ u64Max), .arithmetic)] ++ actionGuards c k index m s cert.plan.action
  | none => []

def authorize (c : Crypto) (k : Keys) (index : List Nat) (_ : AccountId) (cert : Cert) : Prog State Unit :=
  update (fun w => authorizeGuards c k index cert w.fam) (fun w =>
    match w.fam.admin with
    | some m => applyAction m w.fam cert.plan.action
    | none => w.fam)

/-- Everything a successful authorization satisfied against the committed administrators `m`. -/
structure Authorized (c : Crypto) (k : Keys) (index : List Nat) (cert : Cert) (m : Admin) (s : State) :
    Prop where
  source : ∀ g ∈ consumeGuards authorizeTag (k.fingerprint cert) s, g.1 = true
  service : ∀ g ∈ authorityGuards s, g.1 = true
  certificate : ∀ g ∈ certificateGuards k cert m s.height, g.1 = true
  spendable : m.nextNonce + 1 ≤ u64Max
  action : ∀ g ∈ actionGuards c k index m s cert.plan.action, g.1 = true

theorem authorize_ok (c k index who cert) (w w' : World State) :
    (authorize c k index who cert).run w = .ok ((), w') ↔
      ∃ m, w.fam.admin = some m ∧ Authorized c k index cert m w.fam ∧
        w' = { w with fam := applyAction m w.fam cert.plan.action } := by
  rw [authorize, update_ok]
  simp only [authorizeGuards, List.forall_mem_append]
  cases h : w.fam.admin with
  | none =>
    simp only [reduceCtorEq, false_and, exists_false, iff_false, not_and]
    rintro ⟨⟨_, ha⟩, _⟩
    have := ha (w.fam.admin.isSome, .policy) (by simp [authorityGuards])
    simp [h] at this
  | some m =>
    simp only [List.forall_mem_append, List.forall_mem_cons, List.not_mem_nil, false_implies,
      implies_true, and_true, decide_eq_true_eq, Option.some.injEq, exists_eq_left']
    constructor
    · rintro ⟨⟨⟨h1, h2⟩, ⟨h3, h4⟩, h5⟩, rfl⟩; exact ⟨⟨h1, h2, h3, h4, h5⟩, rfl⟩
    · rintro ⟨q, rfl⟩; exact ⟨⟨⟨q.source, q.service⟩, ⟨q.certificate, q.spendable⟩, q.action⟩, rfl⟩

theorem authorize_within (c k index who cert) : (authorize c k index who cert).Within Effects.tables :=
  update_within _ _

end Iroha.Isi.Runtime.ChangeSets
