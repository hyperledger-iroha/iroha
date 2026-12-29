import FastpqCaptureLedger

/-! Relate physical quantity ports to FASTPQ's two logical writes.
Balance presence is retained in World. An erased definition must have
no balance rows, including persisted zeroes. This is the semantic content
required of Core's reverse-index emptiness check. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn quantity_kind_arithmetic_matches(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn quantity_kind_matches_live_lifecycle(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn quantity_retirement_indexes_empty(
namespace Fastpq.Security.CaptureEffects
open CaptureLedger (World Writes visit plan amount)
open FundedKey (Asset Port)
open FundedTape (Op Tape Values)
set_option maxHeartbeats 1300000
set_option maxRecDepth 8192

def value (w : World) : Port → Nat
  | .balance i k => if w.token k.definition = some i then amount w k else 0
  | .supply a => if w.token a.definition = some a.token then w.supply a.definition else 0
  | .lifecycle a => if w.token a.definition = some a.token then 10^28 else 0

def first (w : World) (op : Op) :=
  CaptureLedger.set (value w) op.ports.1 op.values.after₀.raw

def Logical (w : World) (op : Op) (v : World) :=
  value w op.ports.1 = op.values.before₀.raw ∧
  first w op op.ports.2 = op.values.before₁.raw ∧
  value v = CaptureLedger.set (first w op) op.ports.2 op.values.after₁.raw

def Empty (w : World) (d : TransferWire.Definition) :=
  ∀ k : GrantLookup.Key, k.definition = d → w.balances k = none

def Live (w : World) (op : Op) :=
  w.token op.ports.1.asset.definition = some op.ports.1.asset.token ∧
  op.ports.1.asset = op.ports.2.asset ∧
  (op.ports.1 = op.ports.2 → op.values.after₀.raw = op.values.before₁.raw) ∧
  ∀ a, op = .retire a → Empty w a.definition

variable {w u v : World} {xs : List CaptureLedger.Row}

private theorem debit {i} {k : GrantLookup.Key} {a b} (live : w.token k.definition = some i)
    (ok : Writes w (⟨.balance k,a,b⟩::xs) v) :
    value w (.balance i k) = a ∧ ∃ m, value m = CaptureLedger.set (value w) (.balance i k) b ∧
      m.token = w.token ∧ Writes m xs v := by
  obtain ⟨m,start,stop,other,tot,tok,tail⟩ := CaptureLedger.balance ok
  refine ⟨by simp [value,live,start],m,?_,tok,tail⟩
  funext p
  cases p with
  | supply | lifecycle => simp [CaptureLedger.set,value,tok,tot]
  | balance j l =>
    by_cases same : l = k
    · subst l
      by_cases eq : j = i
      · subst j; simp [CaptureLedger.set,value,live,tok,stop]
      · simp [CaptureLedger.set,value,live,tok,eq,Ne.symm eq]
    · simp [CaptureLedger.set,value,tok,same,amount,other l same]

private theorem total {i k a b} (live : w.token k = some i)
    (ok : Writes w [⟨.supply k,a,b⟩] v) :
    value w (.supply ⟨k,i⟩) = a ∧ value v = CaptureLedger.set (value w) (.supply ⟨k,i⟩) b := by
  obtain ⟨m,start,stop,other,bal,tok,tail⟩ := CaptureLedger.supply ok
  cases tail
  refine ⟨by simp [value,live,start],?_⟩
  funext p
  cases p with
  | balance | lifecycle => simp [CaptureLedger.set,value,tok,bal,amount]
  | supply asset =>
    obtain ⟨l,j⟩ := asset
    by_cases same : l = k
    · subst l
      by_cases eq : j = i
      · subst j; simp [CaptureLedger.set,value,live,tok,stop]
      · simp [CaptureLedger.set,value,live,tok,eq,Ne.symm eq]
    · simp [CaptureLedger.set,value,tok,same,other l same]

