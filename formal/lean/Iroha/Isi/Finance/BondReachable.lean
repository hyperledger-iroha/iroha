import Iroha.Isi.Finance.BondRegister
import Iroha.Isi.Finance.BondServicing
import Iroha.Isi.Finance.BondRetire
import Iroha.Isi.Finance.BondClaim

/-! Reachability and booked liabilities of bond servicing. A cash flow which has not
been funded has zero booked funding. A funded or closed flow can retain unpaid claims. -/
namespace Iroha.Isi.Finance.Bond

/-- The debit history of a flow fits within its committed funding. -/
def Flow.Covered (f : Flow) : Prop :=
  f.paid ≤ f.funded ∧ (f.claimable = false → f.funded = 0)

def Record.Covered (r : Record) : Prop := ∀ f ∈ r.flows, f.Covered
def BookCovered (s : State) : Prop := ∀ r ∈ s.bonds, r.Covered

/-- Membership monotonicity allows for abstract hash collisions between vault derivations. -/
def VaultsRetained (s t : State) : Prop :=
  ∀ k, (s.vaults k).isSome = true → (t.vaults k).isSome = true

theorem Record.Covered.store {s : State} {r : Record} (hs : BookCovered s) (h : r.Covered) :
    BookCovered (s.store r) := by
  intro v hv
  rcases List.mem_cons.mp hv with rfl|h'
  · exact h
  · exact hs _ (List.mem_filter.mp h').1

theorem loaded_covered {s : State} {id r} (hs : BookCovered s) (h : s.load id = some r) :
    r.Covered := hs _ (List.mem_of_find?_eq_some h)

theorem Record.Covered.mature {r : Record} (h : r.Covered) : r.mature.Covered := by
  unfold Record.mature
  split <;> exact h

theorem all_set {α : Type} (P : α → Prop) (xs : List α) (i : Nat) (v : α)
    (hx : ∀ x ∈ xs, P x) (hv : P v) : ∀ x ∈ xs.set i v, P x := by
  induction xs generalizing i with
  | nil => simp
  | cons x xs ih =>
    cases i with
    | zero => simpa using And.intro hv (fun y hy => hx y (List.mem_cons_of_mem _ hy))
    | succ i =>
      simp only [List.set_cons_succ,List.forall_mem_cons]
      exact ⟨hx _ List.mem_cons_self,ih i (fun y hy => hx y (List.mem_cons_of_mem _ hy))⟩

theorem Record.Covered.setFlow {r : Record} (h : r.Covered) (i : Nat) {f : Flow} (hf : f.Covered) :
    (r.setFlow i f).Covered := all_set _ _ _ _ h hf

theorem Register.record_covered (s d t supply) : (Register.record s d t supply).Covered := by
  unfold Register.record
  dsimp only
  intro f hf
  rcases List.mem_append.mp hf with hp|hp <;>
    obtain ⟨_,_,rfl⟩ := List.mem_map.mp hp <;> exact ⟨Nat.le_refl _,fun _ => rfl⟩

theorem Register.safety (a d t w w') (h : (Register.exec a d t).run w = .ok ((),w'))
    (hc : BookCovered w.fam) : BookCovered w'.fam ∧ VaultsRetained w.fam w'.fam := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,rfl⟩ := (Register.characterization ..).1 h
  refine ⟨Record.Covered.store hc (Register.record_covered w.fam d t (w.ledger.supply d)),?_⟩
  intro k hk
  change (if k = _ then some d else w.fam.vaults k).isSome = true
  split <;> first | rfl | exact hk

theorem ReplacePayingAgent.safety (a d b w w') (h : (ReplacePayingAgent.exec a d b).run w = .ok ((),w'))
    (hc : BookCovered w.fam) : BookCovered w'.fam ∧ w'.fam.vaults = w.fam.vaults := by
  obtain ⟨r,hr,_,_,_,_,rfl⟩ := (ReplacePayingAgent.characterization ..).1 h
  have rc := loaded_covered hc hr
  exact ⟨Record.Covered.store hc (r := ReplacePayingAgent.after r b) rc,rfl⟩

