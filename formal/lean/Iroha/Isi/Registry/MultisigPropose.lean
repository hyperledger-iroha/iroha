import Iroha.Isi.Registry.MultisigIdentity
import Iroha.Isi.Registry.DeferredCapture

/-! Native multisig proposal creation after decoded CustomInstruction selection. State holds
the complete keyed proposal and consent bytes, native specification, role bindings and both
runtime selections. A registered signatory and either direction of the signatory-role link
qualify to propose. The nonce is consumed even when the canonical slot contains malformed bytes. -/

namespace Iroha.Isi.Registry.MultisigPropose
open Metadata
open Multisig (Bytes Proposal liveKey)
open MultisigIdentity (AccountSpec Row Names)

inductive Carrier where
  | ordinary | bootstrapPrivacy | submitPrivacy | schedulePrivacy
  /-- Immediate typed ISIs in a Register<Trigger> instructions body, proved overlay or batch.
  Bytecode, Custom JSON and contract calls contain no statically nested ISIs. -/
  | registerTrigger (children : List Carrier)

mutual
def needsGrammar : Carrier → Bool
  | .ordinary => false
  | .bootstrapPrivacy | .submitPrivacy | .schedulePrivacy => true
  | .registerTrigger children => childrenNeed children

def childrenNeed : List Carrier → Bool
  | [] => false
  | c :: cs => needsGrammar c || childrenNeed cs
end

structure Storage where
  ns : String
  shape : Nat
  value : Nat
  projection : Nat
  initial : Option Bytes
  deriving DecidableEq

structure Grammar where
  expected : List Storage
  compiled : List (Nat × Storage)

def Grammar.enabled (g : Grammar) (s : DeferredCapture.Selection) : Bool :=
  g.expected.all fun expected =>
    match g.compiled.filter (fun (id,actual) => actual.ns == expected.ns && s.installed.contains id) with
    | [(_,actual)] => actual == expected
    | _ => false

structure Instruction where
  raw : Bytes
  wire : Option String
  carrier : Carrier

