import Iroha.Isi.Privacy.PgcSnapshot

/-! A PGC payment rewrites the complete encrypted account table in one namespace. Its public
keys, public supply and bootstrap invariant are conserved. The native verifier yields only
ciphertexts. All successor keys, provenance, roots and prefix pruning are ledger operations. -/
namespace Iroha.Isi.Privacy.PgcPayment
open PgcSnapshot
open Pgc (Account)

structure Statement where
  pool : Nat
  currentRoot : Nat
  epoch : Nat
  nextRoot : Nat
  nextEpoch : Nat
  keys : List Nat
  transfers : List (Nat × Nat)
  recipients : Nat

abbrev Envelope := Submission.Envelope Statement

structure Native extends Submission.Crypto Statement, Hashes where
  /-- Cryptographic verifier over the network-bound signed statement, trusted ciphertexts,
  public aggregate and its two bootstrap authentication digests. -/
  verify : Envelope → Nat → Pgc.InvariantRow → List Account → Option (List (Nat × Nat))

structure State where
  runtime : Submission.State
  tables : Tables

def group (s : Statement) : RootGroup := ⟨.pgc,.pool s.pool,.pgc⟩

def body (p : Statement) : List (Bool × Err) :=
  [(p.pool != 0 && p.currentRoot != 0 && epochValid p.epoch, .malformed),
   (p.nextRoot != 0 && p.nextRoot != p.currentRoot && p.nextEpoch == p.epoch + 1 &&
       decide (p.nextEpoch ≤ u64Max), .malformed),
   ([16,32,64].contains p.keys.length && p.transfers.length == p.keys.length, .policy),
   (p.keys.all (· != 0) && decide (p.keys.Pairwise (· < ·)) &&
       p.transfers.all (fun (l,r) => l != 0 && r != 0), .malformed),
   (decide (0 < p.recipients ∧ p.recipients ≤ min 8 (p.keys.length - 1)), .policy)]

def current (t : Tables) (g : RootGroup) := (t.accounts g).map Prod.fst

def verified (c : Native) (e : Envelope) (s : State) :=
  let g := group e.statement
  c.verify e (s.runtime.genesis.getD 0) (invAt s.tables g) (current s.tables g)

def nextAccounts (c : Native) (e : Envelope) (s : State) : List Account :=
  ((current s.tables (group e.statement)).zip ((verified c e s).getD [])).map
    (fun (a,l,r) => ⟨a.key,l,r⟩)

def newEntry (c : Native) (e : Envelope) (s : State) : Entry :=
  let p := e.statement
  let g := group p
  ⟨p.nextEpoch,p.nextRoot,.successor e.statementDigest s.runtime.ctx.height s.runtime.budget.txActions
      p.epoch p.currentRoot ((c.invariant g (invAt s.tables g)).getD 0)⟩

def newHead (c : Native) (e : Envelope) (s : State) : Head :=
  let g := group e.statement
  let old := (s.tables.heads g).getD default
  let history := s.tables.history g
  let removed := history.length+1 - s.runtime.consensus.retention
  ⟨newEntry c e s,((history.take removed).getLast?.map Entry.key).orElse (fun _ => old.anchor),
   old.count+1-removed⟩

def checks (c : Native) (a : AccountId) (e : Envelope) (s : State) : List (Bool × Err) :=
  let p := e.statement
  let g := group p
  let t := s.tables
  let h := (t.heads g).getD default
  let limits := (Submission.currentLimits s.runtime .pgc).values
  let as := current t g
  let inv := invAt t g
  let next := nextAccounts c e s
  Submission.preflight .pgc c.toCrypto a e s.runtime ++
  PgcSnapshot.checks c.toHashes t g s.runtime.consensus.current.retainedRootCount ++
  Submission.verifierChecks .pgc c.toCrypto e s.runtime
    [(decide (p.keys.length ≤ limits.headD 0 ∧ p.recipients ≤ limits[1]?.getD 0), .policy)] (body p) ++
  [(h.root == p.currentRoot && h.epoch == p.epoch, .policy),
   ((t.history g).any (fun row => row.key == h.toEntry.key), .policy),
   (as.map Account.key == p.keys, .policy), (c.root g p.epoch inv.supply as == some p.currentRoot, .policy),
   (p.keys.all c.point && p.transfers.all (fun (l,r) => c.point l && c.point r), .verification),
   ((verified c e s).any (fun cs => cs.length == as.length), .verification),
   (canonical c.toHashes next && c.root g p.nextEpoch inv.supply next == some p.nextRoot, .verification),
   (next.map Account.key == as.map Account.key, .policy), ((newEntry c e s).valid, .policy),
   (s.runtime.consensus.retention != 0 && (t.history g).all (fun row => decide (row.epoch < p.nextEpoch)), .policy),
   (headValid (newHead c e s), .policy)]

