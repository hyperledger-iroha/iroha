import Kotodama.NativeGas

/-!
# Core ledger query gas, reservations and serialized replies

This models SMARTCONTRACT_EXECUTE_QUERY, QUERY_EXECUTE_NORITO and
GET_ACCOUNT_BALANCE after the SCALL opcode debit. The tariff comes from
'ivm/src/gas.rs'. The control flow follows 'smartcontracts/ivm/host.rs',
the weighted counters and bounded writer in 'smartcontracts/isi/query.rs'
and the VM's reserved dispatch. Direct calls without a VM reserve are outside
the model.

Assume faithful decoding and request classification, a valid authority and
query, and a complete prospective trace of actually charged items and bytes.
This includes any retained sorting keys. It does not bound the traversal from
the request. Assume truthful size hints and successful serialization when the
sink has room. Canonical publication length is an independent input. The
balance refinement states its additional layout and alignment hypotheses.
Allocation, register access and host isolation must succeed except for the
modeled gas and output-space guards. Local deferrals have no completed result.
No theorem establishes authorization, a compiler quote or ledger settlement.
-/
namespace Kotodama.QueryBudget
open Kotodama.NativeGas

inductive Shape where
  | singular
  | page (sorted : Bool) (offset : Nat)
  | balance (missing : Bool)
  | cursor
  deriving DecidableEq

def base : Shape → Nat
  | .page .. | .cursor => 2500
  | _ => 1000

def rate : Shape → Nat
  | .page true _ => 1000
  | _ => 250

def offset : Shape → Nat
  | .page false n => n
  | _ => 0

def singular : Shape → Bool
  | .singular | .balance .. => true
  | _ => false

def surcharge (s : Shape) (payload : Nat) : Nat :=
  match s with
  | .balance .. => payload
  | _ => 0

def setup (s : Shape) := base s + rate s * offset s
def weight (p i b : Nat) := p*i + 2*b
def sat (n : Nat) := min ceiling n

/-- The individual counters and both checked multiplications precede
the sum and the final shared-budget comparison in the implementation. -/
def Checks (p u i b : Nat) : Prop :=
  p*i ≤ ceiling ∧ 2*b ≤ ceiling ∧ p*i + 2*b ≤ ceiling ∧
  i ≤ u / p ∧ b ≤ u / 2 ∧ weight p i b ≤ u

theorem checked_iff {p u i b : Nat} (price : 0 < p) (ok : u ≤ ceiling) :
    Checks p u i b ↔ weight p i b ≤ u := by
  unfold Checks weight
  rw [Nat.le_div_iff_mul_le price, Nat.le_div_iff_mul_le (by decide : 0 < 2),
    Nat.mul_comm i p, Nat.mul_comm b 2]
  omega

/-- Remaining output bytes are the smaller of the residual byte ceiling
and the integer quotient of the residual weighted units. -/
def left (p u i b : Nat) := min (u/2 - b) ((u - weight p i b)/2)

theorem remaining_exact {p u i b : Nat} (admitted : weight p i b ≤ u) :
    left p u i b = (u - weight p i b) / 2 := by
  unfold left weight at *
  omega

theorem append_iff {p u i b : Nat} (price : 0 < p) (ok : u ≤ ceiling)
    (prior : Checks p u i b) (extra : Nat) :
    extra ≤ left p u i b ↔ Checks p u i (b + extra) := by
  have bound := (checked_iff price ok).mp prior
  rw [remaining_exact bound, checked_iff price ok]
  unfold weight at *
  omega

/-- Each successful bounded sink write extends the charged prefix.
An exceeded sink remains rejected even when a serializer ignores its error. -/
def stream (limit : Nat) (used : Nat) : List Nat → Option Nat
  | [] => some used
  | n :: ns => if used+n ≤ limit then stream limit (used+n) ns else none

theorem writes (limit used : Nat) (chunks : List Nat) (prior : used ≤ limit) :
    stream limit used chunks =
      if used + chunks.sum ≤ limit then some (used + chunks.sum) else none := by
  induction chunks generalizing used with
  | nil => simp [stream,prior]
  | cons n ns ih =>
    rw [stream, List.sum_cons, ← Nat.add_assoc]
    split
    · rename_i fits
      exact ih _ fits
    · rw [if_neg (by omega)]

def pad (a : Nat) :=
  if a ≤ 1 then 0 else if 40 % a = 0 then 0 else a - 40 % a
