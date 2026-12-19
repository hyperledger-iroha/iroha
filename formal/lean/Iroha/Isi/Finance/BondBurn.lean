import Iroha.Isi.Finance.BondMovement

/-! # Verified treasury and redemption burns

Both use the shared routed debit, prechecked supply reduction, maintenance settlement,
asset indexes and wallet observation. Only a treasury retirement charges outbound capacity.
-/
namespace Iroha.Isi.Finance.Bond
open Iroha.Isi.Asset

inductive BurnKind where | treasury | redemption deriving DecidableEq

def burnChecks (b : State) (purpose : BurnKind) (a : AccountId) (k : AssetKey) (q : Nat)
    (w : Numeric.W) : Except Err (Option Controls.Record) := do
  Numeric.rewardDebit w k q
  if purpose == .treasury then check (Numeric.sourceAuthority w a k) .unauthorized
  Numeric.noPrivate w k
  let c := w.fam.custody
  check (!Numeric.nativeEscrow c k)
  check (b.vaults k.account).isNone
  if purpose == .treasury then Numeric.noFx c k
  Numeric.noSora c k
  Numeric.noKagemusha c k
  check (!c.sccpRoutes.contains k.account)
  let sp ← lookup (w.ledger.spec k.definition)
  check (sp.admits q) .spec
  let mut outbound := none
  if purpose == .treasury then
    check (Numeric.transparent (w.fam.privacy k.definition) w.fam.maintenance.height)
    Numeric.usePolicy w k.definition [k] q
    if q != 0 then check ((← Numeric.activeRecord w.fam.maintenance w.ledger k).all Controls.Record.outgoing)
    let before ← Numeric.activeRecord w.fam.maintenance w.ledger k
    outbound ← Numeric.outbound w.fam.maintenance.controls.now q before
  let old ← lookup (w.ledger.bal k)
  let remaining ← lookup (checkedSub old q) .arithmetic
  check (sp.admits remaining) .spec
  let _ ← lookup (checkedSub (w.ledger.supply k.definition) q) .arithmetic
  return outbound

def controlsAfter (k : AssetKey) : Option Controls.Record → Prog Numeric.State Unit
  | some c => Numeric.updateControl k c
  | none => pure ()

def verifiedBurn (b : State) (purpose : BurnKind) (a : AccountId) (k : AssetKey) (q : Nat) :
    Prog Numeric.State Unit := do
  let s ← Numeric.read fun w => Numeric.feeBurnBefore w k
  Numeric.settle s
  let control ← Numeric.read (burnChecks b purpose a s q)
  Numeric.debit s q
  controlsAfter s control

def BurnResult (b : State) (purpose : BurnKind) (a : AccountId) (k : AssetKey) (q : Nat) (w v : Numeric.W) : Prop :=
  ∃ s m c n, Numeric.feeBurnBefore w k = .ok s ∧
    (Numeric.settle s).run w = .ok ((),m) ∧ burnChecks b purpose a s q m = .ok c ∧
    Numeric.DebitSuccess s q m n ∧ (controlsAfter s c).run n = .ok ((),v)

theorem verifiedBurn_ok (b p a k q w v) {u : Unit} :
    (verifiedBurn b p a k q).run w = .ok (u,v) ↔ BurnResult b p a k q w v := by
  cases u
  have debit (s q m n) {u : Unit} : (Numeric.debit s q).run m = .ok (u,n) ↔ Numeric.DebitSuccess s q m n := by
    cases u; exact Numeric.debit_ok ..
  isi_ok [verifiedBurn,BurnResult,Numeric.read_ok,debit]
  grind

def burnClass : Effects := {fam := true, moves := true, burns := true}

