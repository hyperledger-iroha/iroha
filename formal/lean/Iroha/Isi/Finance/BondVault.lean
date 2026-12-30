import Iroha.Isi.Finance.BondReachable

/-! Physical balance coverage at the bond handler boundary when the two participating
accounts have no retail maintenance enrollment and the payment asset is globally routed. -/
namespace Iroha.Isi.Finance.Bond.Vault
open Iroha.Isi.Asset

def Unenrolled (w : Numeric.W) (a : AccountId) : Prop :=
  w.fam.maintenance.wallets a = .ok none

private theorem settle_idle {w : Numeric.W} {k : AssetKey} (hu : Unenrolled w k.account) :
    (Numeric.settle k).run w = .ok ((),w) := by
  have hp : Maintenance.plan (Numeric.mw w) k = .ok none := by
    simp [Maintenance.plan,Numeric.mw,Unenrolled] at hu ⊢
    simp [hu,bind,Except.bind,pure,Except.pure]
  have hm : (Maintenance.settle k).run (Numeric.mw w) = .ok ((),Numeric.mw w) := by
    simp [Maintenance.settle,hp,readResult]
  rw [Numeric.settle,Prog.run_lift]
  dsimp only [Numeric.mw] at hm
  simp [Numeric.maintenanceLens,hm]

theorem settle_eq {w v : Numeric.W} {k : AssetKey} {u : Unit} (hu : Unenrolled w k.account)
    (h : (Numeric.settle k).run w = .ok (u,v)) : v = w := by
  cases u
  rw [settle_idle hu] at h
  exact (Prod.mk.inj (Except.ok.inj h)).2.symm

private theorem observe_idle {w : Numeric.W} {k : AssetKey} (hu : Unenrolled w k.account) :
    (Numeric.observe k).run w = .ok ((),w) := by
  apply Numeric.mutate_ok.mpr
  exact ⟨w.fam,by simp [Unenrolled] at hu; simp [hu,bind,Except.bind,pure,Except.pure],rfl⟩

private theorem applyIndices_wallets (l p rows s) :
    (Numeric.applyIndices l p rows s).maintenance.wallets = s.maintenance.wallets := by
  simp [Numeric.applyIndices]
  split <;> rfl

theorem principal_wallets {p : Numeric.Plan} {w v} (hs : Unenrolled w p.source.account)
    (ht : Unenrolled w p.destination.account) (h : (Numeric.principal p).run w = .ok ((),v)) :
    v.fam.maintenance.wallets = w.fam.maintenance.wallets := by
  unfold Numeric.principal at h
  simp only [bind_ok_iff,view_ok_iff,readResult_ok,require_ok_iff,move_ok_iff,modifyFam_ok_iff] at h
  obtain ⟨_,_,⟨rfl,rfl⟩,_,_,⟨_,rfl⟩,_,_,⟨_,rfl⟩,_,_,⟨l,_,rfl⟩,_,_,rfl,_,mid,h₁,h₂⟩ := h
  rw [observe_idle (by unfold Unenrolled; rw [applyIndices_wallets]; exact hs)] at h₁
  cases h₁
  split at h₂
  · rw [observe_idle (by unfold Unenrolled; rw [applyIndices_wallets]; exact ht)] at h₂
    cases h₂
    exact applyIndices_wallets ..
  · obtain ⟨_,rfl⟩ := pure_ok_iff.mp h₂
    exact applyIndices_wallets ..

private theorem control_ledger {w v : Numeric.W} {k r} (hu : Unenrolled w k.account)
    (h : (Numeric.updateControl k r).run w = .ok ((),v)) : v.ledger = w.ledger := by
  obtain ⟨_,_,hw,rest⟩ := bind_ok_iff.mp h
  rw [view_ok_iff] at hw
  rw [hw.1, hw.2] at rest
  obtain ⟨_,m,settle,write⟩ := bind_ok_iff.mp rest
  have eq := settle_eq (k := w.fam.maintenance.amx.paymentAsset k.account r.definition) hu settle
  subst m
  obtain ⟨_,_,rfl⟩ := Numeric.mutate_ok.mp write
  rfl

