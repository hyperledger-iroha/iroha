import Iroha.Isi.Registry.MultisigTerminal

/-! Cancellation follows approval links only while pruning expired occurrences. The traversal
retains the order of inner instructions and enforces both the 64-frame bound and active-path
cycle detection. Decode distinguishes an unfinished local read from a completed nonmatch. -/

namespace Iroha.Isi.Registry.Multisig.Cancel
open Metadata (checks checks_ok checks_within)

inductive Inner where
  | approve (account : AccountId) (proposal : Nat)
  | cancel
  | other
  | deferred
  deriving DecidableEq

/-- Projection of canonical native JSON decoding. A rejected non-multisig instruction is Other.
The selection's additional rule affects Propose only, also Other in both scans here. -/
abbrev Classify := Bytes → Inner

def rowAt (c : Codec) (s : State) (a : AccountId) (i : Nat) : Option Bytes := s.live.lookup (liveKey c a i)

def proposal (c : Codec) (s : State) (a : AccountId) (i : Nat) : Proposal :=
  ((rowAt c s a i).bind c.decode).getD default

def readGuards (c : Codec) (s : State) (a : AccountId) (i : Nat) : Metadata.Guards :=
  let bytes := rowAt c s a i
  let p := proposal c s a i
  [(unreserved c s i, .verification), (bytes.isSome, .notFound)] ++ rowGuards c (liveKey c a i, bytes.getD []) ++
    [(p.account == a && p.id == i, .verification), (p.network == s.network, .verification)]

def read (c : Codec) (a : AccountId) (i : Nat) : Prog State Proposal := do
  let w ← view
  checks (readGuards c w.fam a i)
  pure (proposal c w.fam a i)

theorem read_ok {c a i w w' p} : (read c a i).run w = .ok (p,w') ↔
    (∀ g ∈ readGuards c w.fam a i, g.1 = true) ∧ p = proposal c w.fam a i ∧ w' = w := by
  isi_ok [read, checks_ok]

theorem read_within {c a i} : (read c a i).Within Effects.tables := by
  unfold read; effects [checks_within]

def Readable (c : Codec) (s : State) (a : AccountId) (i : Nat) :=
  ∀ g ∈ readGuards c s a i, g.1 = true

theorem readable_key {c s a i} (h : Readable c s a i) :
    (proposal c s a i).account = a ∧ (proposal c s a i).id = i := by
  have hx := h (((proposal c s a i).account == a) && ((proposal c s a i).id == i), .verification)
    (by simp [readGuards])
  simpa using hx

def terminalize (c : Codec) (entry : AccountId) (p : Proposal) (status : Status) : Prog State Unit := do
  let w ← view
  let t := ⟨p, status, w.fam.now⟩
  checks (storeGuards c entry t w.fam)
  setFam (finish c entry t w.fam)