theorem DeclareDefault.safety (a d i digest w w') (h : (DeclareDefault.exec a d i digest).run w = .ok ((),w'))
    (hc : BookCovered w.fam) : BookCovered w'.fam ∧ w'.fam.vaults = w.fam.vaults := by
  obtain ⟨r,hr,_,_,f,hf,hm,_,rfl⟩ := (DeclareDefault.characterization ..).1 h
  have rc := loaded_covered hc hr
  have fc := rc _ (List.mem_of_getElem? hf)
  have em : f.claimable = false := by
    cases e : f.status <;> simp_all [DeclareDefault.canMiss,Flow.claimable]
  exact ⟨Record.Covered.store hc (rc.setFlow i (f := {f with status := .defaulted,evidence := some digest})
    ⟨fc.1,fun _ => fc.2 em⟩),rfl⟩

theorem CloseCashflow.safety (a d i w w') (h : (CloseCashflow.exec a d i).run w = .ok ((),w'))
    (hc : BookCovered w.fam) : BookCovered w'.fam ∧ w'.fam.vaults = w.fam.vaults := by
  obtain ⟨r,hr,_,f,hf,_,_,_,rfl⟩ := (CloseCashflow.characterization ..).1 h
  have rc := loaded_covered hc hr
  have fc := rc _ (List.mem_of_getElem? hf)
  exact ⟨Record.Covered.store hc ((rc.setFlow i (f := {f with status := .closed,closedAt := some w.fam.now})
    ⟨fc.1,by simp [Flow.claimable]⟩).mature),rfl⟩

theorem Call.safety (a d date w w') (h : (Call.exec a d date).run w = .ok ((),w'))
    (hc : BookCovered w.fam) : BookCovered w'.fam ∧ w'.fam.vaults = w.fam.vaults := by
  obtain ⟨r,hr,_,_,c,_,_,_,_,f,_,_,rate,_,hg,_,rfl⟩ := (Call.characterization ..).1 h
  refine ⟨Record.Covered.store hc ?_,rfl⟩
  intro x hx
  rcases List.mem_append.mp hx with he|he
  · obtain ⟨v,hv,rfl⟩ := List.mem_map.mp he
    have fc := loaded_covered hc hr v hv
    split
    next h =>
      have eq := List.all_eq_true.mp hg v hv
      have hs : v.status = .scheduled := by simpa [Nat.not_le_of_gt h] using eq
      exact ⟨fc.1,fun _ => fc.2 (by simp [Flow.claimable,hs])⟩
    next => exact fc
  · obtain rfl := List.mem_singleton.mp he
    exact ⟨Nat.le_refl _,fun _ => rfl⟩

theorem RecordCashflow.safety (a d i w w') (h : (RecordCashflow.exec a d i).run w = .ok ((),w'))
    (hc : BookCovered w.fam) : BookCovered w'.fam ∧ w'.fam.vaults = w.fam.vaults := by
  obtain ⟨r,hr,_,f,hf,cursor,hs,sp,_,result,_,rfl⟩ := (RecordCashflow.characterization ..).1 h
  have rc := loaded_covered hc hr
  have fc := rc _ (List.mem_of_getElem? hf)
  have hprior : f.claimable = false := by
    cases he : f.status <;> simp_all [Flow.claimable,RecordCashflow.starting]
  refine ⟨Record.Covered.store hc (rc.setFlow i ?_),rfl⟩
  exact ⟨fc.1,fun _ => fc.2 hprior⟩

theorem FundCashflow.book_covered (a d i src w w') (h : (FundCashflow.exec a d i src).run w = .ok ((),w'))
    (hc : BookCovered w.fam.book) : BookCovered w'.fam.book := by
  obtain ⟨r,hr,_,_,_,f,hf,hs,_,_,rfl⟩ := (FundCashflow.characterization ..).1 h
  have rc := loaded_covered hc hr
  have fc := rc _ (List.mem_of_getElem? hf)
  have zero := fc.2 (by simp [Flow.claimable,hs])
  have old := fc.1
  refine Record.Covered.store hc (rc.setFlow i (f := {f with status := .funded, funded := f.due, fundedAt := some w.fam.book.now}) ?_)
  exact ⟨by change f.paid ≤ f.due; omega,by simp [Flow.claimable]⟩

theorem RetireTreasuryUnits.after_covered (r : Record) (rc : r.Covered) (outstanding retired : Nat) :
    (RetireTreasuryUnits.after r outstanding retired).Covered := by
  simp only [RetireTreasuryUnits.after]
  split
  · apply Record.Covered.mature
    intro f hf
    obtain ⟨v,hv,rfl⟩ := List.mem_map.mp hf
    have fc := rc v hv
    split
    next he =>
      have hs : v.status = .scheduled := eq_of_beq he
      exact ⟨fc.1,fun _ => fc.2 (by simp [Flow.claimable,hs])⟩
    next => exact fc
  · exact rc

