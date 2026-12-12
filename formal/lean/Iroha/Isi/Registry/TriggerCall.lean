import Iroha.Isi.Registry.TriggerRemoval

/-! Manual trigger execution through the point at which the synchronous callback is invoked.
Initial admission reads the ID directory. Use-time baseline lookup reads the by-call table
directly. The staged cleanup of a depleted row precedes a refusal and cannot commit through
Prog.run. The callback, subsequent data-trigger traversal and repeat consumption are separate
from this admission program. -/

namespace Iroha.Isi.Registry.TriggerCall
open Metadata (put checks checks_ok checks_within)

structure Detail where
  idFilter : Option Nat
  authorityFilter : Option AccountId
  repeats : Option UInt32
  provedBody : Bool

structure State where
  triggers : Trigger.State
  /-- Decoded fields of the action's retained payload. -/
  detail : Nat → Detail
  /-- None is an absent or incorrectly encoded u64 payload limit. -/
  limit : Option UInt64

def tokens (z : Authz) (a : AccountId) : List Perm :=
  z.direct a ++ (z.roles a).flatMap (fun r => (z.rolePerms r).getD [])

def decoded (name : String) (p : Perm) : Option Nat :=
  if p.name = name then match p.scope with | [id] => some id | _ => none else none

def summary (z : Authz) (a : AccountId) : Permissions.Summary :=
  let ps := tokens z a
  ⟨true, ((ps.filterMap (decoded "CanRegisterTrigger")).eraseDups.map AccountId.mk),
         (ps.filterMap (decoded "CanExecuteTrigger")).eraseDups⟩

def hydrated (t : Permissions.Tables) (z : Authz) (a : AccountId) : Permissions.Summary :=
  (t.cache a).filter (·.hydrated) |>.getD (summary z a)

def action (s : State) (id : Nat) : Option Trigger.Action :=
  match s.triggers.c10 id with
  | some row => if row.kind = .byCall then some row else none
  | none => s.triggers.rows .byCall id

def initialGuards (a : AccountId) (id : Nat) (w : World State) :=
  Metadata.ownerOrToken (Trigger.initial w.fam.triggers) (Trigger.owner w.fam.triggers id) a
    ⟨"CanExecuteTrigger", [id]⟩ w

def runtimeGuards (a : AccountId) (id : Nat) (w : World State) : Metadata.Guards :=
  match action w.fam id with
  | none => [(false,.notFound)]
  | some row =>
    let detail := w.fam.detail row.payload
    let granted := (hydrated w.fam.triggers.permissions w.authz a).executeTriggers.contains id
    let filterAuthority := if granted then row.owner else a
    [(row.enabled.read,.notFound), (detail.repeats != some 0,.notFound),
     (detail.idFilter.all (· == id) && detail.authorityFilter.all (· == filterAuthority),.policy),
     (row.owner == a || granted,.unauthorized),
     (!((w.fam.triggers.c10 id).isSome && detail.provedBody),.policy)]

/-- Arguments are the UTF-8 projection from Json::as_ref, which omits outer string quotes. -/
def guards (a : AccountId) (id : Nat) (args : String) (w : World State) :=
  initialGuards a id w ++
    [(decide (args.utf8ByteSize ≤ (w.fam.limit.map UInt64.toNat).getD 1048576), Err.policy)] ++
    runtimeGuards a id w

def beforeBody (a : AccountId) (id : Nat) (w : World State) : State :=
  let t := w.fam.triggers
  let perms := t.permissions
  { w.fam with triggers := {t with
      permissions := {perms with cache := put perms.cache a (some (hydrated perms w.authz a))}
      c10Execution := t.c10Execution || (t.c10 id).isSome } }

def admit (a : AccountId) (id : Nat) (args : String) : Prog State Unit :=
  Metadata.update (guards a id args) (beforeBody a id)

theorem admit_ok (a : AccountId) (id : Nat) (args : String) (w w' : World State) :
    (admit a id args).run w = .ok ((),w') ↔
      (∀ g ∈ guards a id args w, g.1 = true) ∧ w' = {w with fam := beforeBody a id w} :=
  Metadata.update_ok .. 

theorem admit_within (a : AccountId) (id : Nat) (args : String) :
    (admit a id args).Within Effects.tables := Metadata.update_within _ _

theorem authority {a id args w w'} (h : (admit a id args).run w = .ok ((),w')) :
    Trigger.initial w.fam.triggers = true ∨ Trigger.owner w.fam.triggers id = some a ∨
    w.ledger.account a = true ∧ w.authz.holds a ⟨"CanExecuteTrigger",[id]⟩ = true := by
  have gs := ((admit_ok ..).1 h).1
  apply Metadata.ownerOrToken_authority
  intro g hg
  exact gs g (by simp [guards, hg, initialGuards] at *)

/-- The use-time authority test still runs during genesis, independently of Initial admission. -/
theorem use_time_authority {a id args w w'} (h : (admit a id args).run w = .ok ((),w')) :
    ∃ row, action w.fam id = some row ∧ row.enabled.read = true ∧
      (w.fam.detail row.payload).repeats ≠ some 0 ∧
      (row.owner = a ∨ id ∈ (hydrated w.fam.triggers.permissions w.authz a).executeTriggers) := by
  have gs := ((admit_ok ..).1 h).1
  cases ha : action w.fam id with
  | none => exact False.elim (Bool.noConfusion (gs (false,.notFound) (by simp [guards, runtimeGuards, ha])))
  | some r =>
    have rt : ∀ g ∈ runtimeGuards a id w, g.1 = true :=
      fun g hg => gs g (by simp [guards, hg])
    simp only [runtimeGuards, ha, List.forall_mem_cons, List.not_mem_nil, false_implies,
      implies_true, and_true, bne_iff_ne, Bool.or_eq_true, beq_iff_eq, List.contains_iff_mem] at rt
    exact ⟨r,rfl,rt.1,rt.2.1,rt.2.2.2.1⟩

theorem hydrated_exact {z : Authz} {a : AccountId} {id : Nat} :
    id ∈ (summary z a).executeTriggers ↔ z.holds a ⟨"CanExecuteTrigger",[id]⟩ = true := by
  have decode_iff (p : Perm) : decoded "CanExecuteTrigger" p = some id ↔
      p = ⟨"CanExecuteTrigger",[id]⟩ := by
    rcases p with ⟨name,scope⟩
    by_cases hn : name = "CanExecuteTrigger"
    · subst name
      cases scope with
      | nil => simp [decoded]
      | cons x xs => cases xs <;> simp [decoded]
    · simp [decoded, hn]
  simp only [summary, List.mem_eraseDups, List.mem_filterMap, decode_iff, exists_eq_right,
    tokens, List.mem_append, List.mem_flatMap, Authz.holds, Bool.or_eq_true,
    List.contains_iff_mem, List.any_eq_true]
  constructor <;> rintro (hd | ⟨r,hr,hp⟩)
  · exact Or.inl hd
  · apply Or.inr; exact ⟨r,hr,by cases he : z.rolePerms r <;> simpa [he] using hp⟩
  · exact Or.inl hd
  · apply Or.inr; exact ⟨r,hr,by cases he : z.rolePerms r <;> simpa [he] using hp⟩

end Iroha.Isi.Registry.TriggerCall