structure Args where
  owner : AccountId
  nonce : Nat
  body : List Instruction
  /-- Presence denotes the typed NonZeroU64 input. -/
  ttl : Option {n : UInt64 // n ≠ 0}

structure Codec where
  identity : MultisigIdentity.Codecs
  proposal : Multisig.Codec
  hash : List Bytes → Nat
  encode : Proposal → Option Bytes
  /-- Canonical representation of the typed deferred-consent row. The map insertion is infallible. -/
  encodeConsent : AccountId → Nat → DeferredCapture.Expectation → Bytes

structure State where
  base : Multisig.State
  names : Names
  grammar : Grammar
  context : DeferredCapture.Context

def spec (c : Codec) (s : State) (a : AccountId) : Row :=
  (MultisigIdentity.lookup c.identity s.names a).getD default

def authorized (c : Codec) (s : State) (z : Authz) (who owner : AccountId) : Bool :=
  let row := spec c s owner
  who == owner || row.spec.members.any (fun (a,_) => a == who) ||
    (z.roles who).contains (MultisigIdentity.role c.identity s.names row.home owner) ||
    (z.roles owner).contains (MultisigIdentity.role c.identity s.names row.home who)

def duration (c : Codec) (s : State) (i : Args) := (i.ttl.map Subtype.val).getD (spec c s i.owner).spec.ttl

def proposal (c : Codec) (s : State) (who : AccountId) (i : Args) : Proposal :=
  let body := i.body.map Instruction.raw
  ⟨s.base.network,i.owner,i.nonce,c.proposal.deriveId s.base.network i.owner i.nonce,
   c.hash body,i.ttl.map Subtype.val,body,s.base.now,s.base.now + duration c s i,[who]⟩

def consent (s : State) (i : Args) :=
  DeferredCapture.prepare {s.context with height := s.base.height} (i.body.map Instruction.wire) false

def guards (c : Codec) (who : AccountId) (i : Args) (w : World State) : Guards :=
  let s := w.fam
  let p := proposal c s who i
  let key := liveKey c.proposal i.owner p.id
  let read := MultisigIdentity.read c.identity s.names w.ledger i.owner
  (i.body.map (fun inst => (!needsGrammar inst.carrier || s.grammar.enabled s.context.executing,Err.policy))) ++
  [(w.ledger.account i.owner,.notFound)] ++ read ++
  [((spec c s i.owner).spec.members.all (fun (a,_) => (c.identity.single a).isSome),.policy)] ++
  read ++ [(authorized c s w.authz who i.owner,.unauthorized),
    (i.ttl.all (fun t => t.val ≤ (spec c s i.owner).spec.ttl),.policy),
    (Multisig.unreserved c.proposal s.base p.id && !(s.base.live.any (fun (k,_) => k == key)) &&
      (s.base.terminals key).isNone,.alreadyExists),
    (decide (s.base.now.toNat + (duration c s i).toNat < 2^64),.arithmetic),
    ((consent s i).isSome,.policy), ((c.encode p).isSome,.malformed)]

def after (c : Codec) (who : AccountId) (i : Args) (w : World State) : State :=
  let s := w.fam
  let p := proposal c s who i
  let key := liveKey c.proposal i.owner p.id
  let values := ((key,(c.encode p).getD []) :: s.base.live).mergeSort
    (fun x y => x.1.1 < y.1.1 || (x.1.1 == y.1.1 && x.1.2 ≤ y.1.2))
  let rows := match consent s i with
    | some (some e) => put s.base.consents (i.owner,p.id) (some (c.encodeConsent i.owner p.bodyHash e))
    | _ => s.base.consents
  {s with base := {s.base with live := values, consents := rows}}

def exec (c : Codec) (who : AccountId) (i : Args) : Prog State Unit :=
  update (guards c who i) (after c who i)

theorem exec_ok (c : Codec) (who : AccountId) (i : Args) (w w' : World State) :
    (exec c who i).run w = .ok ((),w') ↔
      (∀ g ∈ guards c who i w, g.1 = true) ∧ w' = {w with fam := after c who i w} := update_ok ..

theorem exec_within (c : Codec) (who : AccountId) (i : Args) : (exec c who i).Within Effects.tables :=
  update_within _ _

theorem exec_authority {c who i w w'} (h : (exec c who i).run w = .ok ((),w')) :
    authorized c w.fam w.authz who i.owner = true :=
  ((exec_ok ..).1 h).1 (authorized c w.fam w.authz who i.owner,.unauthorized)
    (by simp [guards])

theorem no_replay {c who i w w'} (h : (exec c who i).run w = .ok ((),w')) (other : AccountId)
    (j : Args) (owner : j.owner = i.owner) (nonce : j.nonce = i.nonce) (w'' : World State) :
    (exec c other j).run w' ≠ .ok ((),w'') := by
  obtain ⟨_,rfl⟩ := (exec_ok ..).1 h
  intro h'
  have gs := ((exec_ok ..).1 h').1
  let key := liveKey c.proposal i.owner (c.proposal.deriveId w.fam.base.network i.owner i.nonce)
  have mem : ((after c who i w).base.live).any (fun e => e.1 == key) = true := by
    apply List.any_eq_true.mpr
    exact ⟨(key,(c.encode (proposal c w.fam who i)).getD []), by simp [after, key, proposal], by simp⟩
  have bad := gs (false,.alreadyExists) (by simp [guards,after,proposal,key,owner,nonce] at mem ⊢)
  cases bad

/-- A nonce whose occurrence the Taira checkpoint reserved cannot be proposed again. -/
theorem not_reserved {c who i w w'} (h : (exec c who i).run w = .ok ((),w')) :
    Multisig.unreserved c.proposal w.fam.base
      (c.proposal.deriveId w.fam.base.network i.owner i.nonce) = true := by
  let key := liveKey c.proposal i.owner (c.proposal.deriveId w.fam.base.network i.owner i.nonce)
  have g := ((exec_ok ..).1 h).1
    (Multisig.unreserved c.proposal w.fam.base (c.proposal.deriveId w.fam.base.network i.owner i.nonce) &&
      !(w.fam.base.live.any (fun (k,_) => k == key)) && (w.fam.base.terminals key).isNone,.alreadyExists)
    (by simp [guards, proposal, key])
  simp only [Bool.and_eq_true] at g
  exact g.1.1

isi "iroha.custom" / "Propose" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn execute_propose(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn execute_propose_with_consent(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn resolve_signatory_account(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn multisig_spec(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn multisig_home_domain(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn multisig_role_for(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn account_role_suffix(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn store_multisig_proposal_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig_fee_proposal.rs::pub fn fee_proposal_key_is_unused",
    "crates/iroha_core/src/smartcontracts/isi/multisig/reservations.rs::pub(super) fn ensure_unused(",
    "crates/iroha_core/src/smartcontracts/isi/multisig_fee_proposal.rs::fn validate_registered_account_state",
    "crates/iroha_core/src/smartcontracts/isi/multisig_fee_proposal.rs::pub fn read_registered_account_state",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn prepare_multisig(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::fn capture(",
    "crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn capture(",
    "crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn check_at(",
    "crates/iroha_data_model/src/runtime/definition.rs::pub fn check_closure(",
    "crates/iroha_data_model/src/runtime/axt_source_receipts.rs::pub const MODULE:",
    "crates/iroha_data_model/src/runtime/axt_source_receipts.rs::pub const SERVICE:",
    "crates/iroha_data_model/src/runtime/axt_source_receipts.rs::pub const SERVICE_CLOSURE:",
    "crates/iroha_data_model/src/runtime/axt_source_receipts.rs::pub(super) fn selected_in(",
    "crates/iroha_data_model/src/runtime/definition.rs::pub fn typed_dependencies(",
    "crates/iroha_core/src/runtime/ironwood.rs::pub(crate) fn enabled(",
    "crates/iroha_core/src/runtime/ironwood/admission.rs::pub(crate) fn instructions(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn service_enabled("]
  model := exec
  characterization := [exec_ok]
  effects := [exec_within]
  authority := [exec_authority]
  invariant := [no_replay, not_reserved]

end Iroha.Isi.Registry.MultisigPropose