def frame (a b : Nat) := 40 + pad a + b

theorem framing {a : Nat} (positive : 0 < a) (b : Nat) :
    40 + b ≤ frame a b ∧ frame a b < 40 + b + a ∧
    (40 % a = 0 → frame a b = 40 + b) := by
  have := Nat.mod_lt 40 positive
  unfold frame pad
  split
  · omega
  · split <;> omega

/-- A saturated offset setup leaves no byte budget if it exceeds the
reservable domain. A measured response frame is always positive. -/
theorem pool_iff {pre work v : Nat} (ok : v ≤ ceiling) (nonempty : 0 < work) :
    sat pre ≤ v ∧ work ≤ v - sat pre ↔ pre + work ≤ v := by
  unfold sat
  omega

/-- Addition order, byte pre-saturation and the per-term u64 saturation
in ledger_query_gas_v1 give exactly this clipped natural-number formula. -/
def charge (s : Shape) (i total payload : Nat) :=
  sat (sat (sat (base s + sat (rate s * i)) + sat (rate s * offset s)) +
    sat (2 * sat (total + surcharge s payload)))

theorem charge_exact (s : Shape) (i total payload : Nat) :
    charge s i total payload =
      sat (setup s + weight (rate s) i total + 2 * surcharge s payload) := by
  unfold charge setup weight sat
  omega

theorem sorting (i b o : Nat) :
    charge (.page true o) i b 0 = sat (2500 + 1000*i + 2*b) ∧
    charge (.page false o) i b 0 = sat (2500 + 250*(o+i) + 2*b) := by
  rw [charge_exact,charge_exact]
  simp only [setup, weight, base, rate, offset, surcharge, sat]
  omega

/-- Observations entering the arithmetic path. 'source' includes all work
before the final measured response, including auxiliary key bytes. -/
structure Observation where
  shape : Shape
  items : Nat
  source : Nat
  measured : Nat
  payload : Nat
  cursor : Nat
  heapFree : Nat
  available : Nat
  limit : Nat

def work (o : Observation) := weight (rate o.shape) o.items (o.source + o.measured)
def raw (o : Observation) := setup o.shape + work o
def cost (o : Observation) := charge o.shape o.items (o.source+o.measured) o.payload
def pool (o : Observation) := o.available - sat (setup o.shape)
def singleFloor (o : Observation) := if singular o.shape then 1250 else 0
def required (o : Observation) := max (singleFloor o) (max (raw o) (cost o))
def align (n : Nat) := (n + 7) / 8 * 8
def envelope (o : Observation) := o.payload + 39
def fitsInput (o : Observation) := align o.cursor + envelope o ≤ 65536
def fitsHeap (o : Observation) := align (envelope o) ≤ o.heapFree
def fits (o : Observation) := fitsInput o ∨ fitsHeap o

structure Limits (o : Observation) : Prop where
  reserve : o.available ≤ o.limit
  valid : o.limit ≤ ceiling
  response : 40 ≤ o.measured
  input : o.cursor ≤ 65536
  heap : o.heapFree ≤ 1048576

theorem placement {o : Observation} (ok : Limits o) (room : fits o) :
    o.payload ≤ 1048537 ∧ o.payload < 2^32 ∧
    envelope o ≤ 1048576 ∧ align (envelope o) ≤ 1048576 := by
  have := ok.heap
  unfold fits fitsInput fitsHeap envelope align at *
  omega

theorem raw_debit {o : Observation} (ok : Limits o)
    (unbilled : surcharge o.shape o.payload = 0) (enough : raw o ≤ o.available) :
    cost o = raw o := by
  unfold cost
  rw [charge_exact,unbilled]
  have a := ok.reserve
  have b := ok.valid
  unfold raw work at *
  unfold sat
  omega

theorem output_budget {o : Observation} (admitted : raw o ≤ o.available)
    (same : o.payload = o.measured) :
    o.payload ≤ (o.available - setup o.shape - rate o.shape * o.items - 2*o.source)/2 := by
  unfold raw work weight at *
  omega

/-- A sequence of successful measured events. The item count can advance
before each bounded write. Both the intermediate and final checks matter
when proving the implementation agrees with the cumulative inequality. -/
structure Event where
  items : Nat
  bytes : Nat

def units (p : Nat) (e : Event) := weight p e.items e.bytes

def accepts (p u i b : Nat) : List Event → Prop
  | [] => Checks p u i b
  | e :: es => Checks p u (i+e.items) b ∧ e.bytes ≤ left p u (i+e.items) b ∧
      accepts p u (i+e.items) (b+e.bytes) es

