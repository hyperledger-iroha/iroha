import FastpqDeployNormalWire
import FastpqExactWriter

/-! The top-level exact-length scopes of the streaming encoder. A field
measurement can fail before its prefix. Once measured, writes have a
fresh relative offset and a sticky bound. An error discards the writer.
The error names below distinguish stages, not Rust enum discriminants. -/
namespace Fastpq.Security.PayloadStream
open NoritoProof (Bytes)
open ExactWriter (Stop)
set_option maxHeartbeats 640000

/-- A field at the boundary of the measured child serializer. -/
structure Child where
  measure : Except Stop Nat
  writes : List Bytes
  status : Except Stop Unit

def accept (c : Child) : Except Stop Nat :=
  match c.measure with
  | .error e => .error e
  | .ok n =>
    if n < 2^64 then
      match ExactWriter.finish n c.writes c.status with
      | .error e => .error e
      | .ok () => .ok n
    else .error .overflow

theorem accepted {c : Child} {n : Nat} :
    accept c = .ok n ↔ c.measure = .ok n ∧ n < 2^64 ∧
    c.status = .ok () ∧ c.writes.flatten.length = n := by
  unfold accept
  cases measured : c.measure with
  | error e => simp
  | ok m =>
    by_cases fits : m < 2^64
    · simp only [fits,↓reduceIte,Except.ok.injEq]
      have exactLen := ExactWriter.exact_length (chunks:=c.writes) (status:=c.status) fits
      cases finished : ExactWriter.finish m c.writes c.status with
      | error e =>
        rw [finished] at exactLen
        constructor
        · intro bad;contradiction
        · rintro ⟨rfl,_,h⟩
          cases exactLen.mpr h
      | ok u =>
        cases u
        rw [finished] at exactLen
        exact ⟨fun eq => by cases Except.ok.inj eq;exact ⟨rfl,fits,exactLen.mp rfl⟩,
          fun h => congrArg Except.ok h.1⟩
    · simp only [fits,↓reduceIte,Except.ok.injEq]
      constructor
      · intro bad;contradiction
      · rintro ⟨rfl,h,_⟩
        exact False.elim (fits h)

/-- Every list of proposed cut sizes is allowed. Oversize cuts consume
the remaining bytes. Zero sizes and an empty last write are harmless. -/
def fragment : List Nat → Bytes → List Bytes
  | [], bs => [bs]
  | n::ns, bs => bs.take n :: fragment ns (bs.drop n)

theorem joined (sizes : List Nat) (bs : Bytes) : (fragment sizes bs).flatten = bs := by
  induction sizes generalizing bs with
  | nil => simp [fragment]
  | cons n ns ih => rw [fragment,List.flatten_cons,ih,List.take_append_drop]

def measuredChild (sizes : List Nat) (bs : Bytes) : Child :=
  ⟨.ok bs.length,fragment sizes bs,.ok ()⟩

theorem measured_ok (sizes : List Nat) {bs : Bytes} (fits : bs.length < 2^64) :
    accept (measuredChild sizes bs) = .ok bs.length :=
  accepted.mpr ⟨rfl,fits,rfl,congrArg List.length (joined ..)⟩

#print axioms accepted
#print axioms joined
#print axioms measured_ok
end Fastpq.Security.PayloadStream
