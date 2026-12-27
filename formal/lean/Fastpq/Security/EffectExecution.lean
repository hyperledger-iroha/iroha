import Fastpq.Security.QuantityWords
import Fastpq.SmtFixedRows

/-! Check both legs before constructing a ledger transition. A key is
represented by its allocated path. The digest function takes the key and
the full normalized quantity, preserving the scale even for zero. -/

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn check_effect_arithmetic(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn pair(&self, index: usize)
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn normalized_values(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn build_rows(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn chronology(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn leaf(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/quantity.rs::pub(super) fn quantity_value_frame(

namespace Fastpq.Security.EffectExecution
open QuantityWords SmtFixedRows

structure Row where
  path : UInt32
  before : Units
  afterValue : Units

structure Entry where
  asset : Nat
  kind : Effects.Kind
  amount : Units
  first : Row
  second : Row

def Row.port (r : Row) : Effects.Port := ⟨units r.before,units r.afterValue⟩

def view (e : Entry) : Effects.Effect :=
  ⟨e.asset,e.kind,units e.amount,e.first.port,e.second.port⟩

def update (hash : UInt32 → Units → Digest) (r : Row) : Update :=
  ⟨hash r.path r.before,hash r.path r.afterValue,r.path⟩

def pair (hash : UInt32 → Units → Digest) (e : Entry) (i : Fin 2) : Update :=
  update hash (if i.val = 0 then e.first else e.second)

def step (op : Digit → Digit → Bool → Digit × Bool) (r : Row) (q : Units) : Bool :=
  decide (r.before.scale = q.scale) && decide (r.afterValue.scale = q.scale) &&
    decide (run op r.before.limbs q.limbs false = some r.afterValue.limbs)

theorem step_exact (op) (r : Row) (q : Units) :
    step op r q = true ↔ matchesStep op r.before q r.afterValue := by
  simp only [step,matchesStep,Bool.and_eq_true,decide_eq_true_eq]
  constructor
  · exact fun ⟨⟨a,b⟩,c⟩ => ⟨a,a.trans b.symm,c⟩
  · exact fun ⟨a,b,c⟩ => ⟨⟨a,b.symm.trans a⟩,c⟩

def both (op : Digit → Digit → Bool → Digit × Bool) (e : Entry) : Bool :=
  step op e.first e.amount && step op e.second e.amount &&
  ordered e.first.before.limbs e.second.before.limbs &&
  ordered e.first.afterValue.limbs e.second.afterValue.limbs

/-- Arithmetic projection after typed keys, asset census, normalization
and canonical magnitude checks. A retirement has fixed presence ports. -/
def check (e : Entry) : Bool :=
  match e.kind with
  | .transfer => step minus e.first e.amount && step plus e.second e.amount
  | .mint => decide (0 < units e.amount) && both plus e
  | .burn => both minus e
  | .retire => decide (units e.first.before = 0 ∧ e.first.afterValue = e.first.before ∧
        units e.second.before = 1 ∧ units e.second.afterValue = 0 ∧
        e.second.before.scale = 0 ∧ e.second.afterValue.scale = 0)

theorem valid (e : Entry) (ok : check e = true) : Effects.Valid (view e) := by
  have ba := comparison e.first.before.limbs e.second.before.limbs
    (e.first.before.width.trans e.second.before.width.symm)
  have bb := comparison e.first.afterValue.limbs e.second.afterValue.limbs
    (e.first.afterValue.width.trans e.second.afterValue.width.symm)
  cases hk : e.kind <;>
    simp only [check,hk,both,Bool.and_eq_true,step_exact,decide_eq_true_eq,ba,bb] at ok <;>
    simp only [view,Effects.Valid,hk,Row.port]
  · exact ⟨debit ok.1,credit ok.2⟩
  · exact ⟨ok.1,credit ok.2.1.1.1,credit ok.2.1.1.2,ok.2.1.2,ok.2.2⟩
  · exact ⟨debit ok.1.1.1,debit ok.1.1.2,ok.1.2,ok.2⟩
  · exact ⟨ok.1,by rw [ok.2.1]; exact ok.1,ok.2.2.1,ok.2.2.2.1⟩

abbrev State := UInt32 → Units

def put (s : State) (r : Row) : State :=
  fun k => if k = r.path then r.afterValue else s k

/-- Check the second leg against the state *after* applying the first,
including when both ports denote the same account. -/
def applyEntry (s : State) (e : Entry) : Option State :=
  if check e = true ∧ s e.first.path = e.first.before ∧
      put s e.first e.second.path = e.second.before then
    some (put (put s e.first) e.second)
  else none

theorem applied {s t : State} {e : Entry} (h : applyEntry s e = some t) :
    Effects.Valid (view e) ∧ s e.first.path = e.first.before ∧
    put s e.first e.second.path = e.second.before ∧ t = put (put s e.first) e.second := by
  unfold applyEntry at h
  split at h
  next good => exact ⟨valid _ good.1,good.2.1,good.2.2,(Option.some.inj h).symm⟩
  next => contradiction

def execute (s : State) (es : List Entry) := es.foldlM applyEntry s

theorem conserved (asset : Nat) {s t : State} {es : List Entry}
    (ok : execute s es = some t) :
    Effects.sumFor asset Effects.balanceChange (es.map view) =
      Effects.sumFor asset Effects.supplyChange (es.map view) := by
  apply Effects.batch_conserves
  induction es generalizing s with
  | nil => simp
  | cons e es ih =>
    simp only [execute,List.foldlM_cons,bind,Option.bind_eq_some_iff] at ok
    obtain ⟨m,h,tail⟩ := ok
    intro x hx
    rcases List.mem_cons.mp hx with rfl|rest
    · exact (applied h).1
    · exact ih tail x rest

theorem self_transfer {s t : State} {e : Entry} (ok : applyEntry s e = some t)
    (tag : e.kind = .transfer) (same : e.second.path = e.first.path) :
    ∀ k, units (t k) = units (s k) := by
  obtain ⟨v,a,b,rfl⟩ := applied ok
  simp only [Effects.Valid,view,tag,Row.port] at v
  rw [same] at b
  simp [put] at b
  intro k
  by_cases key : k = e.first.path
  · simp [put,same,key,a,v.2,← b,v.1]
  · simp only [put,same,if_neg key]

end Fastpq.Security.EffectExecution
