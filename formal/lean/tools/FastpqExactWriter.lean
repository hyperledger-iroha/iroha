import FastpqEffectJournal

/-! `bounded_canonical_digest` and the checked length loops in
`public_transfer_statement/execution_effect.rs`. The domain is written
before the counter starts. Each successful HashWriter write consumes the
whole slice. No digest escapes an error in the closure. The outer
serializer's choice of chunks is independent of the length measurement. -/
namespace Fastpq.Security.ExactWriter
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open PaymentDigest (payment)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

inductive Stop
  | overflow
  | limit
  | short
  | codec
  deriving DecidableEq

def advance (cap n k : Nat) : Except Stop Nat :=
  if n+k ≥ 2^64 then .error .overflow else
  if n+k > cap then .error .limit else .ok (n+k)

theorem step {cap n k r} : advance cap n k = .ok r ↔
    r = n+k ∧ r < 2^64 ∧ r ≤ cap := by
  unfold advance
  split <;> try split
  all_goals simp only [Except.ok.injEq,reduceCtorEq,false_iff];omega

theorem overflow {cap n k} (bad : 2^64 ≤ n+k) :
    advance cap n k = .error .overflow := by simp [advance,bad]

theorem exceeded {cap n k} (fit : n+k < 2^64) (bad : cap < n+k) :
    advance cap n k = .error .limit := by simp [advance,Nat.not_le_of_lt fit,bad]

/-- The preflight loops check after each addition, including a zero
length field. No check runs for an empty loop. -/
def scan (cap : Nat) : Nat → List Nat → Except Stop Nat
  | n,[] => .ok n
  | n,k::ks => match advance cap n k with
    | .error failure => .error failure
    | .ok next => scan cap next ks

theorem scanned {cap n ks r} : scan cap n ks = .ok r ↔
    r = n+ks.sum ∧ (ks = [] ∨ r < 2^64 ∧ r ≤ cap) := by
  induction ks generalizing n with
  | nil => simp [scan,eq_comm]
  | cons k ks ih =>
    rw [scan,List.sum_cons]
    cases a : advance cap n k with
    | error e =>
      have cannot : ¬ (n+k < 2^64 ∧ n+k ≤ cap) := by
        intro good
        have ok : advance cap n k = .ok (n+k) := step.mpr ⟨rfl,good⟩
        rw [a] at ok
        contradiction
      simp only [reduceCtorEq,false_or,false_iff]
      omega
    | ok next =>
      have moment := step.mp a
      rw [ih]
      simp only [reduceCtorEq,false_or]
      constructor
      · rintro ⟨rfl,bound⟩
        rcases bound with rfl|bound
        · simp only [List.sum_nil];omega
        · omega
      · rintro ⟨eq,bound⟩
        exact ⟨by omega,.inr bound⟩

theorem split (cap n : Nat) (xs ys : List Nat) :
    scan cap n (xs ++ ys) = match scan cap n xs with
      | .error failure => .error failure
      | .ok next => scan cap next ys := by
  induction xs generalizing n with
  | nil => rfl
  | cons k ks ih =>
    simp only [List.cons_append,scan]
    cases advance cap n k <;> simp only [ih]

theorem write_all {α} (c : HashWriter.Core α) (s : HashWriter.State α) (bs : Bytes)
    {cap n next} (ok : advance cap n bs.length = .ok next) :
    next = n + (HashWriter.write c s bs).2 ∧ next ≤ cap ∧
    HashWriter.flush (HashWriter.write c s bs).1 = HashWriter.update c s bs :=
  ⟨by rw [(HashWriter.write_full c s bs).1];exact (step.mp ok).1,
    (step.mp ok).2.2,(HashWriter.write_full c s bs).2⟩

def finish (expected : Nat) (chunks : List Bytes) (status : Except Stop Unit) :
    Except Stop Unit :=
  match scan expected 0 (chunks.map List.length) with
  | .error reason => .error reason
  | .ok n => match status with
    | .error err => .error err
    | .ok () => if n = expected then .ok () else .error .short

theorem exact_length {expected chunks status} (fits : expected < 2^64) :
    finish expected chunks status = .ok () ↔
      status = .ok () ∧ chunks.flatten.length = expected := by
  have eq : chunks.flatten.length = (chunks.map List.length).sum := by
    simp [List.length_flatten]
  constructor
  · intro ok
    unfold finish at ok
    split at ok
    · contradiction
    rename_i n pass
    have count := (scanned.mp pass).1
    split at ok
    · contradiction
    split at ok
    · exact ⟨rfl,by omega⟩
    · contradiction
  · rintro ⟨rfl,len⟩
    have scanOK : scan expected 0 (chunks.map List.length) = .ok expected :=
      scanned.mpr ⟨by omega,.inr ⟨fits,Nat.le_refl _⟩⟩
    simp [finish,scanOK]

def stream (domain : Bytes) (cap expected : Nat) (chunks : List Bytes)
    (status : Except Stop Unit) : Except Stop (Hash × Nat) :=
  if expected ≥ 2^64 then .error .overflow else
  if expected > cap then .error .limit else
    match HashWriter.newFromWriter payment (domain::chunks) (finish expected chunks status) with
    | .error e => .error e
    | .ok hash => .ok (hash,expected)

theorem complete {domain cap expected chunks status result} :
    stream domain cap expected chunks status = .ok result ↔
      expected < 2^64 ∧ expected ≤ cap ∧ status = .ok () ∧ chunks.flatten.length = expected ∧
      result = (HashWriter.new payment (domain ++ chunks.flatten),expected) := by
  unfold stream
  by_cases fit : expected < 2^64
  · by_cases limit : expected ≤ cap
    · simp only [Nat.not_le_of_lt fit,Nat.not_lt_of_le limit,↓reduceIte,fit,limit,true_and]
      rw [← and_assoc,← exact_length fit]
      cases done : finish expected chunks status with
      | error e => simp [HashWriter.writer_refusal]
      | ok x => cases x; simp [HashWriter.writer_success,eq_comm]
    · simp [Nat.not_le_of_lt fit,limit,Nat.lt_of_not_ge limit]
  · simp [fit,Nat.le_of_not_gt fit]

theorem refused {domain cap expected chunks status reason}
    (fit : expected < 2^64) (limit : expected ≤ cap)
    (stop : finish expected chunks status = .error reason) :
    stream domain cap expected chunks status = .error reason := by
  simp [stream,Nat.not_le_of_lt fit,Nat.not_lt_of_le limit,stop,HashWriter.writer_refusal]

def bounded (domain frame : Bytes) (maxBytes : Nat) : Option (Hash × Nat) :=
  (stream domain maxBytes frame.length [frame] (.ok ())).toOption

theorem bounded_iff {domain frame cap result} :
    bounded domain frame cap = some result ↔ frame.length < 2^64 ∧ frame.length ≤ cap ∧
    result = (HashWriter.new payment (domain ++ frame),frame.length) := by
  have eq (x : Except Stop (Hash × Nat)) : x.toOption = some result ↔ x = .ok result := by
    cases x <;> simp [Except.toOption]
  rw [bounded,eq,complete]
  simp

theorem independent {domain raw cap chunks} (agree : List.flatten chunks = raw) :
    (stream domain cap raw.length chunks (.ok ())).toOption = bounded domain raw cap := by
  apply Option.ext
  intro v
  have eq (x : Except Stop (Hash × Nat)) : x.toOption = some v ↔ x = .ok v := by
    cases x <;> simp [Except.toOption]
  rw [eq,complete,bounded_iff,agree]
  simp

end Fastpq.Security.ExactWriter
