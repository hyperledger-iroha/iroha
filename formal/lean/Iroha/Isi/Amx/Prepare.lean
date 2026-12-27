import Iroha.Isi.Amx.Participant

/-! `PrepareAmxV1` records at most one vote per transaction. A `Yes` admits the original
payment and funds protected custody in the same transaction. A `No` moves no value. -/

namespace Iroha.Isi.Amx
variable {A : Type}

/-- `original`: the authenticated participant of exactly this private root. -/
def original (ctx : PCtx A) (f : PState A) (d : Nat) : Option Participant :=
  f.participant.filter fun p => ctx.scope == some (p.parent, d) && p.dataspace == d &&
    p.custody == ctx.custody && ctx.owned

/-- The retained capture of an open `Yes` obligation, with its immutable opening. -/
def captureOkP (ctx : PCtx A) (f : PState A) (p : Participant) (e : PEntry) : Bool :=
  !f.captured || (p.escrow e.tx).any fun s => s.settled.isNone && e.open &&
    e.vote == some s.effects && s.custody == p.custody && ctx.effects s.leg == s.effects &&
    (f.captures e.tx).any fun c => c.opening == ctx.opening p e s && f.closureLive c.closure

/-- `guard_participant_cohort`. -/
def cohortOk (ctx : PCtx A) (f : PState A) : Bool :=
  !f.captured || f.participant.all fun p => (p.prepared.filter PEntry.open).all (captureOkP ctx f p)

def admissionOk (ctx : PCtx A) (f : PState A) : Bool :=
  !f.captured || (f.closureFor.any f.closureLive && cohortOk ctx f)

structure PrepareArgs where
  dataspace : Nat
  tx : Transaction
  proof : RecordProof
  deriving DecidableEq

def PrepareArgs.leg (ctx : PCtx A) (a : PrepareArgs) : Option TransferLeg :=
  (a.tx.leg a.dataspace).bind fun l => ctx.decode l.payload

def PrepareArgs.id (ctx : PCtx A) (a : PrepareArgs) : Nat := ctx.crypto.txId a.tx

/-- Only an eligible leg reaches the check of the original payment. A failed check
must stop Prepare, whereas a denied incoming transfer yields an unfunded `No`. -/
def legAdmission (ctx : PCtx A) (w : World (PState A)) (p : Participant) (a : PrepareArgs)
    (l : TransferLeg) : Option Bool :=
  match ctx.kernel.supported w.fam.asset w.ledger l with
  | none => none
  | some supported =>
    if (p.heldFor (a.id ctx)).isNone && (w.ledger.bal l.source).any (fun q => decide (l.amount ≤ q)) &&
        l.assessmentMatches && supported && (l.assessment.isNone ||
          (ctx.kernel.projected w.fam.asset w.ledger l.source).any (fun q => decide (l.funded ≤ q))) then
      ctx.kernel.delivery w.fam.asset w.ledger l
    else some false

/-- The vote selected after `legGuards` has excluded a failed check. -/
def pays (ctx : PCtx A) (w : World (PState A)) (p : Participant) (a : PrepareArgs)
    (l : TransferLeg) : Bool :=
  legAdmission ctx w p a l == some true

theorem pays_requires_delivery {ctx : PCtx A} {w : World (PState A)} {p : Participant}
    {a : PrepareArgs} {l : TransferLeg} (yes : pays ctx w p a l = true) :
    ctx.kernel.delivery w.fam.asset w.ledger l = some true := by
  unfold pays legAdmission at yes
  split at yes
  · cases yes
  split at yes
  · exact beq_iff_eq.mp yes
  · cases yes

/-- Preview the verified Begin height without publishing any pruning before funding succeeds. -/
def prepareSpace (p : Participant) (height : Nat) : Bool :=
  decide (p.prepared.length ≤ maxPending ∧ (p.observe height).prepared.length < maxPending)

/-- The protocol checks of `AmxParticipantStateV1::prepare`. -/
def protocolGuards (ctx : PCtx A) (p : Participant) (a : PrepareArgs) : Guards :=
  let b := a.tx.begun ctx.crypto
  [ (a.proof.record == .begun b, .malformed),
    (p.tracker.verifyRecord ctx.crypto [] a.proof, .verification),
    (decide (a.proof.block.time < b.expires), .policy),
    (decide (a.proof.block.height < b.deadline ∧ b.deadline - a.proof.block.height ≤ maxWindow),
      .policy),
    ((p.entry (a.id ctx)).isNone, .alreadyExists),
    (decide (max p.globalHeight a.proof.block.height ≤ b.deadline), .policy),
    (prepareSpace p a.proof.block.height, .policy) ]