theorem persist_ledger {p : Numeric.Plan} {w v : Numeric.W} (h₀ : Unenrolled w p.source.account)
    (h : (Numeric.persistPlan p).run w = .ok ((),v)) : v.ledger = w.ledger := by
  unfold Numeric.persistPlan at h
  cases hc : p.controlAfter <;> simp only [hc] at h
  all_goals
    obtain ⟨⟨⟩,m,h₁,h₂⟩ := bind_ok_iff.mp h
    have ea : m.ledger = w.ledger := by
      first | rw [(pure_ok_iff.mp h₁).2] | exact control_ledger h₀ h₁
    cases hr : p.retail <;> simp only [hr] at h₂
    · rw [(pure_ok_iff.mp h₂).2,ea]
    · obtain ⟨_,_,rfl⟩ := Numeric.mutate_ok.mp h₂
      exact ea

private theorem global_resolve {g l k hint r} (h₀ : g.restricted k.definition = false)
    (h₁ : k.scope = .global) (h : Routing.resolve g l k hint = .ok r) : r = k := by
  unfold Routing.resolve at h
  simp only [h₀,h₁,Bool.false_eq_true,if_false,bind,Except.bind,pure,Except.pure] at h
  repeat' first | contradiction | split at h
  cases h
  cases k
  simp_all

theorem global_keys {g l s t x y}
    (hs : g.restricted s.definition = false) (ht : g.restricted t.definition = false)
    (sg : s.scope = .global) (tg : t.scope = .global)
    (h : Routing.transferKeys g l s t = .ok (x,y)) : x = s ∧ y = t := by
  unfold Routing.transferKeys at h
  simp only [bind,Except.bind,pure,Except.pure] at h
  repeat' first | contradiction | split at h
  cases h
  exact ⟨global_resolve hs sg (by assumption),global_resolve ht tg (by assumption)⟩

private theorem routed {b purpose s t q w x y} (h : assetKeys b purpose s t q w = .ok (x,y)) :
    Routing.transferKeys w.fam.routing w.ledger s t = .ok (x,y) := by
  unfold assetKeys at h
  cases purpose <;> simp only [beq_self_eq_true,if_true,bind,Except.bind,pure,Except.pure] at h
  all_goals
    repeat' first | contradiction | split at h
    cases h
    assumption


private theorem prepare_idle {b purpose a s t q w p v}
    (hs : Unenrolled w s.account) (ht : Unenrolled w t.account)
    (rs : w.fam.routing.restricted s.definition = false) (rt : w.fam.routing.restricted t.definition = false)
    (sg : s.scope = .global) (tg : t.scope = .global)
    (h : (prepareLeg b purpose a s t q).run w = .ok (p,v)) :
    v = w ∧ p.source = s ∧ p.destination = t ∧ p.amount = q ∧ s ≠ t := by
  unfold prepareLeg at h
  obtain ⟨_,m₁,read,h₁⟩ := bind_ok_iff.mp h
  have meq := (Numeric.read_ok.mp read).2
  subst m₁
  obtain ⟨_,m₂,recv,h₂⟩ := bind_ok_iff.mp h₁
  have meq := (Numeric.read_ok.mp recv).2
  subst m₂
  obtain ⟨⟨k,l⟩,m₃,runKeys,h₃⟩ := bind_ok_iff.mp h₂
  obtain ⟨keys,meq⟩ := Numeric.read_ok.mp runKeys
  subst m₃
  obtain ⟨ek,el⟩ := global_keys rs rt sg tg (routed keys)
  subst k
  subst l
  obtain ⟨_,m₄,settledS,h₄⟩ := bind_ok_iff.mp h₃
  have eq := settle_eq hs settledS
  subst m₄
  obtain ⟨_,m₅,settledT,h₅⟩ := bind_ok_iff.mp h₄
  have eq := settle_eq ht settledT
  subst m₅
  obtain ⟨hp,veq⟩ := Numeric.read_ok.mp h₅
  subst v
  simp only [bind,Except.bind,pure,Except.pure] at hp
  repeat' first | contradiction | split at hp
  all_goals cases hp; exact ⟨rfl,rfl,rfl,rfl,routed_distinct keys⟩

