import Sumeragi.VoteExchange
import Sumeragi.VotePreimage
import Sumeragi.IngressQuorum

/-! Interpret the receiver's opaque identities with complete signing bytes.
Equality of signing fields is proved here. `Original` is the idealised oracle
premise, kept as a reference point; the premise the agreement theorems use is
`VoteOrigin.HonestOrigin`: unforgeability of uncompromised committee keys over
the verification events a receiver reached. -/
namespace Sumeragi.VoteAuthentication
open VotePreimage (Hash32)

/-- Injective identity for an entire byte string, including its length. -/
def byteIdentity : List UInt8 → Nat
  | [] => 0
  | b :: bs => byteIdentity bs * 256 + b.toNat + 1

theorem byteIdentity_injective {a b : List UInt8} (eq : byteIdentity a = byteIdentity b) : a = b := by
  induction a generalizing b with
  | nil => cases b <;> simp_all [byteIdentity]
  | cons x xs ih =>
    cases b with
    | nil => simp [byteIdentity] at eq
    | cons y ys =>
      simp only [byteIdentity] at eq
      have bx := x.toNat_lt
      have by' := y.toNat_lt
      have same : x.toNat = y.toNat := by omega
      exact List.cons.injEq .. |>.mpr ⟨UInt8.toNat_inj.mp same, ih (by omega)⟩

def project (v : VotePreimage.Fields) : VotePool.Fields :=
  ⟨v.kind,byteIdentity v.instanceId.toList,byteIdentity (VotePreimage.be64 v.epoch ++ v.epochContext.toList),v.height,v.view,
    ⟨byteIdentity v.blockHash.toList,byteIdentity v.result.toList⟩⟩

theorem project_injective {a b : VotePreimage.Fields} (eq : project a = project b) : a = b := by
  simp only [project,VotePool.Fields.mk.injEq,Value.mk.injEq] at eq
  obtain ⟨kind,inst,epoch,height,view,block,result⟩ := eq
  obtain ⟨ep,ctx⟩ := List.append_inj (byteIdentity_injective epoch) (by simp [VotePreimage.be64_length])
  exact VotePreimage.Fields.ext kind (Vector.toList_inj.mp (byteIdentity_injective inst))
    (VotePreimage.be64_eq_iff.mp ep) (Vector.toList_inj.mp ctx) height view
    (Vector.toList_inj.mp (byteIdentity_injective block)) (Vector.toList_inj.mp (byteIdentity_injective result))

/-- At the byte/identity interface Rust already holds these concrete fields.
Only representable abstract inputs have a concrete packet. -/
private noncomputable def concrete (v : VotePool.Fields) : Option VotePreimage.Fields := by
  classical
  exact if h : ∃ f, project f = v then some h.choose else none

private theorem concrete_iff {v f} : concrete v = some f ↔ project f = v := by
  classical
  unfold concrete
  split
  · rename_i h
    constructor
    · intro equal
      exact Option.some.inj equal ▸ h.choose_spec
    · intro same
      exact congrArg some (project_injective (h.choose_spec.trans same.symm))
  · grind

abbrev Backend := Nat → List UInt8 → Nat → Bool
abbrev Log := Nat → Nat → Option (VotePreimage.Fields × Nat)

noncomputable def verify (backend : Backend) (key : Nat) (v : VotePool.Fields) (sig : Nat) : Bool :=
  (concrete v).any (fun fields => backend key (VotePreimage.encode fields) sig)

theorem verify_project (backend : Backend) (key : Nat) (v : VotePreimage.Fields) (sig : Nat) :
    verify backend key (project v) sig = backend key (VotePreimage.encode v) sig := by
  simp [verify,concrete_iff.mpr (rfl : project v = project v)]

/-- The idealised oracle premise: every accepted triple is an original signing.
A complete verifier makes it inconsistent with `Recorded` and `HonestRules`
(`VoteOrigin.original_inconsistent`); it implies `VoteOrigin.HonestOrigin`. -/
def Original (backend : Backend) (log : Log) : Prop :=
  ∀ key bytes sig, backend key bytes sig = true →
    ∃ t original, log key t = some (original,sig) ∧ VotePreimage.encode original = bytes

def Recorded {c : Committee} (h : History c) (d : VotePoolAgreement.Domain) (log : Log) : Prop :=
  ∀ key t f sig, log key t = some (f,sig) → d.matches (project f) →
    h.events key t = VotePoolAgreement.event (project f)

def domain (r : ReceivedQuorum.Receiver) : VotePoolAgreement.Domain :=
  ⟨r.config.instanceId,r.config.epoch,r.core.height⟩

end Sumeragi.VoteAuthentication
