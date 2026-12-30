import Iroha.Isi.Registry.TriggerRegistrationState

/-! Exact agreement between a freshly built registration index and the direct/inherited grants. -/
namespace Iroha.Isi.Registry.TriggerRegistration

theorem fresh_right {z : Authz} {a o : AccountId} :
    o ∈ (TriggerCall.summary z a).registerAuthorities ↔
    z.holds a ⟨"CanRegisterTrigger",[o.id]⟩ = true := by
  rcases o with ⟨id⟩
  have decode_iff (p : Perm) : TriggerCall.decoded "CanRegisterTrigger" p = some id ↔
      p = ⟨"CanRegisterTrigger",[id]⟩ := by
    rcases p with ⟨name,scope⟩
    by_cases hn : name = "CanRegisterTrigger"
    · subst name
      cases scope with
      | nil => simp [TriggerCall.decoded]
      | cons x xs => cases xs <;> simp [TriggerCall.decoded]
    · simp [TriggerCall.decoded,hn]
  simp only [TriggerCall.summary, List.mem_map, AccountId.mk.injEq, exists_eq_right,
    List.mem_eraseDups, List.mem_filterMap, decode_iff, TriggerCall.tokens,
    List.mem_append, List.mem_flatMap, Authz.holds, Bool.or_eq_true,
    List.contains_iff_mem, List.any_eq_true]
  constructor <;> rintro (hd | ⟨r,hr,hp⟩)
  · exact Or.inl hd
  · exact Or.inr ⟨r,hr,by cases he : z.rolePerms r <;> simp_all⟩
  · exact Or.inl hd
  · exact Or.inr ⟨r,hr,by cases he : z.rolePerms r <;> simp_all⟩

/-- The cache invariant only constrains previously hydrated entries. -/
def CacheSound (w : World State) : Prop :=
  ∀ a c, w.fam.permissions.cache a = some c → c.hydrated = true → ∀ o,
    o ∈ c.registerAuthorities ↔ w.authz.holds a ⟨"CanRegisterTrigger",[o.id]⟩ = true

theorem summary_right (w : World State) (sound : CacheSound w) (a o : AccountId) :
    o ∈ (summary w a).registerAuthorities ↔
    w.authz.holds a ⟨"CanRegisterTrigger",[o.id]⟩ = true := by
  cases hm : w.fam.permissions.cache a with
  | none => simpa [summary,TriggerCall.hydrated,hm] using (fresh_right (z := w.authz) (a := a) (o := o))
  | some c =>
    cases hc : c.hydrated with
    | false => simpa [summary,TriggerCall.hydrated,Option.filter,hm,hc] using (fresh_right (z := w.authz) (a := a) (o := o))
    | true => simpa [summary,TriggerCall.hydrated,Option.filter,hm,hc] using sound a c hm hc o

end Iroha.Isi.Registry.TriggerRegistration