/-- A successful typed movement changes the global physical holdings by exactly its
principal if neither endpoint is enrolled. Other accounts may have active fee policies. -/
theorem movement_balances {b codec purpose a d i s t q funded paid w v}
    (hs : Unenrolled w s.account) (ht : Unenrolled w t.account)
    (rs : w.fam.routing.restricted s.definition = false) (rt : w.fam.routing.restricted t.definition = false)
    (sg : s.scope = .global) (tg : t.scope = .global)
    (h : MovementResult b codec purpose a d i s t q funded paid w v) :
    v.ledger.amount s = w.ledger.amount s - q ∧ v.ledger.amount t = w.ledger.amount t + q := by
  obtain ⟨_,p,_,_,_,prep,_,_,wrapped⟩ := h
  obtain ⟨peq,src,dst,amount,distinct⟩ := prepare_idle hs ht rs rt sg tg prep
  rw [peq] at wrapped
  obtain ⟨_,_,_,m,_,_,app,endEq⟩ := wrapped
  subst v
  unfold applyLeg at app
  obtain ⟨_,m₁,read,app₁⟩ := bind_ok_iff.mp app
  have meq := (Numeric.read_ok.mp read).2
  subst m₁
  obtain ⟨_,m₂,s₁,app₂⟩ := bind_ok_iff.mp app₁
  have meq := settle_eq (k := p.source) (by rw [src]; exact hs) s₁
  subst m₂
  obtain ⟨_,m₃,s₂,app₃⟩ := bind_ok_iff.mp app₂
  have meq := settle_eq (k := p.destination) (by rw [dst]; exact ht) s₂
  subst m₃
  obtain ⟨⟨⟩,after,principal,persist⟩ := bind_ok_iff.mp app₃
  have hw := principal_wallets (by rw [src]; exact hs) (by rw [dst]; exact ht) principal
  have hl := persist_ledger (by unfold Unenrolled; rw [hw,src]; exact hs) persist
  have sc := (Numeric.principal_conservation principal).2 s
  have tc := (Numeric.principal_conservation principal).2 t
  change m.ledger.amount s = _ ∧ m.ledger.amount t = _
  rw [hl]
  simpa [src,dst,amount,distinct,Ne.symm distinct] using And.intro sc tc


private theorem accountAfter_amount (w : Numeric.W) (a k) :
    (accountAfter w a).ledger.amount k = w.ledger.amount k := by
  unfold accountAfter
  split <;> rfl

private theorem accountAfter_family (w : Numeric.W) (a) :
    (accountAfter w a).fam = w.fam := by unfold accountAfter; split <;> rfl

