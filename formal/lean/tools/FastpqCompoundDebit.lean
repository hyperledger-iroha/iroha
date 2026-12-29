import FastpqPaymentChildren

/-! Aggregate costs for the compound readers of a compact payment.
A synchronous trace uses a fixed owner set. Each debit walks those
owners in its own order. These results concern returned
counters and preserve committed writes on refusal. They do not prescribe
the sequence of attempts made inside any particular child. -/

-- Rust: crates/norito/src/core.rs::fn charge_atomic_budget(
-- Rust: crates/norito/src/core.rs::fn enforce_decode_sequence_length(
-- Rust: crates/norito/src/core.rs::fn reserve_allocation_in(
namespace Fastpq.Security.CompoundDebit
open Fastpq.Security.Runtime (Store Address Cell Meter)
open NoritoScope.Order (Counter)
open PaymentChildren (Compound Budget child)
open FieldDebit (Tls)
open NoritoProof (Bytes)
set_option maxHeartbeats 500000

structure Cost where
  elements : Nat
  bytes : Nat
  deriving DecidableEq, Repr

abbrev Debit := Counter × Nat

def cost : Debit → Cost
  | (.elements,n) => ⟨n,0⟩
  | (.bytes,n) => ⟨0,n⟩

def add (a b : Cost) : Cost := ⟨a.elements + b.elements,a.bytes + b.bytes⟩

def total : List Debit → Cost
  | [] => ⟨0,0⟩
  | d::ds => add (cost d) (total ds)

def run : List Debit → Store → List Address → Bool × Store
  | [],st,_ => (true,st)
  | d::ds,st,ids =>
    let first := Runtime.reserve d.1 d.2 st ids
    if first.1 then run ds first.2 ids else first

def aggregate (c : Cost) (st : Store) (ids : List Address) : Bool × Store :=
  run [(.elements,c.elements),(.bytes,c.bytes)] st ids

def Fits (c : Cost) (st : Store) (ids : List Address) : Prop :=
  ∀ i ∈ ids, c.elements ≤ (st i).elements.free ∧ c.bytes ≤ (st i).bytes.free

private structure Change (c : Cost) (x y : Cell) : Prop where
  seq : y.sequence = x.sequence
  field : y.field = x.field
  depth : y.depth = x.depth
  el : y.elements.limit = x.elements.limit
  bl : y.bytes.limit = x.bytes.limit
  eu : y.elements.used.toNat = x.elements.used.toNat + c.elements
  bu : y.bytes.used.toNat = x.bytes.used.toNat + c.bytes

private theorem changed {m a : Meter} {n : Nat} (h : Runtime.charge m n = some a) :
    a.limit = m.limit ∧ a.used.toNat = m.used.toNat + n := by
  have eq := Runtime.charge_exact m n
  rw [h,Option.map_some,NoritoScope.atomic_exact _ _ _ m.limit.toNat_lt] at eq
  split at eq
  · have use := Option.some.inj eq
    have free := Runtime.paid h
    have valid := UInt64.le_iff_toNat_le.mp a.valid
    unfold Runtime.Meter.free at free
    exact ⟨UInt64.toNat_inj.mp (by omega),use⟩
  · contradiction

private theorem single {d : Debit} {x : Cell} {a : Meter}
    (h : Runtime.charge (Runtime.account d.1 x) d.2 = some a) :
    Change (cost d) x (Runtime.update d.1 a x) := by
  obtain ⟨limit,used⟩ := changed h
  obtain ⟨k,n⟩ := d
  cases k
  · exact ⟨rfl,rfl,rfl,limit,rfl,used,rfl⟩
  · exact ⟨rfl,rfl,rfl,rfl,limit,rfl,used⟩

private theorem changes {a b : Cost} {x y z : Cell}
    (h : Change a x y) (g : Change b y z) : Change (add a b) x z :=
  ⟨g.seq.trans h.seq,g.field.trans h.field,g.depth.trans h.depth,
    g.el.trans h.el,g.bl.trans h.bl,by rw [g.eu,h.eu,Nat.add_assoc]; rfl,
    by rw [g.bu,h.bu,Nat.add_assoc]; rfl⟩

private theorem meter_eq {a b : Meter} (h : a.limit = b.limit)
    (u : a.used.toNat = b.used.toNat) : a = b := by
  cases a; cases b
  exact Runtime.Meter.mk.injEq .. |>.mpr ⟨UInt64.toNat_inj.mp u,h⟩

private theorem unique {c : Cost} {x y z : Cell} (h : Change c x y) (g : Change c x z) :
    y = z := by
  have e := meter_eq (h.el.trans g.el.symm) (h.eu.trans g.eu.symm)
  have b := meter_eq (h.bl.trans g.bl.symm) (h.bu.trans g.bu.symm)
  cases y; cases z
  exact Runtime.Cell.mk.injEq .. |>.mpr ⟨h.seq.trans g.seq.symm,h.field.trans g.field.symm,
    h.depth.trans g.depth.symm,e,b⟩

private theorem amounts {c : Cost} {x y : Cell} (h : Change c x y) :
    x.elements.free = c.elements + y.elements.free ∧
    x.bytes.free = c.bytes + y.bytes.free := by
  have e := UInt64.le_iff_toNat_le.mp y.elements.valid
  have b := UInt64.le_iff_toNat_le.mp y.bytes.valid
  rw [h.el,h.eu] at e
  rw [h.bl,h.bu] at b
  simp only [Runtime.Meter.free,h.el,h.bl,h.eu,h.bu]
  omega

private theorem reserve_change {d : Debit} {st t : Store} {ids : List Address}
    (uniq : ids.Nodup) (ok : Runtime.reserve d.1 d.2 st ids = (true,t)) :
    ∀ i ∈ ids, Change (cost d) (st i) (t i) := by
  induction ids generalizing st with
  | nil => simp
  | cons j js ih =>
    rw [List.nodup_cons] at uniq
    rw [Runtime.reserve] at ok
    cases step : Runtime.charge (Runtime.account d.1 (st j)) d.2 with
    | none => rw [step] at ok; cases ok
    | some a =>
      rw [step] at ok
      let u := Runtime.write st j (Runtime.update d.1 a (st j))
      change Runtime.reserve d.1 d.2 u js = (true,t) at ok
      intro i hi
      rcases List.mem_cons.mp hi with rfl | rest
      · have same := Runtime.untouched d.1 d.2 u js i uniq.1
        rw [ok] at same
        change t i = u i at same
        rw [same]
        simp only [u,Runtime.write,↓reduceIte]
        exact single step
      · have ne : i ≠ j := fun e => uniq.1 (e ▸ rest)
        have tail := ih uniq.2 ok i rest
        simpa only [u,Runtime.write,ne,↓reduceIte] using tail

private theorem reserve_fits {d : Debit} {st : Store} {ids : List Address}
    (uniq : ids.Nodup) (fits : Fits (cost d) st ids) :
    (Runtime.reserve d.1 d.2 st ids).1 = true := by
  have eq := congrArg Prod.fst (Runtime.reserve_exact d.1 d.2 st ids uniq)
  simp only [Runtime.project] at eq
  rw [eq,NoritoScope.Order.passes]
  intro b hb
  obtain ⟨i,mem,rfl⟩ := List.mem_map.mp hb
  obtain ⟨k,n⟩ := d
  cases k
  · exact (fits i mem).1
  · exact (fits i mem).2

private theorem run_change {xs : List Debit} {st t : Store} {ids : List Address}
    (uniq : ids.Nodup) (ok : run xs st ids = (true,t)) :
    ∀ i ∈ ids, Change (total xs) (st i) (t i) := by
  induction xs generalizing st with
  | nil =>
    cases ok
    exact fun _ _ => ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩
  | cons d ds ih =>
    rw [run] at ok
    cases step : Runtime.reserve d.1 d.2 st ids with
    | mk yes u =>
      rw [step] at ok
      cases yes
      · cases ok
      · exact fun i mem => changes (reserve_change (d := d) uniq step i mem) (ih ok i mem)

private theorem outside {xs : List Debit} {st : Store} {ids : List Address}
    {i : Address} (h : i ∉ ids) : (run xs st ids).2 i = st i := by
  induction xs generalizing st with
  | nil => rfl
  | cons d ds ih =>
    rw [run]
    split
    · rw [ih]; exact Runtime.untouched _ _ _ _ _ h
    · exact Runtime.untouched _ _ _ _ _ h

theorem run_iff {xs : List Debit} {st : Store} {ids : List Address} (uniq : ids.Nodup) :
    (run xs st ids).1 = true ↔ Fits (total xs) st ids := by
  constructor
  · intro ok i mem
    have eq : run xs st ids = (true,(run xs st ids).2) := Prod.ext ok rfl
    obtain ⟨e,b⟩ := amounts (run_change uniq eq i mem)
    omega
  · induction xs generalizing st with
    | nil => exact fun _ => rfl
    | cons d ds ih =>
      intro fits
      have head : Fits (cost d) st ids := by
        intro i hi
        have h := fits i hi
        simp only [total,add] at h
        omega
      have ok := reserve_fits uniq head
      rw [run]
      simp only [ok,↓reduceIte]
      apply ih
      intro i hi
      have h := fits i hi
      simp only [total,add] at h
      have eq := reserve_change (d := d) uniq (Prod.ext ok rfl) i hi
      obtain ⟨e,b⟩ := amounts eq
      rw [e,b] at h
      exact ⟨Nat.le_of_add_le_add_left h.1,Nat.le_of_add_le_add_left h.2⟩

private theorem pair_total (c : Cost) :
    total [(.elements,c.elements),(.bytes,c.bytes)] = c := by
  simp [total,add,cost]

theorem aggregate_iff {c : Cost} {st : Store} {ids : List Address} (uniq : ids.Nodup) :
    (aggregate c st ids).1 = true ↔ Fits c st ids := by
  rw [aggregate,run_iff uniq,pair_total]

theorem aggregate_paid {c : Cost} {st : Store} {ids : List Address} (uniq : ids.Nodup)
    (ok : (aggregate c st ids).1 = true) :
    Runtime.snapshot (aggregate c st ids).2 ids =
      (Runtime.snapshot st ids).map fun b => NoritoScope.remaining b ⟨0,0,c.elements,c.bytes,0⟩ := by
  have eq : aggregate c st ids = (true,(aggregate c st ids).2) := Prod.ext ok rfl
  unfold aggregate at eq ⊢
  have h := run_change uniq eq
  rw [pair_total] at h
  rw [Runtime.snapshot,Runtime.snapshot,List.map_map]
  apply List.map_congr_left
  intro i hi
  obtain ⟨e,b⟩ := amounts (h i hi)
  simp only [Function.comp_apply,Runtime.view,NoritoScope.remaining,(h i hi).seq,(h i hi).field,
    (h i hi).depth,e,b,Nat.add_sub_cancel_left]

/-- Equal totals give identical successful stores, including both UInt64
words, every limit and all owners that did not participate. -/
theorem same_total {xs ys : List Debit} {st t : Store} {ids : List Address}
    (uniq : ids.Nodup) (same : total ys = total xs) (ok : run xs st ids = (true,t)) :
    run ys st ids = (true,t) := by
  have test : (run ys st ids).1 = true := by
    rw [run_iff uniq,same,← run_iff uniq,ok]
  refine Prod.ext test ?_
  funext i
  by_cases active : i ∈ ids
  · have eq : run ys st ids = (true,(run ys st ids).2) := Prod.ext test rfl
    have h := run_change uniq eq i active
    rw [same] at h
    exact unique h (run_change uniq ok i active)
  · have l := outside (xs := ys) (st := st) active
    have r := outside (xs := xs) (st := st) active
    rw [ok] at r
    exact l.trans r.symm

theorem aggregate_eq {xs : List Debit} {st t : Store} {ids : List Address}
    (uniq : ids.Nodup) (ok : run xs st ids = (true,t)) :
    aggregate (total xs) st ids = (true,t) :=
  same_total uniq (pair_total _) ok

theorem success_iff {xs : List Debit} {st t : Store} {ids : List Address}
    (uniq : ids.Nodup) :
    run xs st ids = (true,t) ↔ aggregate (total xs) st ids = (true,t) :=
  ⟨aggregate_eq uniq, same_total uniq (pair_total _).symm⟩

/-- The decode-attempt boundary can rotate the traversal order between
debits. On success each participating owner still pays exactly once. -/
theorem rotate {d : Debit} {st t : Store} {ids order : List Address}
    (uniq : ids.Nodup) (same : order.Perm ids)
    (paid : Runtime.reserve d.1 d.2 st order = (true,t)) :
    Runtime.reserve d.1 d.2 st ids = (true,t) := by
  have actual := reserve_change (d := d) (same.nodup_iff.mpr uniq) paid
  have enough : Fits (cost d) st ids := by
    intro i mem
    have h := amounts (actual i (same.mem_iff.mpr mem))
    omega
  have ok := reserve_fits uniq enough
  refine Prod.ext ok ?_
  funext i
  by_cases active : i ∈ ids
  · exact unique (reserve_change (d := d) uniq (Prod.ext ok rfl) i active)
      (actual i (same.mem_iff.mpr active))
  · have outside := Runtime.untouched d.1 d.2 st order i (mt same.mem_iff.mp active)
    rw [paid] at outside
    exact (Runtime.untouched _ _ _ _ _ active).trans outside.symm

def scheduled : List (Debit × List Address) → Store → Bool × Store
  | [],st => (true,st)
  | (d,order)::ds,st =>
    let first := Runtime.reserve d.1 d.2 st order
    if first.1 then scheduled ds first.2 else first

theorem scheduled_eq {xs : List (Debit × List Address)} {st t : Store} {ids : List Address}
    (uniq : ids.Nodup) (fixed : ∀ x ∈ xs, x.2.Perm ids)
    (ok : scheduled xs st = (true,t)) :
    aggregate (total (xs.map Prod.fst)) st ids = (true,t) := by
  apply aggregate_eq uniq
  induction xs generalizing st with
  | nil => exact ok
  | cons x xs ih =>
    obtain ⟨d,order⟩ := x
    rw [scheduled] at ok
    cases step : Runtime.reserve d.1 d.2 st order with
    | mk yes u =>
      rw [step] at ok
      cases yes
      · cases ok
      · have paid := rotate (d := d) uniq (fixed (d,order) (by simp)) step
        simp only [List.map_cons,run,paid,↓reduceIte]
        exact ih (fun y hy => fixed y (List.mem_cons_of_mem _ hy)) ok

private theorem cut_run {xs : List Debit} {st t : Store} {ids : List Address}
    (fail : run xs st ids = (false,t)) :
    ∃ pre d rest u, xs = pre ++ d :: rest ∧ run pre st ids = (true,u) ∧
      Runtime.reserve d.1 d.2 u ids = (false,t) := by
  induction xs generalizing st with
  | nil => cases fail
  | cons d ds ih =>
    rw [run] at fail
    cases step : Runtime.reserve d.1 d.2 st ids with
    | mk yes u =>
      rw [step] at fail
      cases yes
      · cases fail
        exact ⟨[],d,ds,st,rfl,rfl,step⟩
      · obtain ⟨pre,e,rest,v,eq,paid,short⟩ := ih fail
        exact ⟨d::pre,e,rest,v,by rw [eq,List.cons_append],by simp [run,step,paid],short⟩

private theorem cut_walk {d : Debit} {st t : Store} {ids : List Address}
    (fail : Runtime.reserve d.1 d.2 st ids = (false,t)) :
    ∃ seen blocked rest, ids = seen ++ blocked :: rest ∧
      Runtime.reserve d.1 d.2 st seen = (true,t) ∧
      Runtime.charge (Runtime.account d.1 (t blocked)) d.2 = none := by
  induction ids generalizing st with
  | nil => cases fail
  | cons j js ih =>
    rw [Runtime.reserve] at fail
    cases step : Runtime.charge (Runtime.account d.1 (st j)) d.2 with
    | none =>
      rw [step] at fail
      cases fail
      exact ⟨[],j,js,rfl,rfl,step⟩
    | some a =>
      rw [step] at fail
      obtain ⟨seen,i,rest,eq,paid,short⟩ := ih fail
      exact ⟨j::seen,i,rest,by rw [eq,List.cons_append],by simp [Runtime.reserve,step,paid],short⟩

/-- The completed debits collapse to one cost. Within the failing debit
only the owners visited before the first refusal pay. The resulting store
is exactly the store returned by the failed trace. -/
theorem refusal {xs : List Debit} {st t : Store} {ids : List Address}
    (uniq : ids.Nodup) (fail : run xs st ids = (false,t)) :
    ∃ pre d rest u seen blocked tail, xs = pre ++ d :: rest ∧
      ids = seen ++ blocked :: tail ∧ aggregate (total pre) st ids = (true,u) ∧
      Runtime.reserve d.1 d.2 u seen = (true,t) ∧
      Runtime.charge (Runtime.account d.1 (t blocked)) d.2 = none := by
  obtain ⟨pre,d,rest,u,trace,paid,short⟩ := cut_run fail
  obtain ⟨seen,i,tail,owners,partialPaid,blocked⟩ := cut_walk (d := d) short
  exact ⟨pre,d,rest,u,seen,i,tail,trace,owners,aggregate_eq uniq paid,partialPaid,blocked⟩

def delta (st t : Store) (i : Address) : Cost :=
  ⟨(t i).elements.used.toNat - (st i).elements.used.toNat,
    (t i).bytes.used.toNat - (st i).bytes.used.toNat⟩

theorem delta_eq {xs : List Debit} {st t : Store} {ids : List Address} {i : Address}
    (uniq : ids.Nodup) (ok : run xs st ids = (true,t)) (mem : i ∈ ids) :
    delta st t i = total xs := by
  have h := run_change uniq ok i mem
  simp [delta,h.eu,h.bu]

/-- With one active owner the refusing walk has no paid prefix. Both
successful and unsuccessful traces can therefore be replayed from the
two observed counter differences. Preserve the child decision separately. -/
theorem singleton_exact {xs : List Debit} {st t : Store} {i : Address} {ok : Bool}
    (trace : run xs st [i] = (ok,t)) :
    aggregate (delta st t i) st [i] = (true,t) := by
  have uniq : [i].Nodup := by simp
  have done : ∃ pre, run pre st [i] = (true,t) := by
    cases ok
    · obtain ⟨pre,d,rest,u,_,paid,short⟩ := cut_run trace
      rw [Runtime.reserve] at short
      split at short
      · cases short; exact ⟨pre,paid⟩
      · cases short
    · exact ⟨xs,trace⟩
  obtain ⟨pre,paid⟩ := done
  rw [delta_eq uniq paid (by simp)]
  exact aggregate_eq uniq paid

def role : Compound → TransactionFields.Role
  | .instruction => .instructions
  | .fee => .fee
  | .metadata => .metadata

/-- The bool reports the child decision. Charging a committed prefix
successfully cannot turn the original refusal into an acceptance. -/
def effect (accepted : Bool) (c : Cost) (s : Tls) : Bool × Store :=
  let out := aggregate c s.thread.store s.active.ids
  (accepted && out.1,out.2)

theorem child_eq {i j : Budget} {k : Compound} {ptr : Nat} {bs : Bytes} {s : Tls}
    (same : i.effects k ptr bs s = j.effects k ptr bs s) :
    child i (role k) ptr bs s = child j (role k) ptr bs s := by
  cases k <;> simp only [role,child,PaymentChildren.compound,same]

theorem child_aggregate {i j : Budget} {k : Compound} {ptr : Nat} {bs : Bytes} {s : Tls}
    {xs : List Debit} {t : Store} {accepted : Bool}
    (trace : run xs s.thread.store s.active.ids = (true,t))
    (direct : i.effects k ptr bs s = (accepted,t))
    (merged : j.effects k ptr bs s = effect accepted (total xs) s) :
    child i (role k) ptr bs s = child j (role k) ptr bs s := by
  have owners : s.active.ids.Nodup := Runtime.layers_nodup _ _
  have h := aggregate_eq owners trace
  apply child_eq
  simp only [direct,merged,effect,h,Bool.and_true]

theorem child_singleton {i j : Budget} {k : Compound} {ptr : Nat} {bs : Bytes} {s : Tls}
    {xs : List Debit} {t : Store} {accepted ok : Bool} {owner : Address}
    (one : s.active.ids = [owner]) (trace : run xs s.thread.store [owner] = (ok,t))
    (direct : i.effects k ptr bs s = (accepted,t))
    (merged : j.effects k ptr bs s = effect accepted (delta s.thread.store t owner) s) :
    child i (role k) ptr bs s = child j (role k) ptr bs s := by
  apply child_eq
  simp only [direct,merged,effect,one,singleton_exact trace,Bool.and_true]

end Fastpq.Security.CompoundDebit
