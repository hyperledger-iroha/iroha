import Iroha.Isi.Amx.Prepare

/-! `SettleAmxV1` and `RelayGlobalAmxHandoffV1`. A `Yes` escrow is closed only by the coordinator's
certified decision: `Commit` pays the destination, `Abort` returns the debit. -/

namespace Iroha.Isi.Amx
variable {A : Type}

/-! ## Settlement -/

structure SettleArgs where
  dataspace : Nat
  proof : RecordProof
  deriving DecidableEq

def SettleArgs.decision (a : SettleArgs) : Option Decision :=
  match a.proof.record with
  | .decision d => some d
  | _ => none

/-- Retained historic contexts serve only an unresolved `Yes`. -/
def keptFor (p : Participant) (tx : Nat) : List Epoch :=
  if (p.entry tx).any PEntry.open then p.contexts else []

/-- The decision lies inside the authenticated obligation of its entry. -/
def inObligation (e : PEntry) (o : Outcome) (b : Block) : Bool :=
  decide (e.begunAt ≤ b.height) &&
  decide (b.height ≤ if o = .commit then e.deadline else e.deadline + 1) &&
  decide (e.begunTime ≤ b.time) && !(o == .commit && decide (e.expires ≤ b.time))

/-- Only a decision for a missing Prepare needs a slot. Use its authenticated height. -/
def holdSpace (p : Participant) (height : Nat) : Bool :=
  decide (p.held.length ≤ maxPending ∧ (p.observe height).held.length < maxPending)

def settleGuards (ctx : PCtx A) (f : PState A) (p : Participant) (a : SettleArgs) (d : Decision) :
    Guards :=
  [ (!(p.escrow d.tx).any (fun s => s.settled.isNone) ||
      (p.entry d.tx).any (captureOkP ctx f p) || !f.captured, .policy),
    (p.tracker.verifyRecord ctx.crypto (keptFor p d.tx) a.proof, .verification),
    ((p.entry d.tx).all (fun e => inObligation e d.outcome a.proof.block), .policy),
    ((p.entry d.tx).all (fun e => e.settled.isNone), .alreadyExists),
    ((p.entry d.tx).isSome || ((p.heldFor d.tx).isNone && holdSpace p a.proof.block.height),
      .policy) ]

/-- The entry holds an escrow that this decision closes. -/
def closes (p : Participant) (tx : Nat) : Bool := (p.entry tx).any fun e => e.vote.isSome

def settledRaw (p : Participant) (d : Decision) (height : Nat) : Participant :=
  match p.entry d.tx with
  | none => { p with held := p.held ++ [⟨d.tx, d.outcome, height⟩] }
  | some _ => { p with
      prepared := p.prepared.map fun e => if e.tx = d.tx then { e with settled := some d.outcome } else e
      escrows := if closes p d.tx then
        p.escrows.map fun s => if s.tx = d.tx then { s with settled := some d.outcome } else s
        else p.escrows }

def settledNext (p : Participant) (d : Decision) (height : Nat) : Participant :=
  (settledRaw p d height).observe height

/-- Where the escrow goes. -/
def releaseMove (s : Escrow) (o : Outcome) : Move :=
  (custodyOf s.custody s.leg,
    ⟨if o = .commit then s.leg.destination else s.leg.source.account, s.leg.source.definition,
      s.leg.source.scope⟩, if o = .commit then s.leg.amount else s.leg.funded)

/-- Only a Commit pays the treasury selected by the original signed assessment. -/
def feeMove (s : Escrow) (o : Outcome) : Move :=
  (custodyOf s.custody s.leg,
    ⟨s.leg.assessment.elim s.leg.destination (·.treasury), s.leg.source.definition,
      s.leg.source.scope⟩, if o = .commit then s.leg.fee else 0)