theorem prefixes {p u : Nat} (price : 0 < p) (ok : u ≤ ceiling)
    (es : List Event) (i b : Nat) :
    accepts p u i b es ↔ weight p i b + (es.map (units p)).sum ≤ u := by
  induction es generalizing i b with
  | nil => simp [accepts, checked_iff price ok]
  | cons e es ih =>
    rw [accepts, ih, List.map_cons, List.sum_cons]
    have parts : weight p (i+e.items) (b+e.bytes) =
        weight p i b + units p e := by
      unfold units weight
      rw [Nat.mul_add p]
      omega
    constructor
    · intro ⟨_, _, h⟩
      omega
    · intro h
      have final : Checks p u (i+e.items) (b+e.bytes) := by
        rw [checked_iff price ok]
        omega
      have prior : Checks p u (i+e.items) b := by
        rw [checked_iff price ok] at final ⊢
        unfold weight at final ⊢
        omega
      exact ⟨prior, (append_iff price ok prior _).mpr final, by omega⟩

/-- For a valid budget and any actual length, the bounded sink
accepts exactly when the overhead and all chunks fit. Exact-length hints
must not reject a fitting serialization and the serializer must succeed. -/
theorem response_sink {p u i b : Nat} (price : 0 < p) (ok : u ≤ ceiling)
    (prior : Checks p u i b) (a : Nat) (chunks : List Nat) :
    (40 + pad a ≤ left p u i b ∧
      stream (left p u i b - (40 + pad a)) 0 chunks = some chunks.sum) ↔
      Checks p u i (b + frame a chunks.sum) := by
  rw [← append_iff price ok prior, writes _ _ _ (Nat.zero_le _)]
  simp only [frame, Nat.zero_add]
  split <;> simp <;> omega

theorem guard_iff (o : Observation) :
    (singular o.shape = true ∧ pool o / rate o.shape = 0) ↔
      o.available < singleFloor o := by
  cases h : o.shape <;>
    simp [h, pool, rate, base, singleFloor, setup, offset, singular, sat, ceiling] <;> omega

theorem pool_bound {o : Observation} (ok : Limits o) :
    sat (setup o.shape) ≤ o.available ∧ work o ≤ pool o ↔ raw o ≤ o.available := by
  have := ok.response
  exact pool_iff (Nat.le_trans ok.reserve ok.valid)
    (by unfold work weight; omega)

/-- When the event prices faithfully account for the observed source counters,
the offset preflight and every prefix check through the last response are
equivalent to the single natural-number inequality. The later quantity
preflight is separate. -/
theorem trace_budget {o : Observation} (ok : Limits o) (events : List Event)
    (counted : (events.map (units (rate o.shape))).sum =
      weight (rate o.shape) o.items o.source) :
    sat (setup o.shape) ≤ o.available ∧
      accepts (rate o.shape) (pool o) 0 0 (events ++ [⟨0, o.measured⟩]) ↔
    raw o ≤ o.available := by
  have pos : 0 < rate o.shape := by
    cases h : o.shape with
    | page sorted _ => cases sorted <;> simp [rate]
    | _ => simp [rate]
  have valid : pool o ≤ ceiling :=
    Nat.le_trans (Nat.sub_le ..) (Nat.le_trans ok.reserve ok.valid)
  rw [← pool_bound ok, prefixes pos valid, List.map_append, List.sum_append, counted]
  simp [units, work, weight, Nat.mul_add, Nat.add_assoc]

instance (o : Observation) : Decidable (fits o) := by unfold fits fitsInput fitsHeap; infer_instance
instance (o : Observation) : Decidable (fitsInput o) := by unfold fitsInput; infer_instance
instance (p u i b : Nat) : Decidable (Checks p u i b) := by unfold Checks; infer_instance

inductive Status where
  | paid | floor | setupShort | cursor | weighted | metered | tooLong | oom
  deriving DecidableEq, Repr

/-- Decoding, validation, encoding and register operations are assumed to
succeed. Cursor validation and the listed gas/space guards remain explicit.
For short circuits, events are the complete prospective trace. -/
def status (o : Observation) : Status :=
  if o.available < 1000 then .floor
  else if o.available < sat (setup o.shape) then .setupShort
  else if singular o.shape = true ∧ pool o / rate o.shape = 0 then .setupShort
  else if o.shape = .cursor then .cursor
  else if work o > pool o then .weighted
  else if cost o > o.available then .metered
  else if 2^32 ≤ o.payload then .tooLong
  else if fits o then .paid
  else .oom

