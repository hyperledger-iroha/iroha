import Iroha.Isi.Custody.EscrowState

/-! Marketplace progress before a custody payment. Checks follow the handler order;
authority membership in a role is irrelevant to all three instructions. -/
namespace Iroha.Isi.Custody.Escrow

inductive Progress where
  | accept | mark | dispute (evidence : List Nat)

def Progress.statusOK : Progress → Status → Bool
  | .accept,s => s == .openOffer
  | .mark,s => s == .accepted
  | .dispute _,s => s == .accepted || s == .paymentSent

def Progress.actorOK (a : AccountId) (r : Row) : Progress → Bool
  | .accept => r.seller != a
  | .mark => r.buyer == some a
  | .dispute _ => r.seller == a || r.buyer == some a

def Progress.update (a : AccountId) (now : Nat) (r : Row) : Progress → Row
  | .accept => {r with buyer := some a, status := .accepted, accepted := some now}
  | .mark => {r with status := .paymentSent, paid := some now}
  | .dispute e => {r with status := .disputed, disputed := some now, evidence := r.evidence ++ e}

def Progress.needsAccount : Progress → Bool
  | .accept => true
  | _ => false

def progress (p : Progress) (id : Id) (a : AccountId) : Prog State Unit := do
  let w ← view
  generic w.fam id
  if p.needsAccount then require (w.ledger.account a) .notFound
  let r ← expect (w.fam.tables.rows id) .policy
  require (p.statusOK r.status) .policy
  require (p.actorOK a r) .policy
  write (p.update a w.fam.context.now r)