def legGuards (ctx : PCtx A) (w : World (PState A)) (p : Participant) (who : AccountId)
    (a : PrepareArgs) (l : TransferLeg) : Guards :=
  [ (l.source.scope == .dataspace ⟨a.dataspace⟩ && l.source.account != l.destination &&
      l.amount != 0 && l.source.account != p.custody && l.destination != p.custody, .policy),
    (w.ledger.account who, .notFound),
    (w.ledger.account l.destination, .notFound),
    (a.tx.valid, .malformed),
    ((w.authz.direct who).contains (ctx.approval (a.id ctx) l.source), .unauthorized),
    ((legAdmission ctx w p a l).isSome, .policy) ]

def preparedEntry (ctx : PCtx A) (p : Participant) (a : PrepareArgs) (vote : Option Nat) : PEntry :=
  ⟨a.id ctx, a.proof.block.height, a.proof.block.time, a.tx.deadline, a.tx.expires, vote,
    (p.heldFor (a.id ctx)).map (·.outcome)⟩

def newEscrow (ctx : PCtx A) (p : Participant) (a : PrepareArgs) (l : TransferLeg) : Escrow :=
  ⟨a.id ctx, ctx.effects l, l, p.custody, none⟩

/-- The participant before pruning. -/
def preparedRaw (ctx : PCtx A) (p : Participant) (a : PrepareArgs) (l : TransferLeg) (yes : Bool) :
    Participant :=
  { p with
    held := p.held.filter fun h => h.tx != a.id ctx
    prepared := p.prepared ++ [preparedEntry ctx p a (if yes then some (ctx.effects l) else none)]
    escrows := if yes then p.escrows ++ [newEscrow ctx p a l] else p.escrows }

def preparedNext (ctx : PCtx A) (p : Participant) (a : PrepareArgs) (l : TransferLeg) (yes : Bool) :
    Participant := (preparedRaw ctx p a l yes).observe a.proof.block.height

def voteRecord (ctx : PCtx A) (p : Participant) (a : PrepareArgs) (l : TransferLeg) (yes : Bool) :
    Record := .prepared ⟨a.id ctx, p.dataspace, if yes then some (ctx.effects l) else none⟩

/-- Capture of a new `Yes`, and the absence of an earlier escrow of the transaction. -/
def payGuards (ctx : PCtx A) (f : PState A) (p : Participant) (a : PrepareArgs) : Guards :=
  [ ((p.escrow (a.id ctx)).isNone, .alreadyExists),
    (!f.captured || ((f.captures (a.id ctx)).isNone && f.closureFor.any fun c => f.closureLive c &&
      (p.prepared.filter PEntry.open).all fun e =>
        (f.captures e.tx).any fun k => f.sameContext k.closure c), .policy) ]

def preparedState (ctx : PCtx A) (f : PState A) (p : Participant) (a : PrepareArgs)
    (l : TransferLeg) (yes : Bool) : PState A :=
  let q := preparedNext ctx p a l yes
  { f with
    participant := some q
    written := f.written ++ [voteRecord ctx p a l yes]
    captures := if f.captured && yes then put f.captures (a.id ctx)
      (f.closureFor.map fun c => ⟨ctx.opening q
        (preparedEntry ctx p a (some (ctx.effects l))) (newEscrow ctx p a l), c⟩) else f.captures }

def fundingMove (p : Participant) (l : TransferLeg) : Move := (l.source, custodyOf p.custody l, l.funded)

/-- The debit of a `Yes` vote. -/
def fundEscrow (ctx : PCtx A) (f : PState A) (p : Participant) (a : PrepareArgs) (l : TransferLeg)
    (yes : Bool) : Prog (PState A) Unit :=
  if yes then do
    checkAll (payGuards ctx f p a)
    transfer ctx true (fundingMove p l)
  else pure ()

def Escrowed (ctx : PCtx A) (p : Participant) (a : PrepareArgs) (l : TransferLeg) (yes : Bool)
    (w m : World (PState A)) : Prop :=
  (yes = false ∧ m = w) ∨
  (yes = true ∧ Passed (payGuards ctx w.fam p a) ∧ Transferred ctx true (fundingMove p l) w m)

