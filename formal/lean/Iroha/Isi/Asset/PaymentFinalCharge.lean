import Iroha.Isi.Asset.PaymentFinalQuote
import Iroha.Isi.Asset.NumericApply

/-! The transaction's customer charge through receipt, wallet counter, and native transcript
flush. Fee collection enters Core.move on the distinct source/treasury domain. The native reward
credit journal and block-wide evidence-budget check run after this program. -/
namespace Iroha.Isi.Asset.PaymentFinal

structure NativeReceipt where
  id : Nat
  account : AccountId
  wallet : AccountId
  sequence : Nat
  previous : Option Nat
  policyHash : Nat
  height : Nat
  tx : Nat
  /-- Payment kind, with scheduled = collected = assessment fee, waived = 0 and no effective time. -/
  assessment : Assessment

structure State where
  numeric : Numeric.State
  context : Context
  paymentReceipts : AccountId × Nat → Option NativeReceipt
  /-- The ordinal's canonical path and the completed payment receipt frames are encoded before storage. -/
  pathEncodes : AccountId × Nat → Bool
  receiptEncodes : NativeReceipt → Bool
  hashReceipt : NativeReceipt → Option Nat

abbrev W := World State
def numeric (w : W) : Numeric.W := ⟨w.ledger,w.authz,w.fam.numeric⟩

