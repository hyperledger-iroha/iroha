import Iroha.Isi.Finance.OracleReportTypes
import Iroha.Isi.Asset.Checked

/-! Deterministic observation aggregation. A checked subtraction overflow or out-of-bounds Rust
index has no normal return; the model represents either by `.closed`. The arithmetic mode is a
property of the Rust build. Saturating operations and truncating division are explicit. -/

namespace Iroha.Isi.Finance.Oracle.Money
open Iroha.Isi.Asset

abbrev lo128 : Int := -(2^127)
abbrev hi128 : Int := 2^127 - 1

def saturate128 (x : Int) := max lo128 (min hi128 x)
def magnitude (x : Int) := min hi128 (x.natAbs : Int)

def medianValue (sorted : List Int) : Except Err Int := do
  let mid := sorted.length / 2
  if sorted.length % 2 = 0 then
    let a ← lookup sorted[mid-1]? .closed
    let b ← lookup sorted[mid]? .closed
    return (saturate128 (a+b)).tdiv 2
  else lookup sorted[mid]? .closed

def percentileValue (sorted : List Int) (p : UInt16) : Except Err Int :=
  if sorted.isEmpty then .ok 0 else lookup sorted[((sorted.length-1)*p.toNat)/10000]? .closed

/-- Rust's saturating addition before division can change the median of equal signed values. -/
theorem median_equal_counterexample :
    medianValue [2^126, 2^126] = .ok (2^126-1) ∧ (2^126-1 : Int) ≠ 2^126 := ⟨by rfl, by decide⟩

def deviation (checkedOverflow : Bool) (v median : Int) : Except Err Int := do
  let d := v - median
  if checkedOverflow then
    check (lo128 ≤ d && d ≤ hi128) .closed
    return magnitude d
  return magnitude ((d - lo128) % (2^128) + lo128)

def sortedInts (xs : List Int) := xs.mergeSort (· ≤ ·)

def outlierCeiling (checkedOverflow : Bool) (rule : Outliers) (xs : List Int) (center : Int) : Except Err Int :=
  match rule with
  | .absolute cap => .ok cap
  | .mad k => do
    let ds ← xs.mapM (fun x => deviation checkedOverflow x center)
    let m ← medianValue (sortedInts ds)
    return (saturate128 (m * k.toNat)).tdiv 100

def matchesMeta (f : Feed) (o : Observation) : Bool :=
  o.feed == f.id && o.version == f.version && o.slot.toNat % f.cadence.val.toNat == 0 &&
    o.connector == f.connector && o.connectorVersion == f.connectorVersion

/-- Per-observation guards use the ordered prefix of provider IDs already seen. -/
def observationsValid (c : Codec) (f : Feed) (k : WindowKey) : List AccountId → List Observation → Bool
  | _, [] => true
  | seen, o :: os => matchesMeta f o && o.slot == k.slot && o.request == k.request &&
    f.providers.contains o.provider && !seen.contains o.provider &&
    (match o.outcome with
     | .inl v => (c.encodedLength v).any (fun n => n ≤ f.maxValueLen.toNat)
     | .inr _ => true) && observationsValid c f k (o.provider :: seen) os

theorem observationsValid_distinct {c f k} {seen : List AccountId} {os : List Observation}
    (h : observationsValid c f k seen os = true) :
    (os.map Observation.provider).Nodup ∧ ∀ a ∈ seen, a ∉ os.map Observation.provider := by
  induction os generalizing seen with
  | nil => simp
  | cons o os ih =>
    simp only [observationsValid, Bool.and_eq_true, Bool.not_eq_true'] at h
    obtain ⟨hn, hsep⟩ := ih h.2
    have nf : o.provider ∉ seen := by simpa using h.1.1.2
    simp only [List.map_cons, List.nodup_cons, List.mem_cons]
    exact ⟨⟨hsep _ List.mem_cons_self, hn⟩, fun a hm => fun
      | Or.inl e => nf (e ▸ hm)
      | Or.inr hmem => hsep a (List.mem_cons_of_mem _ hm) hmem⟩

def values (c : Codec) (obs : List Observation) : List Entry :=
  obs.filterMap (fun o => match o.outcome with
    | .inl v => some ⟨o.provider,c.observationHash {o with signature := []},v,false⟩ | .inr _ => none)

def errorsOf (obs : List Observation) : List ErrorCode :=
  obs.filterMap (fun o => match o.outcome with | .inr e => some e | .inl _ => none)

def finishAggregate (checkedOverflow : Bool) (c : Codec) (f : Feed) (obs : List Observation) :
    Except Err Outcome := do
  let entries := values c obs
  let errors := errorsOf obs
  let count := entries.length + errors.length
  check (count == 0 || errors.length * 10000 ≤ count * f.maxErrorRateBps.toNat)
  if entries.length < f.minSigners.toNat then
    let e ← lookup errors.head? .policy
    check (f.minSigners.toNat ≤ errors.length && errors.all (· == e))
    return .error e
  let first ← lookup entries.head? .closed
  let scale := first.value.scale
  check (entries.all (fun r => r.value.scale == scale))
  let xs := sortedInts (entries.map fun r => r.value.mantissa)
  let center ← medianValue xs
  let cap ← outlierCeiling checkedOverflow f.outliers xs center
  let marked ← entries.mapM fun r => do
    let distance ← deviation checkedOverflow r.value.mantissa center
    return {r with outlier := distance > cap}
  let inliers := sortedInts ((marked.filter (fun r => !r.outlier)).map fun r => r.value.mantissa)
  check (f.minSigners.toNat ≤ inliers.length)
  let amount ← match f.rule with
    | .medianMad _ => medianValue inliers
    | .percentile p => percentileValue inliers p
  let sorted := marked.mergeSort (fun l r => l.provider.id ≤ r.provider.id)
  check (sorted.length ≤ f.maxObservers.toNat)
  check (decide (sorted.map Entry.provider).Nodup)
  return .success ⟨amount,scale⟩ sorted

def aggregateOutcome (checkedOverflow : Bool) (c : Codec) (f : Feed) (k : WindowKey) (obs : List Observation) :
    Except Err Outcome :=
  if k.slot.toNat % f.cadence.val.toNat != 0 then .error .policy
  else if obs.length > f.maxObservers.toNat then .error .policy
  else if observationsValid c f k [] obs then finishAggregate checkedOverflow c f obs
  else .error .policy

/-- Success can never count two observations supplied under the same provider identity. -/
theorem aggregate_distinct {mode c f k obs out} (h : aggregateOutcome mode c f k obs = .ok out) :
    (obs.map Observation.provider).Nodup := by
  unfold aggregateOutcome at h
  split at h
  · cases h
  split at h
  · cases h
  split at h
  · exact (observationsValid_distinct ‹_›).1
  · cases h

end Iroha.Isi.Finance.Oracle.Money
