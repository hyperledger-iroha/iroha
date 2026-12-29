import FastpqDeployFrame

/-! Norito exact-slice comparison on a 64-bit target. The input trace
records each write, including any partial output before a serializer
error. All writes report full consumption. A mismatch takes precedence
over that error. Running out of source bytes alone does not.

TODO: derive the serializer's actual chunk trace, the borrowed memory
and evidence for skipped spans from the native encoder. -/

-- Rust: crates/norito/src/core/encode_writers.rs::pub(crate) struct ExactSliceWriter<'a>
-- Rust: crates/norito/src/core/encode_writers.rs::pub(crate) fn finish_exact(
-- Rust: crates/norito/src/core/encode_writers.rs::pub(super) fn skip_matched(
-- Rust: crates/norito/src/core/encode_writers.rs::pub(super) fn compare(
-- Rust: crates/norito/src/core/encode_writers.rs::impl Write for ExactSliceWriter<'_>
namespace Fastpq.Security.DeploySink
open NoritoProof (Bytes)
open DeployFrame (matchesAll)
set_option maxHeartbeats 300000
set_option maxRecDepth 8192

structure State where
  offset : Nat
  mismatched : Bool
  deriving DecidableEq

def initial : State := ⟨0,false⟩

def remaining (wire : Bytes) (s : State) := wire.drop s.offset

def mark (s : State) : State := { s with mismatched := true }

/-- A failed skip saturates the offset even on arithmetic overflow. -/
def skip (wire : Bytes) (s : State) (len : Nat) : State :=
  let stop := s.offset + len
  if stop < 2^64 ∧ stop ≤ wire.length then ⟨stop,s.mismatched⟩
  else ⟨wire.length,true⟩

/-- A failed checked addition in compare leaves the offset unchanged.
A failed subslice selection saturates it instead. -/
def compare (wire : Bytes) (s : State) (b : Bytes) : State :=
  let stop := s.offset + b.length
  if stop < 2^64 then
    if stop ≤ wire.length then
      ⟨stop,s.mismatched || decide ((remaining wire s).take b.length ≠ b)⟩
    else ⟨wire.length,true⟩
  else mark s

def write (wire : Bytes) (s : State) (b : Bytes) : State × Nat :=
  (compare wire s b,b.length)

def run (wire : Bytes) : State → List Bytes → State
  | s, [] => s
  | s, b::bs => run wire (write wire s b).1 bs

def complete (wire : Bytes) (s : State) : Bool :=
  !s.mismatched && decide (s.offset = wire.length)

variable {ε : Type}

/-- The caller supplies the Error::NonCanonicalEncoding constructor. -/
def finish (bad : ε) (wire : Bytes) (s : State) (encoded : Except ε Unit) : Except ε Unit :=
  if s.mismatched then .error bad
  else match encoded with
    | .error err => .error err
    | .ok _ => if complete wire s then .ok () else .error bad

variable {wire b : Bytes} {s : State} {writes : List Bytes}

theorem overflow (full : 2^64 ≤ s.offset + b.length) :
    write wire s b = (mark s,b.length) ∧ skip wire s b.length = ⟨wire.length,true⟩ := by
  simp [write,compare,skip,Nat.not_lt.mpr full]

theorem overrun (wide : s.offset+b.length < 2^64) (past : wire.length < s.offset+b.length) :
    write wire s b = (⟨wire.length,true⟩,b.length) ∧
    skip wire s b.length = ⟨wire.length,true⟩ := by
  simp [write,compare,skip,wide,Nat.not_le.mpr past]

theorem bounded (lo : s.offset ≤ wire.length) :
    (write wire s b).1.offset ≤ wire.length := by
  simp only [write,compare,mark]
  split
  · split
    · assumption
    · exact Nat.le_refl _
  · exact lo

theorem within (lo : s.offset ≤ wire.length) :
    (run wire s writes).offset ≤ wire.length := by
  induction writes generalizing s with
  | nil => exact lo
  | cons b bs ih => exact ih (bounded lo)

theorem sticky (seen : s.mismatched = true) :
    (run wire s writes).mismatched = true := by
  induction writes generalizing s with
  | nil => exact seen
  | cons b bs ih =>
    rw [run]
    apply ih
    simp only [write,compare,mark,seen,Bool.true_or]
    split
    · split <;> rfl
    · rfl

theorem marked (bad : ε) (encoded : Except ε Unit) :
    finish bad wire (run wire (mark s) writes) encoded = .error bad := by
  unfold finish
  rw [sticky (s := mark s) rfl]
  rfl

theorem splitBytes (rest b tail : Bytes) :
    rest.take b.length = b ∧ rest.drop b.length = tail ↔ rest = b ++ tail := by
  constructor
  · rintro ⟨a,c⟩
    exact (List.take_append_drop b.length rest).symm.trans (congr (congrArg List.append a) c)
  · rintro rfl
    exact ⟨List.take_left,List.drop_left⟩

theorem skipExact (small : wire.length < 2^64) (lo : s.offset ≤ wire.length)
    {tail : Bytes} (matchBytes : remaining wire s = b ++ tail) :
    skip wire s b.length = (write wire s b).1 := by
  have size := congrArg List.length matchBytes
  simp only [remaining,List.length_drop,List.length_append] at size
  have fits : s.offset + b.length ≤ wire.length := by omega
  have eq := ((splitBytes ..).mpr matchBytes).1
  simp [skip,write,compare,fits,Nat.lt_of_le_of_lt fits small,eq]

theorem consumed (small : wire.length < 2^64) (lo : s.offset ≤ wire.length) (tail : Bytes) :
    (write wire s b).1.mismatched = false ∧ remaining wire (write wire s b).1 = tail ↔
    s.mismatched = false ∧ remaining wire s = b ++ tail := by
  by_cases fits : s.offset + b.length ≤ wire.length
  · simp only [write,compare,fits,Nat.lt_of_le_of_lt fits small,↓reduceIte,
      Bool.or_eq_false_iff,decide_eq_false_iff_not,ne_eq,Classical.not_not,and_assoc]
    rw [← splitBytes]
    simp only [remaining,List.drop_drop]
  · have no : remaining wire s ≠ b ++ tail := by
      intro eq
      have len := congrArg List.length eq
      simp only [remaining,List.length_drop,List.length_append] at len
      omega
    by_cases full : s.offset + b.length < 2^64 <;> simp [write,compare,mark,full,fits,no]

theorem chunks (small : wire.length < 2^64) (lo : s.offset ≤ wire.length) (tail : Bytes) :
    (run wire s writes).mismatched = false ∧ remaining wire (run wire s writes) = tail ↔
      s.mismatched = false ∧ remaining wire s = writes.flatten ++ tail := by
  induction writes generalizing s with
  | nil => simp [run]
  | cons b bs ih =>
    rw [run,ih (bounded lo),consumed small lo,List.flatten_cons,List.append_assoc]

theorem prefixSoFar (small : wire.length < 2^64) (writes : List Bytes) :
    (run wire initial writes).mismatched = false ↔ ∃ tail, wire = writes.flatten ++ tail := by
  have lo : initial.offset ≤ wire.length := Nat.zero_le _
  constructor
  · intro clean
    have eq := (chunks (writes := writes) small lo _).mp ⟨clean,rfl⟩
    exact ⟨_,eq.2⟩
  · rintro ⟨tail,eq⟩
    exact ((chunks small lo tail).mpr ⟨rfl,eq⟩).1

theorem exactBytes (small : wire.length < 2^64) (writes : List Bytes) :
    complete wire (run wire initial writes) = true ↔ matchesAll writes wire = true := by
  have lo : initial.offset ≤ wire.length := Nat.zero_le _
  have eq := chunks (writes := writes) small lo []
  rw [DeployFrame.allBytes]
  simp only [complete,Bool.and_eq_true,Bool.not_eq_true',decide_eq_true_eq]
  constructor
  · rintro ⟨clean,endAt⟩
    have empty : remaining wire (run wire initial writes) = [] := by
      rw [remaining,endAt,List.drop_length]
    simpa only [remaining,initial,List.drop_zero,List.append_nil] using (eq.mp ⟨clean,empty⟩).2
  · intro same
    obtain ⟨clean,empty⟩ := eq.mpr ⟨rfl,by simpa [remaining,initial] using same⟩
    have len := congrArg List.length empty
    simp only [remaining,List.length_drop,List.length_nil] at len
    have bound := within (writes := writes) lo
    exact ⟨clean,by omega⟩

theorem success (bad : ε) (small : wire.length < 2^64) (writes : List Bytes)
    (encoded : Except ε Unit) :
    finish bad wire (run wire initial writes) encoded = .ok () ↔
      encoded = .ok () ∧ matchesAll writes wire = true := by
  rw [← exactBytes small]
  cases encoded with
  | error e => simp [finish]; split <;> simp
  | ok u =>
    cases u
    cases clean : (run wire initial writes).mismatched <;> simp [finish,complete,clean]

/-- A reported serializer error survives an incomplete prefix. Any earlier
overflow, overrun or byte mismatch wins, even if the output is also short. -/
theorem failure (bad err : ε) (small : wire.length < 2^64) (writes : List Bytes) :
    finish bad wire (run wire initial writes) (.error err) =
      if wire.take writes.flatten.length = writes.flatten then .error err else .error bad := by
  have exactPrefix : (run wire initial writes).mismatched = false ↔
      wire.take writes.flatten.length = writes.flatten := by
    rw [prefixSoFar small]
    constructor
    · rintro ⟨tail,eq⟩
      exact ((splitBytes ..).mpr eq).1
    · intro same
      exact ⟨_,(splitBytes ..).mp ⟨same,rfl⟩⟩
  unfold finish
  simp only [← exactPrefix]
  cases (run wire initial writes).mismatched <;> rfl

theorem short (bad : ε) (small : wire.length < 2^64) (writes : List Bytes)
    (fewer : writes.flatten.length < wire.length) :
    finish bad wire (run wire initial writes) (.ok ()) = .error bad := by
  have miss : complete wire (run wire initial writes) ≠ true := by
    intro ok
    have same := (DeployFrame.allBytes ..).mp ((exactBytes small _).mp ok)
    rw [same] at fewer
    exact Nat.lt_irrefl _ fewer
  cases hm : (run wire initial writes).mismatched <;> simp [finish,hm,miss]

theorem frame (bad : ε) (small : wire.length < 2^64)
    (p : DeployFrame.Parts) (s : DeployFrame.Split) (xs : List Bytes) (encoded : Except ε Unit) :
    finish bad wire (run wire initial (DeployFrame.writes p s xs)) encoded = .ok () ↔
      encoded = .ok () ∧ wire = DeployFrame.frame p xs := by
  rw [success bad small,DeployFrame.streamed]

#print axioms overflow
#print axioms overrun
#print axioms bounded
#print axioms within
#print axioms sticky
#print axioms marked
#print axioms splitBytes
#print axioms skipExact
#print axioms consumed
#print axioms chunks
#print axioms prefixSoFar
#print axioms exactBytes
#print axioms success
#print axioms failure
#print axioms short
#print axioms frame
end Fastpq.Security.DeploySink