def Progress.Success (p : Progress) (id : Id) (a : AccountId) (w w' : World State) : Prop :=
  w.fam.controls id = none ∧ (p.needsAccount = true → w.ledger.account a = true) ∧
  ∃ r, w.fam.tables.rows id = some r ∧ p.statusOK r.status = true ∧ p.actorOK a r = true ∧
    ∃ s, written w.fam (p.update a w.fam.context.now r) none = some s ∧ w' = {w with fam := s}

theorem progress_ok {p : Progress} {id a} {w w' : World State} :
    (progress p id a).run w = .ok ((),w') ↔ p.Success id a w w' := by
  cases p <;> simp only [progress,Progress.Success,Progress.needsAccount,if_true,if_false,
    Bool.false_eq_true,forall_const, false_implies, true_and] <;>
    isi_ok [generic_ok,write_ok]

theorem progress_within (p : Progress) (id a) : (progress p id a).Within Effects.tables := by
  unfold progress; effects [generic_within,write_within rfl]

def accept := progress .accept
def mark := progress .mark
def dispute (e : List Nat) := progress (.dispute e)

theorem accept_ok {id a} {w w' : World State} :
    (accept id a).run w = .ok ((),w') ↔ Progress.Success .accept id a w w' := progress_ok
theorem mark_ok {id a} {w w' : World State} :
    (mark id a).run w = .ok ((),w') ↔ Progress.Success .mark id a w w' := progress_ok
theorem dispute_ok {e id a} {w w' : World State} :
    (dispute e id a).run w = .ok ((),w') ↔ Progress.Success (.dispute e) id a w w' := progress_ok

theorem accept_within (id a) : (accept id a).Within Effects.tables := progress_within _ _ _
theorem mark_within (id a) : (mark id a).Within Effects.tables := progress_within _ _ _
theorem dispute_within (e id a) : (dispute e id a).Within Effects.tables := progress_within _ _ _

theorem accept_authority {id a} {w w' : World State} (h : (accept id a).run w = .ok ((),w')) :
    w.ledger.account a = true ∧ ∃ r, w.fam.tables.rows id = some r ∧ r.seller ≠ a := by
  obtain ⟨_,ha,r,hr,_,hb,_⟩ := accept_ok.mp h
  exact ⟨ha rfl,r,hr,bne_iff_ne.mp hb⟩

theorem mark_authority {id a} {w w' : World State} (h : (mark id a).run w = .ok ((),w')) :
    ∃ r, w.fam.tables.rows id = some r ∧ r.buyer = some a := by
  obtain ⟨_,_,r,hr,_,hb,_⟩ := mark_ok.mp h
  exact ⟨r,hr,beq_iff_eq.mp hb⟩

theorem dispute_authority {e id a} {w w' : World State} (h : (dispute e id a).run w = .ok ((),w')) :
    ∃ r, w.fam.tables.rows id = some r ∧ (r.seller = a ∨ r.buyer = some a) := by
  obtain ⟨_,_,r,hr,_,hb,_⟩ := dispute_ok.mp h
  exact ⟨r,hr,by simpa [Progress.actorOK] using hb⟩

theorem progress_preserves_funds {p : Progress} {id a} {w w' : World State}
    (h : (progress p id a).run w = .ok ((),w')) :
    w'.ledger = w.ledger ∧ ∃ r r', w.fam.tables.rows id = some r ∧
      w'.fam.tables.rows r.id = some r' ∧ r'.remaining = r.remaining ∧ r'.amount = r.amount ∧
      r'.custody = r.custody ∧ r'.definition = r.definition := by
  obtain ⟨_,_,r,hr,_,_,s,hw,rfl⟩ := progress_ok.mp h
  refine ⟨rfl,r,p.update a w.fam.context.now r,hr,?_,?_⟩
  · rw [written_rows hw]
    cases p <;> simp [Progress.update, put]
  · cases p <;> exact ⟨rfl,rfl,rfl,rfl⟩

theorem accept_funds {id a} {w w' : World State} (h : (accept id a).run w = .ok ((),w')) :
    w'.ledger = w.ledger ∧ ∃ r r', w.fam.tables.rows id = some r ∧ w'.fam.tables.rows r.id = some r' ∧
      r'.remaining = r.remaining ∧ r'.amount = r.amount ∧ r'.custody = r.custody ∧ r'.definition = r.definition :=
  progress_preserves_funds h

theorem mark_funds {id a} {w w' : World State} (h : (mark id a).run w = .ok ((),w')) :
    w'.ledger = w.ledger ∧ ∃ r r', w.fam.tables.rows id = some r ∧ w'.fam.tables.rows r.id = some r' ∧
      r'.remaining = r.remaining ∧ r'.amount = r.amount ∧ r'.custody = r.custody ∧ r'.definition = r.definition :=
  progress_preserves_funds h

theorem dispute_funds {e id a} {w w' : World State} (h : (dispute e id a).run w = .ok ((),w')) :
    w'.ledger = w.ledger ∧ ∃ r r', w.fam.tables.rows id = some r ∧ w'.fam.tables.rows r.id = some r' ∧
      r'.remaining = r.remaining ∧ r'.amount = r.amount ∧ r'.custody = r.custody ∧ r'.definition = r.definition :=
  progress_preserves_funds h

isi "iroha.instruction.v1::escrow::AcceptAssetEscrow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for AcceptAssetEscrow",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn reject_generic_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::fn control(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/state.rs::fn insert_asset_escrow_with_capture(",
    "crates/iroha_core/src/state.rs::pub(crate) fn untrack_asset_escrow_indexes(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_asset_escrow_indexes(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_write(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn opening(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn ensure_execution(",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::pub fn prepare_insert("]
  model := accept
  characterization := [accept_ok]
  effects := [accept_within]
  authority := [accept_authority]
  invariant := [accept_funds]

isi "iroha.instruction.v1::escrow::MarkEscrowPaymentSent" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for MarkEscrowPaymentSent",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn reject_generic_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::fn control(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/state.rs::fn insert_asset_escrow_with_capture(",
    "crates/iroha_core/src/state.rs::pub(crate) fn untrack_asset_escrow_indexes(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_asset_escrow_indexes(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_write(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn opening(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn ensure_execution(",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::pub fn prepare_insert("]
  model := mark
  characterization := [mark_ok]
  effects := [mark_within]
  authority := [mark_authority]
  invariant := [mark_funds]

isi "iroha.instruction.v1::escrow::OpenEscrowDispute" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/escrow.rs::impl Execute for OpenEscrowDispute",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::pub(super) fn reject_generic_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/controlled.rs::fn control(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_asset_escrow_entry(",
    "crates/iroha_core/src/state.rs::fn insert_asset_escrow_with_capture(",
    "crates/iroha_core/src/state.rs::pub(crate) fn untrack_asset_escrow_indexes(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_asset_escrow_indexes(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn prepare_write(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn opening(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::fn ensure_execution(",
    "crates/iroha_core/src/state/asset_escrow_scope.rs::pub fn prepare_insert("]
  model := dispute
  characterization := [dispute_ok]
  effects := [dispute_within]
  authority := [dispute_authority]
  invariant := [dispute_funds]

end Iroha.Isi.Custody.Escrow