/-- One physical self-assignment covers the endpoints. The original
arithmetic check supplies equality of the two intermediate quantities. -/
theorem transfer {i l j r q} (live : Live w (.transfer i l j r q))
    (ok : Writes w (visit (.transfer i l j r q)) v) :
    Logical w (.transfer i l j r q) v := by
  simp only [Live,Op.ports,Port.asset,Asset.mk.injEq,Port.balance.injEq,Op.values] at live
  obtain ⟨alive,⟨defs,rfl⟩,inter,_⟩ := live
  simp only [Logical,first,Op.ports,Op.values]
  by_cases same : l = r
  · subst r
    simp only [visit,and_self,↓reduceIte] at ok
    obtain ⟨x,m,final,_,done⟩ := debit alive ok
    cases done
    refine ⟨x,by simp [CaptureLedger.set,inter],?_⟩
    rw [final]
    funext p
    by_cases eq : p = Port.balance i l <;> simp [CaptureLedger.set,eq]
  · simp only [visit,same,and_false,↓reduceIte] at ok
    obtain ⟨x,m,mid,tok,tail⟩ := debit alive ok
    have next : m.token r.definition = some i := by rw [tok,← defs,alive]
    obtain ⟨y,z,final,_,done⟩ := debit next tail
    cases done
    exact ⟨x,mid ▸ y,by rw [final,mid]⟩

private theorem issue {i} {k : GrantLookup.Key} {q : Values} (live : w.token k.definition = some i)
    (ok : Writes w [⟨.balance k,q.before₀.raw,q.after₀.raw⟩,
      ⟨.supply k.definition,q.before₁.raw,q.after₁.raw⟩] v) :
    value w (.balance i k) = q.before₀.raw ∧
    CaptureLedger.set (value w) (.balance i k) q.after₀.raw (.supply ⟨k.definition,i⟩) = q.before₁.raw ∧
    value v = CaptureLedger.set (CaptureLedger.set (value w) (.balance i k) q.after₀.raw) (.supply ⟨k.definition,i⟩)
      q.after₁.raw := by
  obtain ⟨x,m,mid,tok,tail⟩ := debit live ok
  have next : m.token k.definition = some i := by rw [tok,live]
  obtain ⟨y,final⟩ := total next tail
  rw [mid] at y final
  exact ⟨x,y,final⟩

theorem erase {a : Asset} (empty : Empty w a.definition)
    (ok : Writes w (visit (.retire a)) v) : Logical w (.retire a) v := by
  obtain ⟨live,zero,rfl⟩ := CaptureLedger.retired ok
  have quantity : (Op.retire a).values.before₀.raw = 0 := by simp [Op.values,FundedTape.Quantity.raw,FundedUnits.factor]
  have old : (Op.retire a).values.before₁.raw = 10^28 := by simp [Op.values,FundedTape.Quantity.raw,FundedUnits.factor]
  have gone : (Op.retire a).values.after₀.raw = 0 := by simp [Op.values,FundedTape.Quantity.raw,FundedUnits.factor]
  have erased : (Op.retire a).values.after₁.raw = 0 := by simp [Op.values,FundedTape.Quantity.raw,FundedUnits.factor]
  simp only [Logical,first,Op.ports,quantity,old,gone,erased]
  refine ⟨by simp [value,zero],by simp [CaptureLedger.set,value,live],?_⟩
  funext p
  cases p with
  | balance i k =>
    by_cases eq : k.definition = a.definition
    · simp [value,CaptureLedger.set,eq,amount,empty k eq]
    · simp [value,CaptureLedger.set,eq,amount]
  | supply b =>
    by_cases eq : b.definition = a.definition
    · by_cases same : b = a <;> simp [value,CaptureLedger.set,same,eq,zero]
    · have ne : b ≠ a := fun h => eq (congrArg Asset.definition h)
      simp [value,CaptureLedger.set,eq,ne]
  | lifecycle b =>
    by_cases eq : b.definition = a.definition
    · by_cases same : b = a
      · subst b; simp [value,CaptureLedger.set]
      · have other : a.token ≠ b.token := by
          intro h
          cases a; cases b; simp_all
        simp [value,CaptureLedger.set,eq,same,live,other]
    · have ne : b ≠ a := fun h => eq (congrArg Asset.definition h)
      simp [value,CaptureLedger.set,eq,ne]

theorem actual {op} (live : Live w op) (ok : Writes w (visit op) v) :
    Logical w op v := by
  cases op with
  | transfer => exact transfer live ok
  | mint i k q | burn i k q => exact issue (q := q) (i := i) (k := k) live.1 ok
  | retire a => exact erase (live.2.2.2 a rfl) ok

end Fastpq.Security.CaptureEffects