theorem stages (o : Observation) :
    status o = .paid ↔ 1000 ≤ o.available ∧ sat (setup o.shape) ≤ o.available ∧
      singleFloor o ≤ o.available ∧ o.shape ≠ .cursor ∧ work o ≤ pool o ∧
      cost o ≤ o.available ∧ o.payload < 2^32 ∧ fits o := by
  unfold status
  simp only [guard_iff]
  split
  · rename_i h
    simp [Nat.not_le.mpr h]
  split
  · rename_i h
    simp [Nat.not_le.mpr h]
  split
  · rename_i h
    simp [Nat.not_le.mpr h]
  split
  · rename_i h
    simp [h]
  split
  · rename_i h
    simp [Nat.not_le.mpr h]
  split
  · rename_i h
    simp [Nat.not_le.mpr h]
  split
  · rename_i h
    simp [Nat.not_lt.mpr h]
  split <;> simp_all

theorem success_iff {o : Observation} (ok : Limits o) :
    status o = .paid ↔ o.shape ≠ .cursor ∧ required o ≤ o.available ∧ fits o := by
  have minbase : 1000 ≤ base o.shape := by cases o.shape <;> simp [base]
  have minraw : 1000 ≤ raw o := by unfold raw setup; omega
  rw [stages]
  unfold required
  constructor
  · intro ⟨_,a,b,c,d,e,_,f⟩
    have := (pool_bound ok).mp ⟨a,d⟩
    exact ⟨c,by omega,f⟩
  · intro ⟨c,h,f⟩
    have ⟨a,d⟩ := (pool_bound ok).mpr (by omega)
    exact ⟨by omega,a,by omega,c,d,by omega,(placement ok f).2.1,f⟩

theorem cursor_never {o : Observation} (continued : o.shape = .cursor) : status o ≠ .paid :=
  fun h => ((stages o).mp h).2.2.2.1 continued

def reservation (o : Observation) : Option Nat :=
  if o.available < 1000 then none else some o.available

def explicitDebit (o : Observation) : Option Nat :=
  match status o with
  | .paid => some (cost o)
  | .metered => some o.available
  | _ => none

def completed (o : Observation) (deferred : Bool) : Option Result :=
  if deferred then none else
    match reservation o with
    | none => some (prepareError o.available none)
    | some r => some (settle o.limit o.available r ((explicitDebit o).getD r)
        (decide (status o = .paid)))

theorem exact_refund {o : Observation} (ok : Limits o) (paid : status o = .paid) :
    reservation o = some o.available ∧ cost o ≤ o.available ∧
    completed o false = some ⟨o.available - cost o, .success⟩ := by
  have ⟨h,_,_,_,_,b,_,_⟩ := (stages o).mp paid
  have r : reservation o = some o.available := by simp [reservation,Nat.not_lt.mpr h]
  refine ⟨r,b,?_⟩
  simp [completed,r,explicitDebit,paid,refund ok.reserve ok.valid (Nat.le_refl _) b true]

theorem before_prepare {o : Observation} (short : o.available < 1000) :
    status o = .floor ∧ reservation o = none ∧
    completed o false = some ⟨o.available, .trap⟩ := by
  simp [completed,status,reservation,short,prepareError]

theorem rejected_after {o : Observation} (ok : Limits o) (funded : 1000 ≤ o.available)
    (failure : status o ≠ .paid) :
    reservation o = some o.available ∧
    completed o false = some ⟨0, .trap⟩ := by
  have r : reservation o = some o.available := by simp [reservation,Nat.not_lt.mpr funded]
  have h : (explicitDebit o).getD o.available = o.available := by
    unfold explicitDebit
    cases h : status o <;> simp_all
  refine ⟨r,?_⟩
  simp [completed,r,h,failure,unmetered_trap ok.reserve ok.valid (Nat.le_refl o.available)]