theorem verifiedBurn_within (b p a k q) : (verifiedBurn b p a k q).Within burnClass := by
  have hc (s c) : (controlsAfter s c).Within burnClass := by
    cases c <;> first | exact Prog.Within.pure _ | exact Numeric.updateControl_within burnClass rfl rfl _ _
  unfold verifiedBurn
  effects [Numeric.read_within,Numeric.settle_within burnClass rfl rfl,
    Numeric.debit_within burnClass rfl rfl rfl,hc]

private theorem feeKey {w k s} (h : Numeric.feeBurnBefore w k = .ok s) :
    s.definition = k.definition := by
  unfold Numeric.feeBurnBefore at h
  simp only [bind,Except.bind,pure,Except.pure] at h
  repeat' first | contradiction | split at h
  cases h
  exact (Routing.resolve_preserves_identity (by assumption)).2

/-- All maintenance transfers preserve supply. Only the named bond definition loses units,
even when either routing lookup changes the balance scope. -/
theorem burn_exact {b p a k q w v} (ok : BurnResult b p a k q w v) :
    v.ledger.supply k.definition + q = w.ledger.supply k.definition ∧
    ∀ d, d ≠ k.definition → v.ledger.supply d = w.ledger.supply d := by
  obtain ⟨s,m,c,n,hk,hm,_,debit,hv⟩ := ok
  obtain ⟨t,o,_,l,resolved,settled,_,hl,observed⟩ := debit
  have ht : t.definition = s.definition := by
    simp only [bind,Except.bind,pure,Except.pure] at resolved
    repeat' first | contradiction | split at resolved
    cases resolved
    exact (Routing.resolve_preserves_identity (by assumption)).2
  have keyDef := ht.trans (feeKey hk)
  have sc : (controlsAfter s c).Within Effects.transfers := by
    cases c <;> first | exact Prog.Within.pure _ | exact Numeric.updateControl_within _ rfl rfl _ _
  have finalSupply := sc.supply_eq rfl rfl rfl hv
  have afterLedger := Numeric.observe_ledger observed
  have sourceSupply := (Numeric.settle_within Effects.transfers rfl rfl s).supply_eq rfl rfl rfl hm
  have innerSupply := (Numeric.settle_within Effects.transfers rfl rfl t).supply_eq rfl rfl rfl settled
  obtain ⟨_,bound,_,_,_,_,sup,_⟩ := Ledger.burn_ok hl
  change n.ledger = l at afterLedger
  rw [finalSupply,afterLedger]
  constructor
  · rw [sup,← keyDef,if_pos rfl,Nat.sub_add_cancel bound,innerSupply,sourceSupply]
  · intro d hd
    rw [sup,if_neg (fun e => hd (e.trans keyDef)),innerSupply,sourceSupply]

/-- The smallest joint class for both bond burn paths allows only transfers and burns. -/
theorem supply_burns {σ : Type} {p : Prog σ Unit} {w v : World σ} (within : p.Within burnClass)
    (ok : p.run w = .ok ((),v)) (d : AssetDefId) :
    v.ledger.supply d + burnedBy d (p.trace w) = w.ledger.supply d := by
  have he := within.trace_allows w
  have hr : ∀ e ∈ p.trace w, e.retires d = false := by
    intro e h; have := he e h; cases e <;> simp_all [burnClass,Effects.allows,LedgerEvent.retires]
  have noneMint (es : List LedgerEvent) (hall : ∀ e ∈ es, burnClass.allows e = true) :
      mintedBy d es = 0 := by
    induction es with
    | nil => rfl
    | cons e es ih =>
      have ht := ih (fun x hx => hall x (List.mem_cons_of_mem _ hx))
      have h₁ := hall e List.mem_cons_self
      have hz : e.minted d = 0 := by cases e <;> simp_all [burnClass,Effects.allows,LedgerEvent.minted]
      change e.minted d + mintedBy d es = 0
      rw [hz,ht]
  have hm := noneMint _ he
  simpa only [hm,Nat.add_zero] using run_supply ok d hr

end Iroha.Isi.Finance.Bond
