import Iroha.Isi.Asset.NumericApply

/-! The native and authenticated-contract FI entry points share this handler. An absent
controller is the native Execute entry. The reserved transfer occurrence supplies the exact
receipt index after maintenance transcripts have been flushed. All coherent table views refer
to the same native state. Opportunistic proof-candidate telemetry is outside this projection. -/
namespace Iroha.Isi.Asset.Fi.Transfer

abbrev W := Numeric.W

def observed (w : W) : World Observation := ⟨w.ledger,w.authz,w.fam.fi⟩

def callbackView (w : W) : World Observation :=
  let s := w.fam.transcript
  ⟨w.ledger,w.authz,{w.fam.fi with
    appliedTranscripts := fun h => (s.committed h).length
    pendingCalls := s.pending.map (·.call)}⟩

def occurrence (p : Numeric.Plan) (call : Nat) : Fi.Occurrence :=
  ⟨call,p.source,p.destination,p.amount⟩

def receiptState (w : W) (v : Admitted) (o : Fi.Occurrence) : Numeric.State :=
  {w.fam with fi := {w.fam.fi with receipts := (writeReceipt v o (callbackView w).fam).receipts}}

def receipt (v : Admitted) (o : Fi.Occurrence) : Prog Numeric.State Unit := do
  let w ← view
  checkAll (captureChecks v o (callbackView w))
  setFam (receiptState w v o)