theorem fundEscrow_ok {ctx : PCtx A} {p : Participant} {a : PrepareArgs} {l : TransferLeg}
    {yes : Bool} {w m : World (PState A)} {u : Unit} :
    (fundEscrow ctx w.fam p a l yes).run w = .ok (u, m) ↔ Escrowed ctx p a l yes w m := by
  unfold fundEscrow Escrowed
  cases yes
  · simp [eq_comm]
  · simp only [if_true, bind_ok_iff, checkAll_ok, transfer_ok]
    constructor
    · rintro ⟨_, _, ⟨h1, rfl⟩, h2⟩; exact .inr ⟨trivial, h1, h2⟩
    · rintro (⟨h, _⟩ | ⟨_, h1, h2⟩)
      · cases h
      · exact ⟨(), w, ⟨h1, rfl⟩, h2⟩

theorem fundEscrow_within (ctx : PCtx A) (f : PState A) (p : Participant) (a : PrepareArgs)
    (l : TransferLeg) (yes : Bool) : (fundEscrow ctx f p a l yes).Within Effects.transfers := by
  unfold fundEscrow
  split
  · exact .bind (checkAll_within _) fun _ => transfer_within ..
  · exact .pure _

attribute [irreducible] fundEscrow

def prepare (ctx : PCtx A) (who : AccountId) (a : PrepareArgs) : Prog (PState A) Unit := do
  let w ← view
  require (admissionOk ctx w.fam) .policy
  let p ← expect (original ctx w.fam a.dataspace) .policy
  let l ← expect (a.leg ctx) .malformed
  checkAll (legGuards ctx w p who a l)
  checkAll (protocolGuards ctx p a)
  let yes := pays ctx w p a l
  require (ctx.graphOk (preparedNext ctx p a l yes)) .malformed
  fundEscrow ctx w.fam p a l yes
  modifyFam fun f => preparedState ctx f p a l yes

/-- Everything an accepted vote satisfies. -/
structure Prepares (ctx : PCtx A) (who : AccountId) (a : PrepareArgs) (w : World (PState A))
    (p : Participant) (l : TransferLeg) : Prop where
  admission : admissionOk ctx w.fam = true
  participant : original ctx w.fam a.dataspace = some p
  leg : a.leg ctx = some l
  legOk : Passed (legGuards ctx w p who a l)
  protocolOk : Passed (protocolGuards ctx p a)
  graph : ctx.graphOk (preparedNext ctx p a l (pays ctx w p a l)) = true