theorem release_sum (s : Escrow) (o : Outcome) :
    (releaseMove s o).2.2 + (feeMove s o).2.2 = s.leg.funded := by
  cases o <;> simp [releaseMove, feeMove, TransferLeg.funded]

def collectPayment (ctx : PCtx A) (s : Escrow) (o : Outcome) (asset : A) : Option A :=
  if o = .commit ∧ s.leg.assessment.isSome then ctx.kernel.collect asset s else some asset

def postFee (s : Escrow) (o : Outcome) : Prog (PState A) Unit :=
  let m := feeMove s o
  if m.2.2 = 0 then pure () else do
    require (m.2.1.account != s.custody) .policy
    move m.1 m.2.1 m.2.2

def FeePosted (s : Escrow) (o : Outcome) (w v : Ledger) : Prop :=
  let m := feeMove s o
  if m.2.2 = 0 then v = w else m.2.1.account ≠ s.custody ∧ w.move m.1 m.2.1 m.2.2 = .ok v

theorem fee_posted_of_ready {s : Escrow} {o : Outcome} {w : Ledger}
    (h : (feeMove s o).2.2 ≠ 0 → (feeMove s o).2.1.account ≠ s.custody ∧
      ∃ l, w.move (feeMove s o).1 (feeMove s o).2.1 (feeMove s o).2.2 = .ok l) :
    ∃ l, FeePosted s o w l := by
  unfold FeePosted
  dsimp only
  by_cases hz : (feeMove s o).2.2 = 0
  · exact ⟨w, by rw [if_pos hz]⟩
  · obtain ⟨treasury, l, hl⟩ := h hz
    exact ⟨l, by rw [if_neg hz]; exact ⟨treasury, hl⟩⟩

theorem postFee_ok {s : Escrow} {o : Outcome} {w v : World (PState A)} {u : Unit} :
    (postFee s o).run w = .ok (u, v) ↔
      ∃ l, FeePosted s o w.ledger l ∧ v = {w with ledger := l} := by
  unfold postFee FeePosted
  dsimp only
  split
  · simp only [pure_ok_iff, exists_eq_left, true_and]
  · simp only [bind_ok_iff, require_ok_iff, move_ok_iff, bne_iff_ne]
    constructor
    · rintro ⟨_, _, ⟨hd, rfl⟩, l, hl, rfl⟩
      exact ⟨l, ⟨hd, hl⟩, rfl⟩
    · rintro ⟨l, ⟨hd, hl⟩, rfl⟩
      exact ⟨(), w, ⟨hd, rfl⟩, l, hl, rfl⟩

/-- Posting a receipt and paying any fee share the principal's disposable overlay. -/
def payFee (ctx : PCtx A) (s : Escrow) (o : Outcome) : Prog (PState A) Unit := do
  let w ← view
  let a ← expect (collectPayment ctx s o w.fam.asset) .policy
  postFee s o
  setFam { w.fam with asset := a }

def FeePaid (ctx : PCtx A) (s : Escrow) (o : Outcome) (w v : World (PState A)) : Prop :=
  ∃ a l, collectPayment ctx s o w.fam.asset = some a ∧ FeePosted s o w.ledger l ∧
    v = ⟨l, w.authz, {w.fam with asset := a}⟩

