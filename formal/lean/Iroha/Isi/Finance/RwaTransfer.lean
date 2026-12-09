import Iroha.Isi.Finance.RwaSplit
import Iroha.Isi.Asset.NumericFee

/-! Both transfer entry points specialize the shared Asset model of receiving-account admission,
including its concrete admission-fee transfer/burn. The RWA and Asset call-hash views denote
the same transaction entrypoint. The fee program can touch the Asset tables and the ledger,
and cannot alter an RWA lot. All authorization on the lot uses the roles after admission. -/
namespace Iroha.Isi.Finance.Rwa

structure State where
  lots : Tables
  assets : Iroha.Isi.Asset.Numeric.State

abbrev W := World State

def lotsLens : Lens State Tables where
  get := State.lots
  put s t := {s with lots := t}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def assetsLens : Lens State Iroha.Isi.Asset.Numeric.State where
  get := State.assets
  put s t := {s with assets := t}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def project (L : Lens Γ σ) (w : World Γ) : World σ := ⟨w.ledger,w.authz,L.get w.fam⟩
def replace (L : Lens Γ σ) (w : World Γ) (m : World σ) : World Γ :=
  ⟨m.ledger,m.authz,L.put w.fam m.fam⟩

theorem lift_ok (L : Lens Γ σ) {p : Prog σ Unit} {w w' : World Γ} {u : Unit} :
    (p.lift L).run w = .ok (u,w') ↔
      ∃ v, p.run (project L w) = .ok ((),v) ∧ w' = replace L w v := by
  cases u
  rw [Prog.run_lift]
  cases h : p.run (project L w) with
  | error e => simp [project] at h; simp [h]
  | ok v =>
    rcases v with ⟨⟨⟩,v⟩
    simp [project] at h
    simp only [h,Except.ok.injEq,Prod.mk.injEq,true_and,exists_eq_left',
      replace]
    exact eq_comm

namespace Motion
open Iroha.Isi.Asset

def before (w : W) (m : Split.Mode) (x : Split.Args) : Bool :=
  match m with | .ordinary src => w.ledger.account src | .forced => 0 < x.quantity.val

def beforeError : Split.Mode → Err | .ordinary _ => .notFound | .forced => .policy

def exec (m : Split.Mode) (a : AccountId) (x : Split.Args) : Prog State Unit := do
  let w ← view
  require (before w m x) (beforeError m)
  (Numeric.admit a x.dest none).lift assetsLens
  (Split.exec m a x).lift lotsLens

def AdmissionSuccess (a d : AccountId) (w v : Numeric.W) : Prop :=
  if w.ledger.account d then v = w else
    ∃ p f, Admission.prepare w.fam.admission w.authz d none = .ok p ∧
      Admission.feeResult (Numeric.charge a d) p.fee w f ∧
      Admission.grantCheck f.fam.admission f.authz d p.role = .ok () ∧
      v = Admission.successor Numeric.admissionLens f d p.role

theorem admission_ok (a d : AccountId) (w v : Numeric.W) :
    (Numeric.admit a d none).run w = .ok ((),v) ↔ AdmissionSuccess a d w v :=
  Admission.exec_ok_iff .. 

def Success (m : Split.Mode) (a : AccountId) (x : Split.Args) (w w' : W) : Prop :=
  before w m x = true ∧ ∃ n, AdmissionSuccess a x.dest (project assetsLens w) n ∧
    ∃ t, Split.Success m a x (project lotsLens (replace assetsLens w n)) t ∧
      w' = replace lotsLens (replace assetsLens w n) t

theorem ok (m a x) (w w' : W) : (exec m a x).run w = .ok ((),w') ↔ Success m a x w w' := by
  isi_ok [exec,Success,lift_ok,admission_ok,Split.ok]
  grind

theorem effect (m a x) : (exec m a x).Within Admission.effectClass := by
  unfold exec
  refine Prog.Within.bind Prog.Within.view fun w => Prog.Within.bind (Prog.Within.require _ _) fun _ =>
    Prog.Within.bind ((Numeric.admit_within Admission.effectClass rfl rfl rfl rfl rfl a x.dest none).lift _) fun _ => ?_
  apply Prog.Within.lift
  exact (Split.effect m a x).mono (fun _ => rfl) (by simp [Effects.tables])
    (by intro e h; cases e <;> simp [Effects.tables,Effects.allows] at h)

theorem authority {m a x w w'} (h : (exec m a x).run w = .ok ((),w')) :
    ∃ n r, AdmissionSuccess a x.dest (project assetsLens w) n ∧ w.fam.lots.rows x.id = some r ∧
      Split.Authority m a n.authz r := by
  obtain ⟨_,n,hn,t,ht,_⟩ := (ok ..).1 h
  obtain ⟨r,hr,ha⟩ := Split.authority ((Split.ok ..).2 ht)
  exact ⟨n,r,hn,hr,ha⟩

theorem conservation {m a x w w'} (h : (exec m a x).run w = .ok ((),w')) :
    Split.Accounting w.fam.lots w'.fam.lots m x := by
  obtain ⟨_,n,_,t,ht,rfl⟩ := (ok ..).1 h
  exact Split.conservation ((Split.ok ..).2 ht)

theorem covered {m a x w w'} (h : (exec m a x).run w = .ok ((),w')) :
    HeldCovered w.fam.lots → HeldCovered w'.fam.lots := by
  obtain ⟨_,n,_,t,ht,rfl⟩ := (ok ..).1 h
  exact Split.covered ((Split.ok ..).2 ht)

/-- Any change in numeric supply is exactly the burned amount (the admission fee may burn).
The lot's nominal quantity is outside the numeric asset ledger. -/
theorem supply {m a x w w'} (h : (exec m a x).run w = .ok ((),w')) (d : AssetDefId) :
    w'.ledger.supply d + burnedBy d ((exec m a x).trace w) = w.ledger.supply d := by
  let p := exec m a x
  have he := (effect m a x).trace_allows w
  have zero : ∀ e ∈ p.trace w, e.minted d = 0 := by
    intro e hm
    have ha := he e hm
    cases e <;> simp_all [LedgerEvent.minted,Effects.allows,Admission.effectClass]
  have nr : ∀ e ∈ p.trace w, e.retires d = false := by
    intro e hm
    have ha := he e hm
    cases e <;> simp_all [LedgerEvent.retires,Effects.allows,Admission.effectClass]
  have supply := run_supply h d nr
  have list_zero (es : List LedgerEvent) (hz : ∀ e ∈ es, e.minted d = 0) : mintedBy d es = 0 := by
    induction es with
    | nil => rfl
    | cons e es ih =>
      simp only [mintedBy,List.map_cons,List.sum_cons,hz e List.mem_cons_self,Nat.zero_add]
      exact ih (fun e hm => hz e (List.mem_cons_of_mem _ hm))
  have hm : mintedBy d ((exec m a x).trace w) = 0 := list_zero _ zero
  simpa only [hm,Nat.add_zero] using supply

end Motion
end Iroha.Isi.Finance.Rwa