theorem prepare_ok {ctx : PCtx A} {who : AccountId} {a : PrepareArgs} {w w' : World (PState A)}
    {u : Unit} :
    (prepare ctx who a).run w = .ok (u, w') ↔
      ∃ p l m, Prepares ctx who a w p l ∧ Escrowed ctx p a l (pays ctx w p a l) w m ∧
        w' = { m with fam := preparedState ctx m.fam p a l (pays ctx w p a l) } := by
  unfold prepare
  constructor
  · intro r0
    obtain ⟨w0, m0, a1, r1⟩ := bind_ok_iff.1 r0
    obtain ⟨e1, e2⟩ := view_ok_iff.1 a1
    rw [e1, e2] at r1
    obtain ⟨_, m1, a2, r2⟩ := bind_ok_iff.1 r1
    obtain ⟨h1, e3⟩ := require_ok_iff.1 a2
    rw [e3] at r2
    obtain ⟨p, m2, a3, r3⟩ := bind_ok_iff.1 r2
    obtain ⟨h2, e4⟩ := expect_ok_iff.1 a3
    rw [e4] at r3
    obtain ⟨l, m3, a4, r4⟩ := bind_ok_iff.1 r3
    obtain ⟨h3, e5⟩ := expect_ok_iff.1 a4
    rw [e5] at r4
    obtain ⟨_, m4, a5, r5⟩ := bind_ok_iff.1 r4
    obtain ⟨h4, e6⟩ := checkAll_ok.1 a5
    rw [e6] at r5
    obtain ⟨_, m5, a6, r6⟩ := bind_ok_iff.1 r5
    obtain ⟨h5, e7⟩ := checkAll_ok.1 a6
    rw [e7] at r6
    obtain ⟨_, m6, a7, r7⟩ := bind_ok_iff.1 r6
    obtain ⟨h6, e8⟩ := require_ok_iff.1 a7
    rw [e8] at r7
    obtain ⟨_, m, a8, r8⟩ := bind_ok_iff.1 r7
    exact ⟨p, l, m, ⟨h1, h2, h3, h4, h5, h6⟩, fundEscrow_ok.1 a8, modifyFam_ok_iff.1 r8⟩
  · rintro ⟨p, l, m, h, he, rfl⟩
    refine bind_ok_iff.2 ⟨w, w, view_ok_iff.2 ⟨rfl, rfl⟩, bind_ok_iff.2 ⟨(), w,
      require_ok_iff.2 ⟨h.admission, rfl⟩, bind_ok_iff.2 ⟨p, w, expect_ok_iff.2 ⟨h.participant, rfl⟩,
        bind_ok_iff.2 ⟨l, w, expect_ok_iff.2 ⟨h.leg, rfl⟩, bind_ok_iff.2 ⟨(), w,
          checkAll_ok.2 ⟨h.legOk, rfl⟩, bind_ok_iff.2 ⟨(), w, checkAll_ok.2 ⟨h.protocolOk, rfl⟩,
            bind_ok_iff.2 ⟨(), w, require_ok_iff.2 ⟨h.graph, rfl⟩, bind_ok_iff.2 ⟨(), m,
              fundEscrow_ok.2 he, modifyFam_ok_iff.2 rfl⟩⟩⟩⟩⟩⟩⟩⟩

theorem prepare_within (ctx : PCtx A) (who : AccountId) (a : PrepareArgs) :
    (prepare ctx who a).Within Effects.transfers :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (checkAll_within _) fun _ => .bind (checkAll_within _)
      fun _ => .bind (.require _ _) fun _ => .bind (fundEscrow_within ..) fun _ => .modifyFam rfl _

/-- A vote needs the debit owner's exact, current, direct approval of this transaction and balance,
and the coordinator's certified Begin of exactly these terms. -/
theorem prepare_authority {ctx : PCtx A} {who : AccountId} {a : PrepareArgs} {w w' : World (PState A)}
    (h : (prepare ctx who a).run w = .ok ((), w')) :
    ∃ p l, original ctx w.fam a.dataspace = some p ∧ a.leg ctx = some l ∧
      ctx.approval (a.id ctx) l.source ∈ w.authz.direct who ∧
      a.proof.record = .begun (a.tx.begun ctx.crypto) ∧
      p.tracker.verifyRecord ctx.crypto [] a.proof = true ∧ p.entry (a.id ctx) = none := by
  obtain ⟨p, l, m, hp, _⟩ := prepare_ok.1 h
  have h1 := hp.legOk
  have h2 := hp.protocolOk
  simp only [legGuards, passed_cons, List.contains_iff_mem] at h1
  simp only [protocolGuards, passed_cons, beq_iff_eq, Option.isNone_iff_eq_none] at h2
  exact ⟨p, l, hp.participant, hp.leg, h1.2.2.2.2.1, h2.1, h2.2.1, h2.2.2.2.2.1⟩

theorem prepare_conserves {ctx : PCtx A} {who : AccountId} {a : PrepareArgs} {w w' : World (PState A)}
    (h : (prepare ctx who a).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply :=
  (prepare_within ctx who a).supply_eq rfl rfl rfl h

isi "iroha.sumeragi.amx.prepare.v1" where
  rust := ["crates/iroha_core/src/sumeragi/amx/native.rs::impl Execute for PrepareAmxV1",
    "crates/iroha_core/src/sumeragi/amx/native.rs::pub fn execute_prepare_original",
    "crates/iroha_core/src/sumeragi/amx/native.rs::fn execute_prepare_with_transfer",
    "crates/iroha_core/src/sumeragi/amx/native.rs::fn has_exact_debit_approval",
    "crates/iroha_data_model/src/sumeragi_amx/participant.rs::pub fn prepare",
    "crates/iroha_core/src/retail_fee/amx.rs::pub(crate) fn native_amx_leg_supported(",
    "crates/iroha_core/src/retail_fee/amx.rs::pub(crate) fn native_amx_funding_amount(",
    "crates/iroha_core/src/retail_fee/amx.rs::pub(crate) fn admit_native_amx_fee(",
    "crates/iroha_core/src/retail_fee/amx.rs::pub(crate) fn payment_asset(",
    "crates/iroha_core/src/retail_fee/amx.rs::pub(crate) fn pending_native_amx_fees(",
    "crates/iroha_core/src/retail_fee/amx.rs::pub(super) fn pending_assessments(",
    "crates/iroha_core/src/retail_fee.rs::fn credit_treasury(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn admit_native_amx_delivery(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_numeric_asset_holding_limit(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_numeric_asset_holding_limit_for_account(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_verified_amx_movement"]
  model := prepare
  characterization := [prepare_ok]
  effects := [prepare_within]
  authority := [prepare_authority]
  conservation := [prepare_conserves]

end Iroha.Isi.Amx
