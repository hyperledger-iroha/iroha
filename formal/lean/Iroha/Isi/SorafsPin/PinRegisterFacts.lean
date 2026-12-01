import Iroha.Isi.SorafsPin.PinRegister

/-!
# Facts about pin registration
-/

namespace Iroha.Isi.SorafsPin.Pin
open Pricing

variable {env : Env} {a : AccountId} {m : Manifest} {b : Option Binding} {parent : Option Nat}
  {digest : Nat} {encodes : Bool} {w w' : World State}

/-- Without an alias the registration consults no permission of anybody. -/
theorem Register.permissionless (h : (Register.exec env a m none parent digest encodes).run w =
    .ok ((), w')) (z : Authz) :
    ∃ v, (Register.exec env a m none parent digest encodes).run { w with authz := z } =
      .ok ((), v) := by
  obtain ⟨p, l, g, hm, _⟩ := (Register.exec_ok_iff ..).1 h
  refine ⟨_, (Register.exec_ok_iff ..).2 ⟨p, l, ?_, hm, rfl⟩⟩
  exact ⟨g.decodes, g.retention, g.policy, by simp, g.parentOk, g.fresh, g.admitted, g.ordered,
    g.priced, g.feeAllowed, g.aliasAgain⟩

/-- Reserving an alias requires the exact permission. -/
theorem Register.alias_authority {x : Binding}
    (h : (Register.exec env a m (some x) parent digest encodes).run w = .ok ((), w')) :
    w.authz.holds a aliasPerm = true := by
  obtain ⟨_, _, g, _, _⟩ := (Register.exec_ok_iff ..).1 h
  exact (g.alias x rfl).1

/-- A registered digest is never registered again. -/
theorem Register.no_replay {c : AccountId} {b' parent' digest' encodes'}
    (h : (Register.exec env a m b parent digest encodes).run w = .ok ((), w')) :
    ¬ ∃ v, (Register.exec env c m b' parent' digest' encodes').run w' = .ok ((), v) := by
  obtain ⟨p, l, g, _, rfl⟩ := (Register.exec_ok_iff ..).1 h
  rintro ⟨v, hv⟩
  obtain ⟨_, _, g', _, _⟩ := (Register.exec_ok_iff ..).1 hv
  have := g'.fresh
  simp [registered] at this

/-- The new record names its payer, is never retired, and pays exactly the scheduled fee. -/
theorem Register.record (h : (Register.exec env a m b parent digest encodes).run w =
    .ok ((), w')) : ∃ fee pin, w.fam.schedule.pinFee m.cls m.bytes m.replicas w.fam.epoch
      m.retention = some fee ∧ w'.fam.pins.get m.digest = some pin ∧
      pin.submitter = a ∧ pin.fee = some ⟨a, w.fam.cfg.feeAsset, w.fam.cfg.treasury, fee⟩ ∧
      pin.submitted = w.fam.epoch ∧ w.fam.epoch < pin.retention ∧
      pin.status = (if w.fam.cfg.requireCouncil then .pending else .approved w.fam.epoch) := by
  obtain ⟨p, l, g, _, rfl⟩ := (Register.exec_ok_iff ..).1 h
  exact ⟨p.fee, _, g.priced, by simp [registered]; rfl, rfl, rfl, rfl, g.retention, rfl⟩

/-- The fee moves from the submitter to the configured treasury and no total changes. -/
theorem Register.conserves (h : (Register.exec env a m b parent digest encodes).run w =
    .ok ((), w')) : w'.ledger.supply = w.ledger.supply ∧
    ∃ fee, w.fam.schedule.pinFee m.cls m.bytes m.replicas w.fam.epoch m.retention = some fee ∧
      fee ≤ w.ledger.amount ⟨a, w.fam.cfg.feeAsset, .global⟩ ∧
      (a ≠ w.fam.cfg.treasury →
        w'.ledger.amount ⟨a, w.fam.cfg.feeAsset, .global⟩ + fee =
          w.ledger.amount ⟨a, w.fam.cfg.feeAsset, .global⟩ ∧
        w'.ledger.amount ⟨w.fam.cfg.treasury, w.fam.cfg.feeAsset, .global⟩ =
          w.ledger.amount ⟨w.fam.cfg.treasury, w.fam.cfg.feeAsset, .global⟩ + fee) := by
  obtain ⟨p, l, g, hm, rfl⟩ := (Register.exec_ok_iff ..).1 h
  obtain ⟨_, hle, _, _, _, hs, _, _, ham⟩ := Ledger.move_ok hm
  refine ⟨hs, p.fee, g.priced, hle, fun hne => ?_⟩
  have h1 : (⟨a, w.fam.cfg.feeAsset, .global⟩ : AssetKey) ≠
      ⟨w.fam.cfg.treasury, w.fam.cfg.feeAsset, .global⟩ := by
    intro he; exact hne (congrArg AssetKey.account he)
  constructor
  · show l.amount _ + p.fee = _
    rw [ham, if_neg h1, if_pos rfl]; omega
  · show l.amount _ = _
    rw [ham, if_neg h1, if_neg (Ne.symm h1), if_pos rfl]

/-- Ceilings: the charged global and per-account usage stay within the configured limits. -/
theorem Register.bounded (h : (Register.exec env a m b parent digest encodes).run w =
    .ok ((), w')) : ∃ u v, w'.fam.globalUsage = some u ∧ w'.fam.usage a = some v ∧
      u.count ≤ w.fam.cfg.maxManifests ∧ u.bytes ≤ w.fam.cfg.maxBytes ∧
      v.count ≤ w.fam.cfg.maxManifestsPer ∧ v.bytes ≤ w.fam.cfg.maxBytesPer := by
  obtain ⟨p, l, g, _, rfl⟩ := (Register.exec_ok_iff ..).1 h
  refine ⟨p.global, p.usage, rfl, by simp [registered], ?_⟩
  have ha := g.admitted
  simp only [admission, Option.bind_eq_bind, Option.bind_eq_some_iff] at ha
  obtain ⟨u, _, ha⟩ := ha
  split at ha
  · rename_i hw
    simp only [Option.bind_eq_some_iff] at ha
    obtain ⟨v, _, ha⟩ := ha
    split at ha
    · rename_i hv
      simp only [Option.bind_eq_some_iff] at ha
      obtain ⟨x, _, ha⟩ := ha
      split at ha
      · simp only [Option.some.injEq, Prod.mk.injEq] at ha
        obtain ⟨rfl, rfl, _, _⟩ := ha
        simp only [within, Bool.and_eq_true, decide_eq_true_eq] at hw hv
        exact ⟨hw.1, hw.2, hv.1, hv.2⟩
      · cases ha
    · cases ha
  · cases ha

/-- The predecessor check never reads the predecessor's submitter. -/
theorem lineageFor_ignores_owner (s : State) (d q : Nat) (p : Pin) (c : AccountId)
    (hp : s.pins.get q = some p) :
    lineageFor { s with pins := s.pins.put q { p with submitter := c } } d (some q) =
      lineageFor s d (some q) := by
  simp only [lineageFor, Table.get_put, if_true, hp]
  cases s.lineage q <;> rfl

/-- Counterexample to predecessor ownership: a registration that names predecessor `q` consumes one
unit of `q`'s bounded, never-released successor budget, and its lineage check gives the same answer
whoever submitted `q`. -/
theorem Register.successor_counterexample {q : Nat}
    (h : (Register.exec env a m b (some q) digest encodes).run w = .ok ((), w')) :
    ∃ p l, w.fam.pins.get q = some p ∧ w.fam.lineage q = some l ∧
      w'.fam.lineage q = some ⟨l.depth, l.successors + 1⟩ ∧
      ∀ c : AccountId, lineageFor { w.fam with pins := w.fam.pins.put q { p with submitter := c } }
        m.digest (some q) = lineageFor w.fam m.digest (some q) := by
  obtain ⟨p, l, g, _, rfl⟩ := (Register.exec_ok_iff ..).1 h
  have ha := g.admitted
  simp only [admission, Option.bind_eq_bind, Option.bind_eq_some_iff] at ha
  obtain ⟨u, _, ha⟩ := ha
  split at ha
  · simp only [Option.bind_eq_some_iff] at ha
    obtain ⟨v, _, ha⟩ := ha
    split at ha
    · simp only [Option.bind_eq_some_iff] at ha
      obtain ⟨x, hx, ha⟩ := ha
      split at ha
      · simp only [Option.some.injEq, Prod.mk.injEq] at ha
        obtain ⟨_, _, _, hpar⟩ := ha
        unfold lineageFor at hx
        dsimp only at hx
        split at hx
        · cases hx
        · split at hx
          · rename_i pin lin hpin hlin
            split at hx
            · cases hx
            · split at hx
              · rename_i ch up hch hup
                split at hx
                · cases hx
                  refine ⟨pin, lin, hpin, hlin, ?_, fun c => lineageFor_ignores_owner _ _ _ _ _ hpin⟩
                  simp only at hpar
                  simp only [registered, ← hpar, upd_apply, if_true]
                  unfold Lineage.addSuccessor at hup
                  split at hup <;> simp at hup
                  rw [← hup]
                · cases hx
              · cases hx
          · cases hx
      · cases ha
    · cases ha
  · cases ha

end Iroha.Isi.SorafsPin.Pin