theorem terminalize_ok {c entry p status w w'} {u : Unit} :
    (terminalize c entry p status).run w = .ok (u,w') ↔
      (∀ g ∈ storeGuards c entry ⟨p,status,w.fam.now⟩ w.fam, g.1 = true) ∧
      w' = {w with fam := finish c entry ⟨p,status,w.fam.now⟩ w.fam} := by
  isi_ok [terminalize, checks_ok]

theorem row_finished (c : Codec) (s : State) (entry : AccountId) (t : Terminal) :
    rowAt c (finish c entry t s) t.p.account t.p.id = none := by
  simp [rowAt, finish, terminalKey, List.lookup_eq_none_iff]
  exact fun _ _ _ _ h => Ne.symm h

theorem terminalize_removes {c entry p status w w'} (h : (terminalize c entry p status).run w = .ok ((),w')) :
    rowAt c w'.fam p.account p.id = none := by
  obtain ⟨_,rfl⟩ := terminalize_ok.1 h
  exact row_finished c w.fam entry ⟨p,status,w.fam.now⟩

theorem terminalize_within {c entry p status} : (terminalize c entry p status).Within Effects.tables := by
  unfold terminalize; effects [checks_within]

/-- Every child is decoded when its turn in the ordered traversal is reached. -/
def visit (decode : Classify) (child : AccountId → Nat → Prog State Unit) (b : Bytes) : Prog State Unit :=
  match decode b with
  | .approve a i => child a i
  | .deferred => fail .malformed
  | _ => pure ()

def prune (c : Codec) (decode : Classify) : Nat → List (AccountId × Nat) → AccountId → Nat → Prog State Unit
  | 0, _, _, _ => fail .policy
  | n + 1, path, a, i => do
    let p ← read c a i
    require (!path.contains (p.account, p.id)) .policy
    let w ← view
    if w.fam.now < p.expires then pure () else
      seq (p.body.map (visit decode (prune c decode n ((p.account, p.id) :: path))))
      terminalize c a p .expired

theorem prune_within (c : Codec) (decode : Classify) (n : Nat) (path) (a i) :
    (prune c decode n path a i).Within Effects.tables := by
  induction n generalizing path a i with
  | zero => exact Prog.Within.fail' _
  | succ n ih =>
    unfold prune
    apply Prog.Within.bind read_within
    intro p
    have inner : (seq (p.body.map (visit decode (prune c decode n ((p.account,p.id) :: path))))).Within Effects.tables := by
      apply Prog.Within.seq
      intro op hop
      obtain ⟨b, _, rfl⟩ := List.mem_map.1 hop
      unfold visit
      split <;> first | apply ih | exact Prog.Within.fail' _ | exact Prog.Within.pure _
    effects [inner, terminalize_within]

/-- Starting at the root with depth zero, a successful traversal either did nothing
or deleted its own occurrence, irrespective of the number and effects of its children. -/
theorem prune_root {c decode n a i w w'} (h : (prune c decode (n+1) [] a i).run w = .ok ((),w')) :
    (w.fam.now < (proposal c w.fam a i).expires ∧ w' = w) ∨ rowAt c w'.fam a i = none := by
  obtain ⟨p,m,hp,rest⟩ := bind_ok_iff.1 h
  obtain ⟨hg,hp,hm⟩ := read_ok.1 hp
  subst p; subst m
  obtain ⟨_,m,hm,rest⟩ := bind_ok_iff.1 rest
  have eqw := (require_ok_iff.1 hm).2
  subst m
  obtain ⟨v,m,hm,rest⟩ := bind_ok_iff.1 rest
  obtain ⟨hv,hw⟩ := view_ok_iff.1 hm
  subst v; subst m
  by_cases time : w.fam.now < (proposal c w.fam a i).expires
  · simp only [time, if_true] at rest
    exact Or.inl ⟨time, (pure_ok_iff.1 rest).2⟩
  · simp only [if_neg time] at rest
    obtain ⟨u,m,_,done⟩ := bind_ok_iff.1 rest
    have gone := terminalize_removes done
    obtain ⟨ha,hi⟩ := readable_key hg
    exact Or.inr (by simpa only [ha, hi] using gone)

theorem prune_live {c decode n a i w} (h : Readable c w.fam a i)
    (live : w.fam.now < (proposal c w.fam a i).expires) :
    (prune c decode (n+1) [] a i).run w = .ok ((),w) := by
  unfold prune
  refine bind_ok_iff.2 ⟨_,w, read_ok.2 ⟨h,rfl,rfl⟩, ?_⟩
  simp [live]

def bodyGuards (d : Classify) (p : Proposal) : Metadata.Guards :=
  p.body.flatMap fun b => [(d b != .deferred, .malformed), (d b != .cancel, .policy)]

def before (c : Codec) (d : Classify) (a target : AccountId) (i hash : Nat) (w : World State) : Metadata.Guards :=
  let p := proposal c w.fam target i
  [(w.ledger.account target, .notFound), (a == target, .unauthorized)] ++
    readGuards c w.fam target i ++ [(p.bodyHash == hash, .verification)] ++ bodyGuards d p

def exec (c : Codec) (d : Classify) (a target : AccountId) (i hash : Nat) : Prog State Unit := do
  let w ← view
  checks (before c d a target i hash w)
  prune c d 64 [] target i
  let p ← read c target i
  require (p.bodyHash == hash) .verification
  terminalize c target p .canceled

def Accepts (c : Codec) (d : Classify) (a target : AccountId) (i hash : Nat) (w : World State) : Prop :=
  let p := proposal c w.fam target i
  (∀ g ∈ before c d a target i hash w, g.1 = true) ∧ w.fam.now < p.expires ∧
    (∀ g ∈ storeGuards c target ⟨p,.canceled,w.fam.now⟩ w.fam, g.1 = true)

theorem exec_ok (c : Codec) (d : Classify) (a target : AccountId) (i hash : Nat) (w w' : World State) :
    (exec c d a target i hash).run w = .ok ((),w') ↔ Accepts c d a target i hash w ∧
      w' = {w with fam := finish c target ⟨proposal c w.fam target i,.canceled,w.fam.now⟩ w.fam} := by
  unfold exec Accepts
  simp only [bind_ok_iff, view_ok_iff, checks_ok, read_ok, require_ok_iff, terminalize_ok,
    exists_and_left, exists_eq_left, and_assoc,
    exists_const, beq_iff_eq]
  constructor
  · rintro ⟨hb, u, m, pruneOK, hr, hh, store, out⟩
    cases u
    rcases prune_root (n := 63) pruneOK with ⟨live,rfl⟩ | gone
    · exact ⟨hb, live, store, out⟩
    · have hx := hr ((rowAt c m.fam target i).isSome, .notFound) (by simp [readGuards])
      simp [gone] at hx
  · rintro ⟨hb, live, store, out⟩
    have hr : Readable c w.fam target i := fun g hg => hb g (by simp [before, hg])
    have hh := hb ((proposal c w.fam target i).bodyHash == hash, .verification) (by simp [before])
    exact ⟨hb, (), w, prune_live (n := 63) hr live, hr, beq_iff_eq.1 hh, store, out⟩

theorem exec_within (c d a target i hash) : (exec c d a target i hash).Within Effects.tables := by
  unfold exec; effects [checks_within, prune_within, read_within, terminalize_within]

theorem authority {c d a target i hash w w'} (h : (exec c d a target i hash).run w = .ok ((),w')) :
    a = target := by
  have hg := ((exec_ok ..).1 h).1.1
  exact beq_iff_eq.1 (hg (a == target,.unauthorized) (by simp [before]))

theorem no_replay {c d a target i hash w w'} (h : (exec c d a target i hash).run w = .ok ((),w')) :
    rowAt c w'.fam target i = none := by
  obtain ⟨⟨hb,_,_⟩,rfl⟩ := (exec_ok ..).1 h
  have hr : Readable c w.fam target i := fun g hg => hb g (by simp [before, hg])
  obtain ⟨ha,hi⟩ := readable_key hr
  have gone := row_finished c w.fam target ⟨proposal c w.fam target i,.canceled,w.fam.now⟩
  exact (by simpa only [ha,hi] using gone)

theorem expired_cannot_cancel {c d a target i hash w}
    (expired : (proposal c w.fam target i).expires ≤ w.fam.now) (w' : World State) :
    (exec c d a target i hash).run w ≠ .ok ((),w') := by
  intro h
  have live := ((exec_ok ..).1 h).1.2.1
  exact (UInt64.not_lt.mpr expired) live

theorem immutable {c d a target i hash w w'} (h : (exec c d a target i hash).run w = .ok ((),w'))
    {k b} (old : w.fam.terminals k = some b) : w'.fam.terminals k = some b := by
  obtain ⟨_, rfl⟩ := (exec_ok ..).1 h
  exact fill_preserves old

/-- A reserved occurrence cannot be canceled, whatever row its key holds. -/
theorem not_reserved {c d a target i hash w w'} (h : (exec c d a target i hash).run w = .ok ((),w')) :
    unreserved c w.fam i = true :=
  ((exec_ok ..).1 h).1.1 (unreserved c w.fam i,.verification) (by simp [before, readGuards])

isi "iroha.custom" / "Cancel" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn execute_cancel(",
    "crates/iroha_core/src/runtime/ironwood/admission.rs::pub(crate) fn multisig_instruction(",
    "crates/iroha_core/src/runtime/ironwood/admission.rs::pub(crate) fn multisig_for_selection(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub fn execute_multisig_instruction(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn canceler_is_authorized(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn resolve_signatory_account(",
    "crates/iroha_core/src/state.rs::fn account<'a>(&'a self, id:",
    "crates/iroha_data_model/src/account.rs::pub fn subject_id(&self)",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn decode_proposal_state_at_key(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn proposal_state_value(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn multisig_proposal_state_prefix(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn multisig_proposal_state_key(",
    "crates/iroha_core/src/smartcontracts/isi/multisig/reservations.rs::pub(super) fn ensure_unused(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn store_multisig_proposal_terminal_execution_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub fn multisig_proposal_terminal_execution_state_key(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn store_multisig_proposal_terminal_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn multisig_proposal_terminal_state_key(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn validate_terminal_occurrence(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn prune_down(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn remove(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn enabled(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn service_enabled(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn prune_expired(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn prune_expired_with_guard(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn proposal_state_attempt(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn read_proposal_state",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn read_sized_proposal_state",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn proposal_instruction_attempt(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn maybe_store_terminal_proposal_state("]
  model := exec
  characterization := [exec_ok]
  effects := [exec_within]
  authority := [authority]
  invariant := [no_replay, immutable, not_reserved]
  property := [expired_cannot_cancel]

end Iroha.Isi.Registry.Multisig.Cancel