theorem payFee_ok {ctx : PCtx A} {s : Escrow} {o : Outcome} {w v : World (PState A)} {u : Unit} :
    (payFee ctx s o).run w = .ok (u, v) ↔ FeePaid ctx s o w v := by
  simp only [payFee, FeePaid, bind_ok_iff, view_ok_iff, expect_ok_iff, postFee_ok, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, a, _, ⟨h, rfl⟩, _, _, ⟨l, hl, rfl⟩, rfl⟩
    exact ⟨a, l, h, hl, rfl⟩
  · rintro ⟨a, l, h, hl, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, a, w, ⟨h, rfl⟩, (), _, ⟨l, hl, rfl⟩, rfl⟩

theorem payFee_within (ctx : PCtx A) (s : Escrow) (o : Outcome) :
    (payFee ctx s o).Within Effects.transfers := by
  have post : (postFee s o : Prog (PState A) Unit).Within Effects.transfers := by
    unfold postFee
    dsimp only
    split
    · exact .pure _
    · exact .bind (.require _ _) fun _ => .move _ _ _ rfl
  exact .bind .view fun _ => .bind (.expect _ _) fun _ => .bind post fun _ => .setFam rfl _

theorem fee_posted_amount {s : Escrow} {o : Outcome} {w v : Ledger}
    (h : FeePosted s o w v) (k : AssetKey) :
    v.amount k = if k = (releaseMove s o).1 then w.amount k - (feeMove s o).2.2
      else if k = (feeMove s o).2.1 then w.amount k + (feeMove s o).2.2 else w.amount k := by
  unfold FeePosted at h
  dsimp only at h
  split at h
  · rename_i hz
    subst v
    simp [hz]
  · have hne : (feeMove s o).1 ≠ (feeMove s o).2.1 :=
      fun e => h.1 (by rw [← e]; rfl)
    have ham := (Ledger.move_ok h.2).2.2.2.2.2.2.2.2
    rw [ham, if_neg hne]
    change _ = if k = (feeMove s o).1 then _ else _
    by_cases hs : k = (feeMove s o).1
    · simp [hs]
    · by_cases hd : k = (feeMove s o).2.1
      · rw [if_neg hs, if_neg hs, if_pos hd, if_pos hd, hd]
      · simp [hs, hd]

/-- The retained escrow of a `Yes` vote, rejoined by the sealed movement. -/
def escrowMatches (ctx : PCtx A) (p : Participant) (tx : Nat) (s : Escrow) : Bool :=
  s.settled.isNone && s.custody == p.custody && s.leg.source.scope == .dataspace ⟨p.dataspace⟩ &&
  s.effects == ctx.effects s.leg && (p.entry tx).any (fun e => e.vote == some s.effects)

def payEscrow (ctx : PCtx A) (p : Participant) (d : Decision) : Prog (PState A) Unit :=
  if closes p d.tx then do
    let s ← expect (p.escrow d.tx) .policy
    require (escrowMatches ctx p d.tx s) .policy
    transfer ctx false (releaseMove s d.outcome)
    payFee ctx s d.outcome
  else pure ()

/-- Effect of a decision on the value held for its transaction. -/
def Released (ctx : PCtx A) (p : Participant) (d : Decision) (w m : World (PState A)) : Prop :=
  (closes p d.tx = false ∧ m = w) ∨
  (closes p d.tx = true ∧ ∃ s, p.escrow d.tx = some s ∧ escrowMatches ctx p d.tx s = true ∧
    ∃ t, Transferred ctx false (releaseMove s d.outcome) w t ∧ FeePaid ctx s d.outcome t m)

theorem payEscrow_ok {ctx : PCtx A} {p : Participant} {d : Decision} {w m : World (PState A)}
    {u : Unit} : (payEscrow ctx p d).run w = .ok (u, m) ↔ Released ctx p d w m := by
  unfold payEscrow Released
  cases closes p d.tx
  · simp only [Bool.false_eq_true, if_false, pure_ok_iff, true_and, false_and, or_false]
  · simp only [if_true, bind_ok_iff, expect_ok_iff, require_ok_iff, transfer_ok, payFee_ok]
    constructor
    · rintro ⟨s, _, ⟨h1, rfl⟩, _, _, ⟨h2, rfl⟩, _, t, ht, hf⟩
      exact .inr ⟨trivial, s, h1, h2, t, ht, hf⟩
    · rintro (⟨h, _⟩ | ⟨_, s, h1, h2, t, ht, hf⟩)
      · cases h
      · exact ⟨s, w, ⟨h1, rfl⟩, (), w, ⟨h2, rfl⟩, (), t, ht, hf⟩

theorem payEscrow_within (ctx : PCtx A) (p : Participant) (d : Decision) :
    (payEscrow ctx p d).Within Effects.transfers := by
  unfold payEscrow
  split
  · exact .bind (.expect _ _) fun _ => .bind (.require _ _) fun _ =>
      .bind (transfer_within ..) fun _ => payFee_within _ _ _
  · exact .pure _

attribute [irreducible] payEscrow

def settledState (f : PState A) (p : Participant) (d : Decision) (height : Nat) : PState A :=
  { f with
    participant := some (settledNext p d height)
    captures := if f.captured && closes p d.tx then put f.captures d.tx none else f.captures }

def settle (ctx : PCtx A) (a : SettleArgs) : Prog (PState A) Unit := do
  let w ← view
  require (cohortOk ctx w.fam) .policy
  let p ← expect (original ctx w.fam a.dataspace) .policy
  let d ← expect a.decision .malformed
  checkAll (settleGuards ctx w.fam p a d)
  require (ctx.graphOk (settledNext p d a.proof.block.height)) .malformed
  payEscrow ctx p d
  modifyFam fun f => settledState f p d a.proof.block.height

structure Settles (ctx : PCtx A) (a : SettleArgs) (w : World (PState A)) (p : Participant)
    (d : Decision) : Prop where
  cohort : cohortOk ctx w.fam = true
  participant : original ctx w.fam a.dataspace = some p
  decision : a.decision = some d
  guards : Passed (settleGuards ctx w.fam p a d)
  graph : ctx.graphOk (settledNext p d a.proof.block.height) = true

theorem settle_ok {ctx : PCtx A} {a : SettleArgs} {w w' : World (PState A)} {u : Unit} :
    (settle ctx a).run w = .ok (u, w') ↔
      ∃ p d m, Settles ctx a w p d ∧ Released ctx p d w m ∧
        w' = { m with fam := settledState m.fam p d a.proof.block.height } := by
  unfold settle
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
    obtain ⟨d, m3, a4, r4⟩ := bind_ok_iff.1 r3
    obtain ⟨h3, e5⟩ := expect_ok_iff.1 a4
    rw [e5] at r4
    obtain ⟨_, m4, a5, r5⟩ := bind_ok_iff.1 r4
    obtain ⟨h4, e6⟩ := checkAll_ok.1 a5
    rw [e6] at r5
    obtain ⟨_, m5, a6, r6⟩ := bind_ok_iff.1 r5
    obtain ⟨h5, e7⟩ := require_ok_iff.1 a6
    rw [e7] at r6
    obtain ⟨_, m, a7, r7⟩ := bind_ok_iff.1 r6
    exact ⟨p, d, m, ⟨h1, h2, h3, h4, h5⟩, payEscrow_ok.1 a7, modifyFam_ok_iff.1 r7⟩
  · rintro ⟨p, d, m, h, hr, rfl⟩
    exact bind_ok_iff.2 ⟨w, w, view_ok_iff.2 ⟨rfl, rfl⟩, bind_ok_iff.2 ⟨(), w,
      require_ok_iff.2 ⟨h.cohort, rfl⟩, bind_ok_iff.2 ⟨p, w, expect_ok_iff.2 ⟨h.participant, rfl⟩,
        bind_ok_iff.2 ⟨d, w, expect_ok_iff.2 ⟨h.decision, rfl⟩, bind_ok_iff.2 ⟨(), w,
          checkAll_ok.2 ⟨h.guards, rfl⟩, bind_ok_iff.2 ⟨(), w, require_ok_iff.2 ⟨h.graph, rfl⟩,
            bind_ok_iff.2 ⟨(), m, payEscrow_ok.2 hr, modifyFam_ok_iff.2 rfl⟩⟩⟩⟩⟩⟩⟩

theorem settle_within (ctx : PCtx A) (a : SettleArgs) :
    (settle ctx a).Within Effects.transfers :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (checkAll_within _) fun _ => .bind (.require _ _) fun _ =>
      .bind (payEscrow_within ..) fun _ => .modifyFam rfl _

/-- Only the coordinator's certified decision closes an obligation, inside its interval, once. -/
theorem settle_authority {ctx : PCtx A} {a : SettleArgs} {w w' : World (PState A)}
    (h : (settle ctx a).run w = .ok ((), w')) :
    ∃ p d, original ctx w.fam a.dataspace = some p ∧ a.proof.record = .decision d ∧
      p.tracker.verifyRecord ctx.crypto (keptFor p d.tx) a.proof = true ∧
      (∀ e, p.entry d.tx = some e → e.settled = none ∧
        inObligation e d.outcome a.proof.block = true) := by
  obtain ⟨p, d, m, hs, _⟩ := settle_ok.1 h
  have hg := hs.guards
  simp only [settleGuards, passed_cons] at hg
  have hd := hs.decision
  have hrec : a.proof.record = .decision d := by
    unfold SettleArgs.decision at hd
    split at hd
    · rename_i x hx; cases hd; exact hx
    · cases hd
  refine ⟨p, d, hs.participant, hrec, hg.2.1, fun e he => ?_⟩
  rw [he] at hg
  simp only [Option.all_some, Option.isNone_iff_eq_none] at hg
  exact ⟨hg.2.2.2.1, hg.2.2.1⟩

theorem settle_conserves {ctx : PCtx A} {a : SettleArgs} {w w' : World (PState A)}
    (h : (settle ctx a).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply :=
  (settle_within ctx a).supply_eq rfl rfl rfl h

/-- Commit splits principal and fee. Abort returns the entire original debit. -/
theorem settle_payment {p : Participant} {s : Escrow} (_ : p.escrow s.tx = some s) :
    (releaseMove s .commit).2.1.account = s.leg.destination ∧
    (releaseMove s .abort).2.1.account = s.leg.source.account ∧
    (releaseMove s .commit).2.2 = s.leg.amount ∧ (feeMove s .commit).2.2 = s.leg.fee ∧
    (releaseMove s .abort).2.2 = s.leg.funded ∧ (feeMove s .abort).2.2 = 0 :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- A settled entry refuses every further decision. -/
theorem settle_once {ctx : PCtx A} {a : SettleArgs} {w w' : World (PState A)} {p : Participant}
    {d : Decision} {e : PEntry} {o : Outcome} (hp : original ctx w.fam a.dataspace = some p)
    (hd : a.proof.record = .decision d) (he : p.entry d.tx = some e) (hs : e.settled = some o) :
    (settle ctx a).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨p', d', hp', hd', _, hall⟩ := settle_authority h
  rw [hp] at hp'; cases hp'
  rw [hd] at hd'; cases hd'
  have := (hall e he).1
  rw [hs] at this; cases this

isi "iroha.sumeragi.amx.settle.v1" where
  rust := ["crates/iroha_core/src/sumeragi/amx/native.rs::impl Execute for SettleAmxV1",
    "crates/iroha_core/src/sumeragi/amx/native.rs::pub fn execute_settle_original",
    "crates/iroha_data_model/src/sumeragi_amx/participant.rs::pub fn settle",
    "crates/iroha_core/src/retail_fee/amx.rs::pub(crate) fn commit_native_amx_payment(",
    "crates/iroha_core/src/retail_fee/amx.rs::fn collect_after_delivery(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn retained(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn precheck_numeric_asset_transfer_delta_exact_with_control_policy(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_resolved_numeric_asset_transfer_policies(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_verified_amx_movement"]
  model := settle
  characterization := [settle_ok]
  effects := [settle_within]
  authority := [settle_authority]
  conservation := [settle_conserves]
  invariant := [settle_once]

end Iroha.Isi.Amx