theorem receipt_ok (v o) (w w' : W) (u : Unit) :
    (receipt v o).run w = .ok (u,w') ↔ passed (captureChecks v o (callbackView w)) = true ∧
      w' = {w with fam := receiptState w v o} := by
  isi_ok [receipt,checkAll_ok]

theorem receipt_immutable (v o) {w w' : W} (h : (receipt v o).run w = .ok ((),w'))
    {k old} (existing : w.fam.fi.receipts k = some old) : w'.fam.fi.receipts k = some old := by
  obtain ⟨hg,rfl⟩ := (receipt_ok ..).1 h
  let f := callbackView w
  have hr := (insertReceipt_ok v o f {f with fam := writeReceipt v o f.fam}).2 ⟨hg,rfl⟩
  exact insertReceipt_immutable hr existing

theorem receipt_index (w : W) (v : Admitted) (o : Fi.Occurrence) :
    (makeReceipt v o (callbackView w).fam).idx = (w.fam.transcript.committed o.call).length +
      (w.fam.transcript.pending.filter (fun x => x.call == o.call)).length := by
  simp [makeReceipt,transcriptIndex,callbackView,List.filter_map,Function.comp_def]

def receipt_within (v o) : (receipt v o).Within Effects.transfers := by
  unfold receipt
  effects [checkAll_within,Prog.Within.setFam (c := Effects.transfers) rfl]

def prepareLeg (l : Leg) := Numeric.prepare l.authority l.source l.destination l.quantity false
    (Numeric.existing l.destination.account) .linkedFi none

/-- The FI tag is outside the registered-bond custody purpose list. Its proof of authority
comes from the owner/link admission above, so protocol authorization adds no second signer. -/
def outer (w : W) (l : Leg) : Except Err AssetKey := do
  check (w.fam.custody.bonds l.source.definition).isNone
  Routing.resolve w.fam.routing w.ledger l.source

def callIdentity (w : W) (l : Leg) (p : Numeric.Plan) : Except Err Nat :=
  lookup (w.fam.callHash.orElse fun _ => w.fam.linkedBinding {l with
    source := p.source
    destination := p.destination
    quantity := p.amount}) .policy

def consume (p : Numeric.Plan) (v : Admitted) (call : Nat) : Prog Numeric.State Unit := do
  receipt v (occurrence p call)
  Numeric.applyPlan p false

def exec (a : AccountId) (i : Offramp) (ctx : Option Controller) : Prog Numeric.State Unit := do
  let w ← view
  checkAll (admissionChecks a i ctx (observed w))
  let c := capture a i ctx w.fam.fi
  let v := retained c w.fam.fi
  let l := legOf c
  let _ ← readResult (outer w l)
  let p ← prepareLeg l
  let call ← Numeric.read fun m => callIdentity m l p
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a call [p.toTranscript] (consume p v call)

/-- The exact successor composes the admission, metered preparation, callback and principal
writes with the outside transcript reservation and final staging. -/
def Accepted (a : AccountId) (i : Offramp) (ctx : Option Controller) (w w' : W) : Prop :=
  let c := capture a i ctx w.fam.fi
  let l := legOf c
  passed (admissionChecks a i ctx (observed w)) = true ∧
  ∃ resolved p m call, outer w l = .ok resolved ∧
    Numeric.Prepared l.authority l.source l.destination l.quantity false (Numeric.existing l.destination.account)
      .linkedFi none w p m ∧ callIdentity m l p = .ok call ∧
    Transcript.Wrapped Numeric.transcriptLens Numeric.maintenanceLens a call [p.toTranscript]
      (consume p (retained c w.fam.fi) call) m () w'

theorem ok (a i ctx) (w w' : W) :
    (exec a i ctx).run w = .ok ((),w') ↔ Accepted a i ctx w w' := by
  isi_ok [exec,Accepted,checkAll_ok,prepareLeg,Numeric.prepare_ok,Numeric.read_ok,readResult_ok,
    Transcript.wrap_ok]

theorem within (a i ctx) : (exec a i ctx).Within Effects.transfers := by
  unfold exec prepareLeg consume
  have hr (k : AccountId) : (Numeric.existing k).Within Effects.transfers :=
    Numeric.read_within _ _
  have hp (l : Leg) := Numeric.prepare_within Effects.transfers rfl rfl l.authority l.source
    l.destination l.quantity false _ .linkedFi none (hr l.destination.account)
  effects [checkAll_within,readResult_within,Numeric.read_within,hp,
    fun a call ds body => Transcript.wrap_within Numeric.transcriptLens Numeric.maintenanceLens
      a call ds body Effects.transfers rfl,
    receipt_within,Numeric.effects_apply Effects.transfers rfl rfl]

theorem authority (a i ctx) (w w' : W) (h : (exec a i ctx).run w = .ok ((),w')) :
    let c := capture a i ctx w.fam.fi
    a = i.wallet ∨ ∃ f, ctx = some f ∧ c.link.controller = some f.address ∧
      c.link.waterfall = true ∧ f.subject = a ∧ observedSubject (observed w) f.address false = some a := by
  exact admit_authority ((admit_ok a i ctx (observed w) (observed w) _).2
    ⟨((ok ..).1 h).1,rfl,rfl⟩)

theorem waterfall_bound (a i ctx) (w w' : W) (h : (exec a i ctx).run w = .ok ((),w'))
    (delegated : a ≠ i.wallet) : ∃ amount,
    excess (observed w) (capture a i ctx w.fam.fi).policy = some amount ∧ i.amount ≤ amount := by
  exact admit_waterfall_bound ((admit_ok a i ctx (observed w) (observed w) _).2
    ⟨((ok ..).1 h).1,rfl,rfl⟩) delegated

theorem conservation (a i ctx) (w w' : W) (h : (exec a i ctx).run w = .ok ((),w'))
    (ks : List AssetKey) (hn : ks.Nodup) (hk : ∀ k ∈ touchedKeys ((exec a i ctx).trace w), k ∈ ks)
    (hb : w.ledger.Backed ks) (d : AssetDefId) :
    w'.ledger.supply = w.ledger.supply ∧ w'.ledger.total d ks = w.ledger.total d ks :=
  ⟨(within ..).supply_eq rfl rfl rfl h,(within ..).total_eq rfl rfl rfl h hn hk hb d⟩

isi "iroha.asset.fi.link.transfer.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_fi.rs::impl Execute for TransferToLinkedFiV1",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi.rs::fn execute_transfer(",
    "crates/iroha_core/src/state/asset_fi.rs::pub fn active_link(",
    "crates/iroha_core/src/state/asset_fi/receipt.rs::pub(crate) fn admitted(",
    "crates/iroha_core/src/state/asset_fi/receipt.rs::pub(crate) fn insert_before_movement(",
    "crates/iroha_core/src/state/asset_fi/receipt.rs::pub fn validate_fields(",
    "crates/iroha_core/src/smartcontracts/isi/asset/linked_fi.rs::fn execute_verified_linked_fi_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::fn ensure_bond_custody_supported(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_with_scope(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_with_fi_receipt(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_transcript_identity(",
    "crates/iroha_core/src/state/prepared_transfer_transcript.rs::fn next_transfer_transcript_index(",
    "crates/iroha_core/src/state/prepared_transfer_transcript.rs::fn apply_with_prepared_transfer_transcripts<T>("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [conservation]
  invariant := [waterfall_bound]

end Iroha.Isi.Asset.Fi.Transfer