def after (c : Native) (e : Envelope) (s : State) : State :=
  let p := e.statement
  let g := group p
  let history := s.tables.history g
  let i := s.runtime.budget.txActions
  let cap := s.runtime.consensus.retention
  {runtime := Submission.charge s.runtime ((c.frame e).getD 0)
   tables := {s.tables with
     history := putRow s.tables.history g (history.drop (history.length+1-cap) ++ [newEntry c e s])
     heads := putRow s.tables.heads g (some (newHead c e s))
     accounts := putRow s.tables.accounts g ((nextAccounts c e s).map
       (fun a => (a,p.nextEpoch,.payment e.statementDigest s.runtime.ctx.height i)))}}

def exec (c : Native) (a : AccountId) (e : Envelope) : Prog State Unit := do
  let w ← view
  checkAll (checks c a e w.fam)
  setFam (after c e w.fam)

theorem success (c : Native) (a : AccountId) (e : Envelope) (w w' : World State) :
    (exec c a e).run w = .ok ((),w') ↔ (∀ g ∈ checks c a e w.fam, g.1 = true) ∧
    w' = {w with fam := after c e w.fam} := by isi_ok [exec,checkAll_ok]

theorem within (c : Native) (a : AccountId) (e : Envelope) : (exec c a e).Within Effects.tables := by
  unfold exec
  effects [checkAll_within]

theorem authority (h : (exec c a e).run w = .ok ((),out)) :
    ∃ b src, w.fam.runtime.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
      a = src.signer ∧ w.fam.runtime.directIndex = some src.instructionIndex :=
  Submission.bound_source (((success ..).1 h).1 (Submission.bound w.fam.runtime a e.ctx.intent (c.signedHash e), .unauthorized) (by simp [checks,Submission.preflight]))

theorem conservation (h : (exec c a e).run w = .ok ((),out)) (g : RootGroup) :
    out.fam.tables.invariants = w.fam.tables.invariants ∧ out.ledger = w.ledger ∧
    (current out.fam.tables g).map Account.key = (current w.fam.tables g).map Account.key := by
  obtain ⟨hv,rfl⟩ := (success ..).1 h
  refine ⟨rfl,rfl,?_⟩
  by_cases he : g = group e.statement
  · subst g
    have hk := hv ((nextAccounts c e w.fam).map Account.key == (current w.fam.tables (group e.statement)).map Account.key, .policy) (by simp [checks])
    simpa [after,current,putRow,List.map_map,Function.comp_def] using beq_iff_eq.mp hk
  · simp [after,current,putRow,he]

inductive Reachable (start : World State) : World State → Prop
  | initial : Reachable start start
  | payment : Reachable start w → (exec c a e).run w = .ok ((),out) → Reachable start out

theorem fixed_pool (h : Reachable start out) (g : RootGroup) :
    out.fam.tables.invariants = start.fam.tables.invariants ∧ out.ledger = start.ledger ∧
    (current out.fam.tables g).map Account.key = (current start.fam.tables g).map Account.key := by
  induction h with
  | initial => exact ⟨rfl,rfl,rfl⟩
  | payment _ hs ih =>
    obtain ⟨hi,hl,hk⟩ := conservation hs g
    exact ⟨hi.trans ih.1, hl.trans ih.2.1, hk.trans ih.2.2⟩

theorem reachable_payment (hr : Reachable start w) (hs : (exec c a e).run w = .ok ((),out)) (g : RootGroup) :
    out.fam.tables.invariants = start.fam.tables.invariants ∧ out.ledger = start.ledger ∧
    (current out.fam.tables g).map Account.key = (current start.fam.tables g).map Account.key :=
  fixed_pool (.payment hr hs) g

isi "iroha.privacy.submit_proof.v1" / "AnonymousPgcPayment" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::VerifiedPrivacyLedgerEffectsV1::AnonymousPgcPayment(effect) =>", "crates/iroha_core_privacy/src/privacy_state.rs::pub fn load_privacy_pgc_pool_snapshot_v1(", "crates/iroha_core_privacy/src/privacy_state.rs::fn validate_pgc_retained_root_chain_v1(", "crates/iroha_core_privacy/src/privacy_verifier.rs::fn verify_anonymous_pgc_payment_v1(", "crates/iroha_core_privacy/src/privacy_state/pgc_account_root.rs::pub fn derive_privacy_pgc_account_state_root_v1(", "crates/iroha_data_model/src/privacy/statements.rs::fn validate_anonymous_pgc("]
  model := exec
  characterization := [success]
  effects := [within]
  authority := [authority]
  conservation := [conservation]
  invariant := [reachable_payment]

end Iroha.Isi.Privacy.PgcPayment