theorem RetireTreasuryUnits.book_covered (a d q w w') (h : (RetireTreasuryUnits.exec a d q).run w = .ok ((),w'))
    (hc : BookCovered w.fam.book) : BookCovered w'.fam.book := by
  obtain ⟨r,hr,_,_,_,_,_,_,_,_,_,outstanding,_,retired,_,rfl⟩ := (RetireTreasuryUnits.characterization ..).1 h
  exact Record.Covered.store hc (RetireTreasuryUnits.after_covered r (loaded_covered hc hr) outstanding retired)

theorem ClaimCashflow.paid_counter {r f e t} (h : ClaimCashflow.counters r f e = .ok t) :
    t.2.2 = f.paid + e.amount := by
  unfold ClaimCashflow.counters at h
  cases he : f.terms.kind <;> simp only [he,beq_self_eq_true,if_true,bind,Except.bind,pure,Except.pure,need,Option.elim,guardE] at h
  all_goals
    repeat first | split at h | contradiction
    cases h
    first | exact (checkedAdd_eq_some.mp (by assumption)).2 | grind [checkedAdd_eq_some]

theorem ClaimCashflow.book_covered (a d i holder w w') (h : (ClaimCashflow.exec a d i holder).run w = .ok ((),w'))
    (hc : BookCovered w.fam.book) : BookCovered w'.fam.book := by
  obtain ⟨r,hr,_,f,hf,hcbl,_,e,_,_,m,_,v,hp,tot,ht,rfl⟩ := (ClaimCashflow.characterization ..).1 h
  have rc := loaded_covered hc hr
  have fc := rc _ (List.mem_of_getElem? hf)
  have bound : f.paid + e.amount ≤ f.funded := by
    by_cases hz : e.amount = 0
    · simpa [hz] using fc.1
    · simp only [ClaimCashflow.Paid,if_neg hz] at hp
      obtain ⟨remain,hr,hle,_⟩ := hp
      obtain ⟨_,_,rfl⟩ := checkedSub_eq_some.mp hr
      omega
  have countEq := ClaimCashflow.paid_counter ht
  refine Record.Covered.store hc (rc.setFlow i (f := {f with paid := tot.2.2, claimed := f.claimed+1}) ?_)
  refine ⟨countEq ▸ bound,?_⟩
  exact fun e => False.elim (Bool.noConfusion (hcbl.symm.trans e))

abbrev BookW := World State
abbrev FullW := World Full