def numericLens : Lens State Numeric.State where
  get := State.numeric
  put s n := {s with numeric := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def collect (c : Charge) : Prog Numeric.State Unit := do
  let w ← view
  let n := c.assessment.fee
  let src := c.source
  let dst := w.fam.maintenance.amx.paymentAsset c.policy.treasury c.policy.asset
  let q := n * Maintenance.minorUnit
  let (x,y) ← readResult (do
    Numeric.noPrivate w src
    let after ← lookup (checkedSub (w.ledger.amount src) q) .arithmetic
    Numeric.reserveFloor w.fam.custody w.ledger src after
    let x ← cents (w.ledger.amount src)
    check (n ≤ x) .arithmetic
    let y ← cents (w.ledger.amount dst)
    check (y+n < 2^64) .arithmetic
    check (Maintenance.treasuryFits (Numeric.mw w) dst ((y+n) * Maintenance.minorUnit))
    if x != n then Numeric.assignable w.ledger src ((x-n) * Maintenance.minorUnit)
    Numeric.assignable w.ledger dst ((y+n) * Maintenance.minorUnit)
    pure (x,y))
  require (src != dst) .policy
  move src dst q
  modifyFam fun s =>
    let m := s.maintenance
    let indices := Maintenance.touched m.indices w.ledger src (w.ledger.bal src).isSome (x-n)
    let indices := Maintenance.touched indices w.ledger dst (w.ledger.bal dst).isSome (y+n)
    {s with maintenance := {m with
      indices
      transcripts := m.transcripts ++ [⟨src,dst.account,c.id,n,x,y⟩]}}
  Numeric.observe src
  modifyFam fun s =>
    let m := s.maintenance
    {s with maintenance := {m with
      credits := m.credits ++ [(projectedPolicy c.policy,c.assessment.period,n)]}}

/-- Native payment receipts share the maintenance wallet head, sequence index and SMT. -/
def storePayment (s : State) (c : Charge) : Except Err State := do
  let m := s.numeric.maintenance
  let hash ← lookup c.policy.computedDigest .malformed
  let ev := m.evidence
  let a := c.source.account
  let key := (a,c.id)
  check ((s.paymentReceipts key).isNone && (ev.receipts key).isNone) .alreadyExists
  let wallet := (← ev.walletId a).getD a
  let (ev,h) ← match ← ev.heads wallet with
    | some h => pure (ev,h)
    | none => do
      let h : Maintenance.Head := ⟨wallet,a,0,none,m.height⟩
      pure (← Maintenance.writeHead m.hashes ev h,h)
  check (h.account == a)
  let seq := h.seq+1
  check (seq < 2^64) .arithmetic
  check (ev.ordinals (h.wallet,seq)).isNone .alreadyExists
  let receipt : NativeReceipt := ⟨c.id,a,h.wallet,seq,h.previous,hash,m.height,c.tx,c.assessment⟩
  check (s.pathEncodes key && s.receiptEncodes receipt) .malformed
  let ev := {ev with ordinals := replace ev.ordinals (h.wallet,seq) (some key)}
  let digest ← lookup (s.hashReceipt receipt) .malformed
  let ev ← Maintenance.writeHead m.hashes ev {h with seq, previous := some digest, height := m.height}
  return {s with paymentReceipts := replace s.paymentReceipts key (some receipt)
                 numeric := {s.numeric with maintenance := {m with evidence := ev}}}

def increment (c : Charge) : Prog Numeric.State Unit := Numeric.mutate fun w => do
  let m := w.fam.maintenance
  let some recd ← m.wallets c.source.account | return w.fam
  let n := recd.payments + c.assessment.qualifying
  check (n < 2^64) .arithmetic
  let m ← Maintenance.writeWallet m {recd with payments := n}
  return {w.fam with maintenance := m}

def deduced (c : Charge) : Prog State Unit :=
  if c.assessment.fee != 0 then (collect c).lift numericLens else pure ()

def charge (c : Charge) : Prog State Unit := do
  deduced c
  let w ← view
  let s ← readResult (storePayment w.fam c)
  setFam s
  (increment c).lift numericLens

def clear (s : State) := {s with numeric := {s.numeric with payment := {s.numeric.payment with observed := []}}}

def customer (w : W) := assess w.fam.context (numeric w)

def applyCharge (o : Option Charge) : Prog State Unit :=
  match o with | some c => charge c | none => pure ()

/-- Successful completion of the customer portion, up to the handoff of queued reward credits. -/
def finishCustomer : Prog State Unit := do
  let w ← view
  let candidate ← readResult (customer w)
  modifyFam clear
  applyCharge candidate
  (Transcript.flush Numeric.transcriptLens Numeric.maintenanceLens).lift numericLens


theorem charge_ok (c) (w v : W) {u : Unit} : (charge c).run w = .ok (u,v) ↔
    ∃ m s, (deduced c).run w = .ok ((),m) ∧ storePayment m.fam c = .ok s ∧
      ((increment c).lift numericLens).run {m with fam := s} = .ok ((),v) := by
  cases u
  isi_ok [charge,readResult_ok]
  grind

theorem finish_ok (w v : W) : finishCustomer.run w = .ok ((),v) ↔
    ∃ o m, customer w = .ok o ∧
      (applyCharge o).run {w with fam := clear w.fam} = .ok ((),m) ∧
      ((Transcript.flush Numeric.transcriptLens Numeric.maintenanceLens).lift numericLens).run m = .ok ((),v) := by
  isi_ok [finishCustomer,readResult_ok]
  grind

theorem collect_within (c) : (collect c).Within Effects.transfers := by
  unfold collect
  exact Prog.Within.bind Prog.Within.view fun _ => Prog.Within.bind (readResult_within _ _) fun _ =>
    Prog.Within.bind (Prog.Within.require _ _) fun _ => Prog.Within.bind (Prog.Within.move _ _ _ rfl) fun _ =>
    Prog.Within.bind (Prog.Within.modifyFam rfl _) fun _ =>
    Prog.Within.bind (Numeric.observe_within Effects.transfers rfl _) fun _ => Prog.Within.modifyFam rfl _

theorem charge_within (c) : (charge c).Within Effects.transfers := by
  have hd : (deduced c).Within Effects.transfers := by
    unfold deduced
    split <;> first | exact Prog.Within.lift _ (collect_within _) | exact Prog.Within.pure _
  unfold charge
  exact Prog.Within.bind hd fun _ => Prog.Within.bind Prog.Within.view fun _ =>
    Prog.Within.bind (readResult_within _ _) fun _ => Prog.Within.bind (Prog.Within.setFam rfl _) fun _ =>
      Prog.Within.lift numericLens (Numeric.mutate_within Effects.transfers rfl _)

theorem finish_within : finishCustomer.Within Effects.transfers := by
  have hc (o) : (applyCharge o).Within Effects.transfers := by
    cases o <;> first | exact Prog.Within.pure _ | exact charge_within _
  unfold finishCustomer
  exact Prog.Within.bind Prog.Within.view fun w => Prog.Within.bind (readResult_within _ _) fun o =>
    Prog.Within.bind (Prog.Within.modifyFam rfl _) fun _ => Prog.Within.bind (hc o) fun _ =>
      Prog.Within.lift numericLens (Transcript.flush_within _ _ Effects.transfers rfl)


theorem finish_conserves {w v} (h : finishCustomer.run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := finish_within.supply_eq rfl rfl rfl h

end Iroha.Isi.Asset.PaymentFinal
