import Iroha.Isi.Registry.TriggerRegistration
import Iroha.Isi.Registry.MetadataTrigger
import Iroha.Isi.Runtime.TriggerVariants
import Iroha.Isi.Asset.OwnershipTrigger
import Iroha.Isi.Account.CodeInstallTriggers

/-! Who can make the set of triggers larger. Each instruction that stores a trigger, adds repeats, writes
trigger metadata or removes the enabled flag is one constructor of `Grows`, with the committed list, the
block height, whether an enacted Parliament proposal is the cause and the submitting account. Contract
calls, trigger bodies and multisig proposals reach the stores through these same instructions. After
block 1 each of them needs an enacted proposal or an account that the committed list names. -/
namespace Iroha.Isi.Registry.TriggerGrowth
open TriggerPolicy (Registrars)

/-- One successful addition. `Grows p height enacted a` names what the admission check saw. -/
inductive Grows : Registrars → Nat → Bool → AccountId → Prop
  | register {a r} {w w' : World TriggerRegistration.State}
      (h : (TriggerRegistration.register a r).run w = .ok ((),w')) :
      Grows w.fam.registrars w.fam.consentContext.height.toNat false a
  | c10 {e ids a r} {w w' : World Runtime.Triggers.State}
      (h : (Runtime.Triggers.registerC10 e ids a r).run w = .ok ((),w')) :
      Grows w.fam.registrars w.fam.height false a
  | current {e ids a r} {w w' : World Runtime.Triggers.State}
      (h : (Runtime.Triggers.registerCurrent e ids a r).run w = .ok ((),w')) :
      Grows w.fam.registrars w.fam.height false a
  | repeats {a id q} {w w' : World Asset.Repetitions.State}
      (h : (Asset.Repetitions.Mint.exec a id q).run w = .ok ((),w')) :
      Grows w.fam.registrars w.fam.height false a
  | metadata {a id k v} {w w' : World Metadata.Trigger.State}
      (h : (Metadata.Trigger.Set.run a id k v).run w = .ok ((),w')) :
      Grows w.fam.registrars w.fam.ctx.height false a
  /-- Removing the enabled flag can wake a disabled trigger. -/
  | wake {a id} {w w' : World Metadata.Trigger.State}
      (h : (Metadata.Trigger.Remove.run a id "__enabled").run w = .ok ((),w')) :
      Grows w.fam.registrars w.fam.ctx.height false a
  /-- One trigger of a contract manifest. `o.enacted` holds only for a deployment or an activation by an
  enacted Parliament proposal. -/
  | manifest {e l z o addr hash m s d s'}
      (h : Account.Activation.installOne e l z o addr hash m s d = .ok s') :
      Grows s.core.triggers.registrars s.core.triggers.consentContext.height.toNat o.enacted o.who

/-- After block 1, whoever adds or enlarges a trigger is named by the list or acts for an enacted
proposal. A network without the list has no such rule. -/
theorem grows_listed_or_enacted {p height enacted a} (h : Grows p height enacted a) (later : height ≠ 1) :
    enacted = true ∨ p = .absent ∨ ∃ l, p = .listed l ∧ a ∈ l := by
  cases h with
  | register h =>
    exact Or.inr ((TriggerRegistration.register_admitted h).resolve_left fun e => later (by rw [e]; rfl))
  | c10 h => exact Or.inr ((Runtime.Triggers.registerC10_admitted h).resolve_left later)
  | current h => exact Or.inr ((Runtime.Triggers.registerCurrent_admitted h).resolve_left later)
  | repeats h => exact Or.inr ((Asset.Repetitions.Mint.listed h).resolve_left later)
  | metadata h => exact Or.inr ((Metadata.Trigger.Set.admitted _ _ _ _ h).resolve_left later)
  | wake h => exact Or.inr ((Metadata.Trigger.Remove.admitted _ _ h).resolve_left later)
  | manifest h =>
    have hp := TriggerPolicy.admitted_iff.1 (Account.Activation.installOne_admitted h)
    exact hp.resolve_left fun e => later (by rw [beq_iff_eq.1 e]; rfl)

/-- On a network that committed the list, after block 1. -/
theorem grows_listed {p height enacted a} (h : Grows p height enacted a) (later : height ≠ 1)
    (installed : p ≠ .absent) : enacted = true ∨ ∃ l, p = .listed l ∧ a ∈ l :=
  (grows_listed_or_enacted h later).imp_right fun x => x.resolve_left installed

/-- With the empty list or an unreadable value only enacted proposals add triggers after block 1. -/
theorem grows_closed {p height enacted a} (h : Grows p height enacted a) (later : height ≠ 1)
    (closed : p = .listed [] ∨ p = .unreadable) : enacted = true := by
  rcases grows_listed_or_enacted h later with yes | rfl | ⟨l,rfl,mem⟩
  · exact yes
  · simp at closed
  · rcases closed with same | same <;> cases same
    cases mem

end Iroha.Isi.Registry.TriggerGrowth