/-- A fitting singular query can still fail at the quantity preflight.
Core then marks the full reserve as explicitly metered before allocation. -/
theorem late_preflight {o : Observation} {missing : Bool} (ok : Limits o)
    (shape : o.shape = .balance missing) (floor : 1250 ≤ o.available)
    (funded : raw o ≤ o.available) (short : o.available < cost o) :
    status o = .metered ∧ explicitDebit o = some o.available ∧
    completed o false = some ⟨0, .trap⟩ := by
  have ⟨setupFits, workFits⟩ := (pool_bound ok).mpr funded
  have single : singleFloor o ≤ o.available := by
    simpa [singleFloor, shape, singular] using floor
  have late : status o = .metered := by
    simp only [status, guard_iff, if_neg (by omega : ¬ o.available < 1000),
      if_neg (Nat.not_lt.mpr setupFits), if_neg (Nat.not_lt.mpr single),
      if_neg (by simp [shape] : o.shape ≠ .cursor), if_neg (Nat.not_lt.mpr workFits),
      if_pos short]
  exact ⟨late, by simp [explicitDebit, late],
    (rejected_after ok (by omega) (by simp [late])).2⟩

theorem external_failure {o : Observation} (ok : Limits o) :
    settle o.limit o.available o.available o.available false = ⟨0, .trap⟩ ∧
    completed o true = none := by
  simp [unmetered_trap ok.reserve ok.valid (Nat.le_refl o.available), completed]

theorem quantity_frame {a m : Nat} (positive : 0 < a) (aligned : 40 % a = 0)
    (mantissa : m ≤ 64) :
    frame a (4 + m + 1) ≤ 109 ∧ frame a (4 + m + 1) + 39 ≤ 148 := by
  have := (framing positive (4+m+1)).2.2 aligned
  omega

/-- Successful *global* FindAssetById only. For these shapes every framed
child has width below 16384. We distinguish one and two byte varints and
put a deliberately failing sentinel outside that domain. -/
inductive Wire where
  | fixed | compact | dense
  deriving DecidableEq

def field (w : Wire) (bytes : Nat) : Nat :=
  bytes + (if w = .fixed then 8
    else if bytes < 128 then 1 else if bytes < 16384 then 2 else ceiling + 1)

def tag (w : Wire) := if w = .dense then 1 else 4
def idWidth (w : Wire) :=
  let account := 50 + if w = .dense then 1 else 8
  let uuid := 16 * if w = .dense then 1 else field w 1
  field w account + field w uuid + field w (tag w)

def numberWidth (w : Wire) (m : Nat) := field w (4 + m) + field w 4
def assetWidth (w : Wire) (m : Nat) := field w (idWidth w) + field w (numberWidth w m)
def sourceWidth (w : Wire) (m : Nat) := tag w + field w (assetWidth w m)
def bodyWidth (w : Wire) (m : Nat) := tag w + field w (sourceWidth w m)

theorem field_bound (w : Wire) {n : Nat} (small : n < 16384) : field w n ≤ n + 8 := by
  simp [field,small]
  split
  · omega
  · split <;> omega

theorem asset_width (w : Wire) {m : Nat} (short : m ≤ 64) :
    idWidth w ≤ 230 ∧ numberWidth w m ≤ 24 + m ∧ assetWidth w m ≤ 270 + m ∧
    sourceWidth w m ≤ 282 + m ∧ bodyWidth w m ≤ 294 + m := by
  have h : idWidth w ≤ 230 := by cases w <;> decide
  have t : tag w ≤ 4 := by cases w <;> decide
  have n : numberWidth w m ≤ 24 + m := by
    have := field_bound w (n := 4+m) (by omega)
    have := field_bound w (n := 4) (by omega)
    unfold numberWidth
    omega
  have a : assetWidth w m ≤ 270 + m := by
    have := field_bound w (n := idWidth w) (by omega)
    have := field_bound w (n := numberWidth w m) (by omega)
    unfold assetWidth
    omega
  have s : sourceWidth w m ≤ 282 + m := by
    have := field_bound w (n := assetWidth w m) (by omega)
    unfold sourceWidth
    omega
  refine ⟨h,n,a,s,?_⟩
  have := field_bound w (n := sourceWidth w m) (by omega)
  unfold bodyWidth
  omega

/-- Assume the validated global holding branch has been selected. Ordinary
singular output counts bytes only with the pipeline's non-server limits.
Only the validated missing-holding fallback counts one synthetic item.
Both measurements can use different layouts. The response always uses the
alignment of the measured type, even if dense. The nominal return uses fixed
layout. The synthetic branch supplies the canonical zero, never another value. -/
structure BalanceTrace (o : Observation) (src rsp : Wire) (absent : Bool) (m a : Nat) : Prop where
  shape : o.shape = .balance absent
  count : o.items = if absent then 1 else 0
  zero : absent = true → m = 0
  canonical : m ≤ 64
  source : o.source = sourceWidth src m
  measured : o.measured = frame 16 (bodyWidth rsp m)
  quantity : o.payload = frame a (4 + m + 1)
  aligned : 40 % a = 0
  positive : 0 < a