/-- The funding handler adds exactly the recorded due to the vault's physical holding,
including the zero-due and first-time custody-account branches. -/
theorem fund_vault (a d i src) (w w' : FullW) {r : Record} {f : Flow} (load : w.fam.book.load d = some r)
    (flow : r.flows[i]? = some f) (payer : Unenrolled (numericWorld w) a)
    (vault : Unenrolled (numericWorld w) r.vault)
    (global : w.fam.numeric.routing.restricted r.terms.payment = false)
    (ok : (FundCashflow.exec a d i src).run w = .ok ((),w')) :
    w'.ledger.amount (key r.terms.payment r.vault) =
      w.ledger.amount (key r.terms.payment r.vault) + f.due := by
  obtain ⟨r',hr,_,_,rfl,f',hf,_,v,legs,rfl⟩ := (FundCashflow.characterization ..).1 ok
  obtain rfl := Option.some.inj (hr.symm.trans load)
  obtain rfl := Option.some.inj (hf.symm.trans flow)
  change v.ledger.amount _ = _
  by_cases hz : f'.due = 0
  · simp only [FundCashflow.LegResult,if_pos hz] at legs
    simp [legs,hz,numericWorld]
  · simp only [FundCashflow.LegResult,if_neg hz] at legs
    have payer' : Unenrolled (accountAfter (numericWorld w) r'.vault) a := by
      unfold Unenrolled; rw [accountAfter_family]; exact payer
    have vault' : Unenrolled (accountAfter (numericWorld w) r'.vault) r'.vault := by
      unfold Unenrolled; rw [accountAfter_family]; exact vault
    have global' : (accountAfter (numericWorld w) r'.vault).fam.routing.restricted r'.terms.payment = false := by
      rw [accountAfter_family]; exact global
    have both := movement_balances (s := key r'.terms.payment a) (t := key r'.terms.payment r'.vault)
      payer' vault' global' global' rfl rfl legs
    simpa [accountAfter_amount,numericWorld] using both.2

private theorem redemption_frame {b a k q w v}
    (hu : Unenrolled w k.account) (hb : BurnResult b .redemption a k q w v) :
    v.fam.maintenance.wallets = w.fam.maintenance.wallets ∧ v.fam.routing = w.fam.routing ∧
      ∀ j : AssetKey, j.definition ≠ k.definition → v.ledger.amount j = w.ledger.amount j := by
  obtain ⟨s,m,c,n,resolved,sm,chk,debit,last⟩ := hb
  have ids : s.account = k.account ∧ s.definition = k.definition := by
    unfold Numeric.feeBurnBefore at resolved
    simp only [bind,Except.bind,pure,Except.pure] at resolved
    repeat' first | contradiction | split at resolved
    cases resolved
    exact Routing.resolve_preserves_identity (by assumption)
  have ss : Unenrolled w s.account := ids.1 ▸ hu
  have eq := settle_eq ss sm
  subst m
  have nc : c = none := by
    unfold burnChecks at chk
    simp only [bind,Except.bind,pure,Except.pure] at chk
    repeat' first | contradiction | split at chk
    cases chk; rfl
  subst c
  have eq := (pure_ok_iff.mp last).2
  subst v
  obtain ⟨t,o,n,l,hk,st,_,burn,ob⟩ := debit
  have ids' : t.account = s.account ∧ t.definition = s.definition := by
    simp only [bind,Except.bind,pure,Except.pure] at hk
    repeat' first | contradiction | split at hk
    cases hk
    exact Routing.resolve_preserves_identity (by assumption)
  have ht : Unenrolled w t.account := ids'.1 ▸ ss
  have eq := settle_eq ht st
  subst o
  rw [observe_idle (by exact ht)] at ob
  cases ob
  refine ⟨rfl,rfl,?_⟩
  intro j diff
  have different : j ≠ t := fun e => diff ((congrArg AssetKey.definition e).trans (ids'.2.trans ids.2))
  simpa [different] using (Ledger.burn_ok burn).2.2.2.2.2.2.2 j

/-- Coupon and redemption claims consume exactly their entitlement from the global physical
vault. A redemption's holder burn cannot debit the distinct payment definition. -/
theorem claim_vault (a d i holder) (w w' : FullW) {r : Record} {f : Flow} {e : Entitlement} (load : w.fam.book.load d = some r)
    (flow : r.flows[i]? = some f) (entry : w.fam.book.entitlements d i holder = some e)
    (owner : Unenrolled (numericWorld w) holder) (vault : Unenrolled (numericWorld w) r.vault)
    (global : w.fam.numeric.routing.restricted r.terms.payment = false)
    (separate : r.terms.payment ≠ d) (ok : (ClaimCashflow.exec a d i holder).run w = .ok ((),w')) :
    w'.ledger.amount (key r.terms.payment r.vault) = w.ledger.amount (key r.terms.payment r.vault) - e.amount := by
  obtain ⟨r',hr,_,f',hf,_,_,e',he,_,m,retired,v,paid,_,_,rfl⟩ := (ClaimCashflow.characterization ..).1 ok
  obtain rfl := Option.some.inj (hr.symm.trans load)
  obtain rfl := Option.some.inj (hf.symm.trans flow)
  obtain rfl := Option.some.inj (he.symm.trans entry)
  have frame : m.fam.maintenance.wallets = w.fam.numeric.maintenance.wallets ∧
      m.fam.routing = w.fam.numeric.routing ∧
      m.ledger.amount (key r'.terms.payment r'.vault) = w.ledger.amount (key r'.terms.payment r'.vault) := by
    cases kind : f'.terms.kind with
    | coupon =>
      simp only [ClaimCashflow.Retired,kind] at retired
      rw [retired]
      exact ⟨rfl,rfl,rfl⟩
    | redemption =>
      simp only [ClaimCashflow.Retired,kind] at retired
      have ⟨wallets,routing,amounts⟩ := redemption_frame (k := key d holder) owner retired.2
      exact ⟨wallets,routing,amounts (key r'.terms.payment r'.vault) separate⟩
  change v.ledger.amount _ = _
  by_cases hz : e'.amount = 0
  · simp only [ClaimCashflow.Paid,if_pos hz] at paid
    simp [paid,hz,frame.2.2]
  · simp only [ClaimCashflow.Paid,if_neg hz] at paid
    obtain ⟨_,_,_,movement⟩ := paid
    have hm : Unenrolled m holder := by unfold Unenrolled; rw [frame.1]; exact owner
    have hv : Unenrolled m r'.vault := by unfold Unenrolled; rw [frame.1]; exact vault
    have hg : m.fam.routing.restricted r'.terms.payment = false := by rw [frame.2.1]; exact global
    exact (movement_balances (s := key r'.terms.payment r'.vault) (t := key r'.terms.payment holder)
      hv hm hg hg rfl rfl movement).1.trans (congrArg (· - e'.amount) frame.2.2)


private def liability (f : Flow) := f.funded - f.paid

private theorem liability_replace (fs : List Flow) (i : Nat) {old : Flow} (new : Flow)
    (h : fs[i]? = some old) :
    ((fs.set i new).map liability).sum + liability old =
      (fs.map liability).sum + liability new := by
  induction fs generalizing i with
  | nil => simp at h
  | cons x xs ih =>
    cases i with
    | zero =>
      simp only [List.getElem?_cons_zero,Option.some.injEq] at h
      subst old
      simp only [List.set_cons_zero,List.map_cons,List.sum_cons]
      omega
    | succ i =>
      have next := ih i (by simpa using h)
      simp only [List.set_cons_succ,List.map_cons,List.sum_cons]
      omega

private theorem stored {b : State} {d r} (h : b.load d = some r) : r.id = d := by
  have ok := List.find?_some (p := fun x : Record => x.id == d) h
  exact eq_of_beq ok

private theorem stored_head (b : State) (r : Record) : (b.store r).load r.id = some r := by
  simp [State.store,State.load]

/-- Funding preserves the vault's physical surplus over the sum of all unpaid allocations
of this bond. An initially covered vault therefore covers the returned record in full. -/
theorem fund_cover (a d i src) (w w' : FullW) {r : Record} {f : Flow}
    (load : w.fam.book.load d = some r) (flow : r.flows[i]? = some f)
    (payer : Unenrolled (numericWorld w) a) (vault : Unenrolled (numericWorld w) r.vault)
    (global : w.fam.numeric.routing.restricted r.terms.payment = false) (hc : r.Covered)
    (backed : r.vaultLiability ≤ w.ledger.amount (key r.terms.payment r.vault))
    (ok : (FundCashflow.exec a d i src).run w = .ok ((),w')) :
    ∃ next, w'.fam.book.load d = some next ∧
      next.vaultLiability = r.vaultLiability + f.due ∧
      next.vaultLiability ≤ w'.ledger.amount (key r.terms.payment r.vault) ∧
      w'.ledger.amount (key r.terms.payment r.vault) - next.vaultLiability =
        w.ledger.amount (key r.terms.payment r.vault) - r.vaultLiability := by
  have physical := fund_vault a d i src w w' load flow payer vault global ok
  obtain ⟨r',hr,_,_,_,f',hf,status,_,_,endEq⟩ := (FundCashflow.characterization ..).1 ok
  have er := Option.some.inj (hr.symm.trans load)
  have ef : f' = f := by rw [er,flow] at hf; exact (Option.some.inj hf).symm
  subst r'
  subst f'
  let fresh := {f with status := .funded, funded := f.due, fundedAt := some w.fam.book.now}
  let next := r.setFlow i fresh
  have fc := hc _ (List.mem_of_getElem? flow)
  have zero := fc.2 (by simp [status,Flow.claimable])
  have unused := fc.1
  have before : liability f = 0 := by simp [liability,zero]
  have after : liability fresh = f.due := by change f.due - f.paid = f.due; omega
  have eq := liability_replace r.flows i fresh flow
  change next.vaultLiability + liability f = r.vaultLiability + liability fresh at eq
  rw [before,after,Nat.add_zero] at eq
  refine ⟨next,?_,eq,by omega,by omega⟩
  rw [endEq]
  change (w.fam.book.store next).load d = some next
  have eqid : next.id = d := by change r.id = d; exact stored (r := r) load
  rw [← eqid]
  exact stored_head ..

/-- Claims, including redemptions, preserve the same surplus. The entitlement must fit
inside its individual flow allocation before the aggregate liability is reduced. -/
theorem claim_cover (a d i holder) (w w' : FullW) {r : Record} {f : Flow} {e : Entitlement}
    (load : w.fam.book.load d = some r) (flow : r.flows[i]? = some f)
    (entry : w.fam.book.entitlements d i holder = some e)
    (owner : Unenrolled (numericWorld w) holder) (vault : Unenrolled (numericWorld w) r.vault)
    (global : w.fam.numeric.routing.restricted r.terms.payment = false) (separate : r.terms.payment ≠ d)
    (backed : r.vaultLiability ≤ w.ledger.amount (key r.terms.payment r.vault))
    (ok : (ClaimCashflow.exec a d i holder).run w = .ok ((),w')) :
    ∃ next, w'.fam.book.load d = some next ∧
      next.vaultLiability + e.amount = r.vaultLiability ∧
      next.vaultLiability ≤ w'.ledger.amount (key r.terms.payment r.vault) ∧
      w'.ledger.amount (key r.terms.payment r.vault) - next.vaultLiability =
        w.ledger.amount (key r.terms.payment r.vault) - r.vaultLiability := by
  have physical := claim_vault a d i holder w w' load flow entry owner vault global separate ok
  obtain ⟨r',hr,_,f',hf,_,_,e',he,_,_,_,_,paid,t,totals,endEq⟩ :=
    (ClaimCashflow.characterization ..).1 ok
  have er := Option.some.inj (hr.symm.trans load)
  have ef : f' = f := by rw [er,flow] at hf; exact (Option.some.inj hf).symm
  have ee := Option.some.inj (he.symm.trans entry)
  subst r'
  subst f'
  subst e'
  let fresh := {f with paid := t.2.2, claimed := f.claimed + 1}
  let next := {r.setFlow i fresh with outstanding := t.1, redeemed := t.2.1}
  have paidEq := ClaimCashflow.paid_counter totals
  have release : liability fresh + e.amount = liability f := by
    change f.funded - t.2.2 + e.amount = f.funded - f.paid
    by_cases z : e.amount = 0
    · simp [paidEq,z]
    · simp only [ClaimCashflow.Paid,if_neg z] at paid
      obtain ⟨_,rem,le,_⟩ := paid
      obtain ⟨_,_,rfl⟩ := checkedSub_eq_some.mp rem
      omega
  have eq := liability_replace r.flows i fresh flow
  change next.vaultLiability + liability f = r.vaultLiability + liability fresh at eq
  refine ⟨next,?_,by omega,by omega,by omega⟩
  rw [endEq]
  change (w.fam.book.store next).load d = some next
  have eqid : next.id = d := by change r.id = d; exact stored (r := r) load
  rw [← eqid]
  exact stored_head ..

end Iroha.Isi.Finance.Bond.Vault