/-- Embed one of the six direct book updates into the same world as vault movements. -/
theorem book_lift_safety {p : Prog State Unit}
    (hp : ∀ {u v : BookW}, p.run u = .ok ((),v) → BookCovered u.fam →
      BookCovered v.fam ∧ VaultsRetained u.fam v.fam) {w w' : FullW}
    (h : (p.lift bookLens).run w = .ok ((),w')) (hc : BookCovered w.fam.book) :
    BookCovered w'.fam.book ∧ VaultsRetained w.fam.book w'.fam.book := by
  rw [Prog.run_lift] at h
  cases he : p.run ⟨w.ledger,w.authz,bookLens.get w.fam⟩ with
  | error e => rw [he] at h; cases h
  | ok v =>
    rcases v with ⟨⟨⟩,v⟩
    rw [he] at h
    cases h
    exact hp he hc

theorem retain_eq {s t : State} (e : t.vaults = s.vaults) : VaultsRetained s t :=
  fun k h => by rw [e]; exact h

theorem with_retained {s t : State} (h : BookCovered t ∧ t.vaults = s.vaults) :
    BookCovered t ∧ VaultsRetained s t := ⟨h.1,retain_eq h.2⟩

inductive Step : FullW → FullW → Prop
  | register {a d t w w'} : ((Register.exec a d t).lift bookLens).run w = .ok ((),w') → Step w w'
  | record {a d i w w'} : ((RecordCashflow.exec a d i).lift bookLens).run w = .ok ((),w') → Step w w'
  | fund {a d i src w w'} : (FundCashflow.exec a d i src).run w = .ok ((),w') → Step w w'
  | claim {a d i holder w w'} : (ClaimCashflow.exec a d i holder).run w = .ok ((),w') → Step w w'
  | close {a d i w w'} : ((CloseCashflow.exec a d i).lift bookLens).run w = .ok ((),w') → Step w w'
  | call {a d atMs w w'} : ((Call.exec a d atMs).lift bookLens).run w = .ok ((),w') → Step w w'
  | declareDefault {a d i digest w w'} :
    ((DeclareDefault.exec a d i digest).lift bookLens).run w = .ok ((),w') → Step w w'
  | replaceAgent {a d agent w w'} :
    ((ReplacePayingAgent.exec a d agent).lift bookLens).run w = .ok ((),w') → Step w w'
  | retire {a d q w w'} : (RetireTreasuryUnits.exec a d q).run w = .ok ((),w') → Step w w'

theorem Step.safety {w w'} (hs : Step w w') (hc : BookCovered w.fam.book) :
    BookCovered w'.fam.book ∧ VaultsRetained w.fam.book w'.fam.book := by
  cases hs with
  | register h => exact book_lift_safety (fun h hc => Register.safety _ _ _ _ _ h hc) h hc
  | record h => exact book_lift_safety (fun h hc => with_retained (RecordCashflow.safety _ _ _ _ _ h hc)) h hc
  | close h => exact book_lift_safety (fun h hc => with_retained (CloseCashflow.safety _ _ _ _ _ h hc)) h hc
  | call h => exact book_lift_safety (fun h hc => with_retained (Call.safety _ _ _ _ _ h hc)) h hc
  | declareDefault h => exact book_lift_safety (fun h hc => with_retained (DeclareDefault.safety _ _ _ _ _ _ h hc)) h hc
  | replaceAgent h => exact book_lift_safety (fun h hc => with_retained (ReplacePayingAgent.safety _ _ _ _ _ h hc)) h hc
  | fund h => exact ⟨FundCashflow.book_covered _ _ _ _ _ _ h hc,retain_eq (FundCashflow.vaults_eq _ _ _ _ _ _ h)⟩
  | claim h => exact ⟨ClaimCashflow.book_covered _ _ _ _ _ _ h hc,retain_eq (ClaimCashflow.vaults_eq _ _ _ _ _ _ h)⟩
  | retire h => exact ⟨RetireTreasuryUnits.book_covered _ _ _ _ _ h hc,
      retain_eq (RetireTreasuryUnits.vaults_eq _ _ _ _ _ h)⟩

inductive Reachable (start : FullW) : FullW → Prop
  | refl : Reachable start start
  | next : Reachable start w → Step w w' → Reachable start w'

theorem reachable_safety {initial w : FullW} (h₀ : BookCovered initial.fam.book) (hs : Reachable initial w) :
    BookCovered w.fam.book ∧ VaultsRetained initial.fam.book w.fam.book := by
  induction hs with
  | refl => exact ⟨h₀,fun _ h => h⟩
  | next _ step ih =>
    have ⟨hc,ht⟩ := step.safety ih.1
    exact ⟨hc,fun k h => ht k (ih.2 k h)⟩


/-- Once the numeric plan has settled its maintenance receipts and reached the principal
write, funding increases physical vault balance and booked liability by precisely the same
amount. The plan's source and vault must be distinct. -/
theorem funding_principal_vault_cover {p : Iroha.Isi.Asset.Numeric.Plan} {w w' : Iroha.Isi.Asset.Numeric.W}
    (h : (Iroha.Isi.Asset.Numeric.principal p).run w = .ok ((),w'))
    (distinct : p.source ≠ p.destination) (dueBefore : Nat) (backed : dueBefore ≤ w.ledger.amount p.destination) :
    w'.ledger.amount p.destination = w.ledger.amount p.destination + p.amount ∧
      dueBefore + p.amount ≤ w'.ledger.amount p.destination ∧
      w'.ledger.amount p.destination - (dueBefore + p.amount) = w.ledger.amount p.destination - dueBefore := by
  have result := (Iroha.Isi.Asset.Numeric.principal_conservation h).2 p.destination
  simp [distinct,Ne.symm distinct] at result
  exact ⟨result,by omega,by omega⟩

/-- At a claim's principal write the same source-vault margin is preserved by subtracting
the payment from both its covered liability and its physical balance. -/
theorem payment_principal_vault_cover {p : Iroha.Isi.Asset.Numeric.Plan} {w w' : Iroha.Isi.Asset.Numeric.W}
    (h : (Iroha.Isi.Asset.Numeric.principal p).run w = .ok ((),w'))
    (distinct : p.source ≠ p.destination) (dueBefore : Nat) (bounded : p.amount ≤ dueBefore)
    (backed : dueBefore ≤ w.ledger.amount p.source) :
    w'.ledger.amount p.source + p.amount = w.ledger.amount p.source ∧
      dueBefore - p.amount ≤ w'.ledger.amount p.source ∧
      w'.ledger.amount p.source - (dueBefore - p.amount) = w.ledger.amount p.source - dueBefore := by
  have result := (Iroha.Isi.Asset.Numeric.principal_conservation h).2 p.source
  simp [distinct] at result
  exact ⟨by omega,by omega,by omega⟩

private theorem accepted_check {b : Bool} {e u} (h : Iroha.Isi.Asset.check b e = .ok u) : b = true := by
  cases b <;> simp_all [Iroha.Isi.Asset.check]

theorem routed_distinct {s purpose src dst q w x y}
    (h : assetKeys s purpose src dst q w = .ok (x,y)) : x ≠ y := by
  unfold assetKeys at h
  cases hp : purpose <;> simp only [hp,beq_self_eq_true,if_true,bind,Except.bind,pure,Except.pure] at h
  all_goals
    repeat' first | contradiction | split at h
    cases h
    intro he
    have h₁ : (s.vaults _).isNone = true := accepted_check (by assumption)
    have h₂ : vaultAsset s _ = true := accepted_check (by assumption)
    unfold vaultAsset at h₂
    simp only [Option.isNone_iff_eq_none] at h₁
    first | rw [he,h₁] at h₂ | rw [← he,h₁] at h₂
    cases h₂

/-- The physical principal statement applies to the plan actually chosen by the bond path,
after its routed keys were selected and all pre-principal maintenance was settled. -/
theorem movement_principal {book codec purpose a d i src dst q funded paid w w'}
    (h : MovementResult book codec purpose a d i src dst q funded paid w w') :
    ∃ (p : Iroha.Isi.Asset.Numeric.Plan) (routed before after : Iroha.Isi.Asset.Numeric.W),
      assetKeys book purpose src dst q routed = .ok (p.source,p.destination) ∧ p.amount = q ∧
      (Iroha.Isi.Asset.Numeric.principal p).run before = .ok ((),after) := by
  obtain ⟨_,p,prepared,_,_,hp,_,_,wrapped⟩ := h
  obtain ⟨_,_,_,_,_,_,app,_⟩ := wrapped
  unfold applyLeg at app
  obtain ⟨_,_,_,app⟩ := bind_ok_iff.mp app
  obtain ⟨_,_,_,app⟩ := bind_ok_iff.mp app
  obtain ⟨_,before,_,app⟩ := bind_ok_iff.mp app
  obtain ⟨_,after,principal,_⟩ := bind_ok_iff.mp app
  unfold prepareLeg at hp
  obtain ⟨_,_,_,hp₁⟩ := bind_ok_iff.mp hp
  obtain ⟨_,routed,_,hp₂⟩ := bind_ok_iff.mp hp₁
  obtain ⟨⟨k,l⟩,_,keysRun,hp₃⟩ := bind_ok_iff.mp hp₂
  have keysResult := (Iroha.Isi.Asset.Numeric.read_ok.mp keysRun).1
  obtain ⟨_,_,_,hp₄⟩ := bind_ok_iff.mp hp₃
  obtain ⟨_,_,_,hp₅⟩ := bind_ok_iff.mp hp₄
  obtain ⟨plan,_⟩ := Iroha.Isi.Asset.Numeric.read_ok.mp hp₅
  simp only [bind,Except.bind,pure,Except.pure] at plan
  repeat' first | contradiction | split at plan
  all_goals cases plan; exact ⟨_,routed,before,after,keysResult,rfl,principal⟩

/-- Every nonzero successful funding reaches a distinct, routed destination-vault principal
write. At that write all previously covered allocations remain covered after booking this flow. -/
theorem FundCashflow.principal_coverage (a d i src w w')
    (h : (FundCashflow.exec a d i src).run w = .ok ((),w')) :
    ∃ r f, w.fam.book.load d = some r ∧ r.flows[i]? = some f ∧
      (f.due = 0 ∨ ∃ (p : Iroha.Isi.Asset.Numeric.Plan) (routed before after : Iroha.Isi.Asset.Numeric.W),
        assetKeys w.fam.book .funding src (key r.terms.payment r.vault) f.due routed = .ok (p.source,p.destination) ∧
        (Iroha.Isi.Asset.Numeric.principal p).run before = .ok ((),after) ∧
        after.ledger.amount p.destination = before.ledger.amount p.destination + f.due ∧
        ∀ existing, existing ≤ before.ledger.amount p.destination →
          existing + f.due ≤ after.ledger.amount p.destination) := by
  obtain ⟨r,hr,_,_,_,f,hf,_,v,legs,_⟩ := (FundCashflow.characterization ..).1 h
  refine ⟨r,f,hr,hf,?_⟩
  by_cases zero : f.due = 0
  · exact Or.inl zero
  · simp only [FundCashflow.LegResult,if_neg zero] at legs
    obtain ⟨p,routed,before,after,keys,eq,principal⟩ := movement_principal legs.2
    have dst := routed_distinct keys
    have result := funding_principal_vault_cover principal dst 0 (Nat.zero_le _)
    exact Or.inr ⟨p,routed,before,after,keys,principal,eq ▸ result.1,
      fun existing prev => eq ▸ (funding_principal_vault_cover principal dst existing prev).2.1⟩

/-- A nonzero successful claim debits its own flow's remaining allocation. The physical
principal write consumes that same amount from the distinct, routed source vault. Its margin
over remaining liabilities is preserved when principal executes. -/
theorem ClaimCashflow.principal_coverage (a d i holder w w')
    (h : (ClaimCashflow.exec a d i holder).run w = .ok ((),w')) :
    ∃ r f e, w.fam.book.load d = some r ∧ r.flows[i]? = some f ∧
      w.fam.book.entitlements d i holder = some e ∧
      (e.amount = 0 ∨ e.amount + f.paid ≤ f.funded ∧
        ∃ (p : Iroha.Isi.Asset.Numeric.Plan) (routed before after : Iroha.Isi.Asset.Numeric.W),
          assetKeys w.fam.book .payment (key r.terms.payment r.vault) (key r.terms.payment holder) e.amount routed =
            .ok (p.source,p.destination) ∧
          (Iroha.Isi.Asset.Numeric.principal p).run before = .ok ((),after) ∧
          ∀ existing, e.amount ≤ existing → existing ≤ before.ledger.amount p.source →
            after.ledger.amount p.source + e.amount = before.ledger.amount p.source ∧
            existing - e.amount ≤ after.ledger.amount p.source) := by
  obtain ⟨r,hr,_,f,hf,_,_,e,he,_,m,_,v,hp,_⟩ := (ClaimCashflow.characterization ..).1 h
  refine ⟨r,f,e,hr,hf,he,?_⟩
  by_cases zero : e.amount = 0
  · exact Or.inl zero
  · simp only [ClaimCashflow.Paid,if_neg zero] at hp
    obtain ⟨remaining,hs,bound,hm⟩ := hp
    obtain ⟨_,_,rfl⟩ := checkedSub_eq_some.mp hs
    obtain ⟨p,routed,before,after,keys,eq,principal⟩ := movement_principal hm
    refine Or.inr ⟨by omega,p,routed,before,after,keys,principal,?_⟩
    intro existing he hc
    have res := payment_principal_vault_cover principal (routed_distinct keys) existing (eq ▸ he) hc
    exact eq ▸ ⟨res.1,res.2.1⟩

/-- Amount still owed out of the funding booked to this bond's vault across every cash flow.
Closed flows continue to contribute until their holders are paid. -/
def Record.vaultLiability (r : Record) : Nat :=
  (r.flows.map (fun f => f.funded-f.paid)).sum

theorem balanced_flows (fs : List Flow) (h : ∀ f ∈ fs, f.Covered) :
    (fs.map (fun f => f.funded-f.paid)).sum + (fs.map Flow.paid).sum =
      (fs.map Flow.funded).sum := by
  induction fs with
  | nil => rfl
  | cons f fs ih =>
    have bound := (h f List.mem_cons_self).1
    have rest := ih (fun x hx => h x (List.mem_cons_of_mem _ hx))
    simp only [List.map_cons,List.sum_cons]
    omega

/-- Closing, default handling and retirement preserve the booked funding mass. Reachability
covers all nine variants, including the zero-payment and redemption branches. -/
theorem reachable_vault_liability {initial w : FullW} (h₀ : BookCovered initial.fam.book)
    (hs : Reachable initial w) {d r} (hr : w.fam.book.load d = some r) :
    r.vaultLiability + (r.flows.map Flow.paid).sum = (r.flows.map Flow.funded).sum :=
  balanced_flows r.flows (loaded_covered (reachable_safety h₀ hs).1 hr)

end Iroha.Isi.Finance.Bond