theorem balance_bound {o : Observation} {src rsp : Wire} {absent : Bool} {m a : Nat}
    (obs : BalanceTrace o src rsp absent m a) :
    o.source ≤ 346 ∧ o.measured ≤ 406 ∧ o.payload ≤ 109 ∧
    required o ≤ if absent then 2588 else 2722 := by
  have bs := (asset_width src obs.canonical).2.2.2.1
  have br := (asset_width rsp obs.canonical).2.2.2.2
  have f : frame 16 (bodyWidth rsp m) = 48 + bodyWidth rsp m := by
    simp [frame,pad]
  have q := (framing obs.positive (4 + m + 1)).2.2 obs.aligned
  have := obs.canonical
  have z := obs.zero
  simp only [obs.source,obs.measured,obs.quantity,f,q]
  refine ⟨by omega,by omega,by omega,?_⟩
  unfold required singleFloor raw work cost
  rw [charge_exact,obs.shape,obs.count,obs.source,obs.measured,obs.quantity,f,q]
  cases absent <;>
    simp only [singular, setup, base, offset, rate, surcharge, weight, sat,
      Bool.false_eq_true, ite_false, ite_true] at *
  · omega
  · have := z trivial
    omega

theorem balance_sufficient {o : Observation} {src rsp : Wire} {absent : Bool} {m a : Nat}
    (obs : BalanceTrace o src rsp absent m a) (ok : Limits o)
    (funds : 2722 ≤ o.available)
    (space : align o.cursor + 148 ≤ 65536 ∨ 152 ≤ o.heapFree) :
    status o = .paid ∧ cost o ≤ 2722 ∧
    completed o false = some ⟨o.available - cost o, .success⟩ := by
  have ⟨_,_,qty,upper⟩ := balance_bound obs
  have bound : required o ≤ 2722 := by split at upper <;> omega
  have room : fits o := by
    unfold fits fitsInput fitsHeap envelope align at *
    omega
  have paid := (success_iff ok).mpr ⟨by simp [obs.shape], by omega, room⟩
  unfold required at bound
  exact ⟨paid, by omega,(exact_refund ok paid).2.2⟩

/-- Attainability in the width model only. No claim that a particular
ledger realizes either fixed-layout observation. -/
theorem sharp_width_examples :
    required ⟨.balance false,0,sourceWidth .fixed 64,
      frame 16 (bodyWidth .fixed 64),frame 8 69,0,0,2722,2727⟩ = 2722 ∧
    required ⟨.balance true,1,sourceWidth .fixed 0,
      frame 16 (bodyWidth .fixed 0),frame 8 5,0,0,2588,2593⟩ = 2588 := by decide

/-- Concrete branch checks. The nominal 42 example uses a one-byte mantissa
and compact source and response encoding. These check the supplied widths
and arithmetic independently of state availability. -/
theorem checked :
    let small : Observation := ⟨.singular,0,0,48,48,0,1048576,1249,1254⟩
    let held : Observation := ⟨.balance false,0,115,168,46,255,1048576,1657,1662⟩
    let spill : Observation := ⟨.balance true,1,114,167,45,65536,80,1000000,1000005⟩
    let wide : Observation := ⟨.page false ceiling,0,0,48,48,0,0,ceiling,ceiling⟩
    let rawCall : Observation := ⟨.singular,0,115,168,168,187,1048576,2000,2005⟩
    status small = .setupShort ∧
    status held = .metered ∧ explicitDebit held = some 1657 ∧
    status spill = .oom ∧ status wide = .weighted ∧
    status { rawCall with shape := .cursor, available := 2500, limit := 2505 } = .cursor ∧
    completed rawCall false = some ⟨434, .success⟩ ∧
    completed { rawCall with available := 999 } false = some ⟨999, .trap⟩ ∧
    completed spill false = some ⟨0, .trap⟩ ∧
    sourceWidth .compact 64 = 179 ∧ frame 16 (bodyWidth .compact 64) = 233 ∧
    charge (.page false 3) 3 325 0 = 4650 ∧ charge (.page true 3) 3 325 0 = 6150 := by
  decide

end Kotodama.QueryBudget
