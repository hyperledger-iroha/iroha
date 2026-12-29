import FastpqResolvedAuthority

/-! Authority over the selected holding. The ordered call trace records the
actual debit principal, key and read phase, including the first refusal.
`ResolvedAuthority.current` computes the route before these extra checks.
The ambient path retains a key only when no account was created. Its
permission reads then come from the original world. All other paths use
fresh reads, with no equality required between the two permission worlds.
The call trace conditions on successful destination resolution, specification
and transfer policy checks between final source resolution and settlement.
TODO: connect the read-only frame and the Rust call sites to native execution. -/

-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn authority_policy(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan

namespace Fastpq.Security.RoutedDebit
open TransferPolicy (Asset World Allowed)
open ResolvedAuthority

structure Call where
  actor : Nat
  key : Asset
  post : Bool
  deriving DecidableEq

abbrev Result := Option Asset × List Call

def principal (e : Entry) : Option Nat :=
  match e.check with
  | some (.exactUser actor) => some actor
  | _ => none

/-- A typed debit is checked in the caller. A direct user is checked inside
prepare, after its common and route checks. A failed resolution makes no call. -/
def initialCalls (l : Leg) (e : Entry) : List Call :=
  let early := match e with
    | .typed _ => true
    | _ => ready l
  if early then
    match principal e, resolve l.ctx.snapshot l.ctx.event none with
    | some a, some k => [⟨a,k,false⟩]
    | _, _ => []
  else []

private def guardKey (w : World) (actor : Option Nat) (k : Asset)
    (post : Bool) (next : Unit → Result) : Result :=
  match actor with
  | none => next ()
  | some a =>
    let call := Call.mk a k post
    if TransferPolicy.check w a k then
      let rest := next ()
      (rest.1,call :: rest.2)
    else (none,[call])

def changed (cached : Option Asset) (k : Asset) (e : Entry) : Option Nat :=
  match cached with
  | some old => if old = k then none else principal e
  | none => none

private def afterAdmission (l : Leg) (e : Entry) (post : World) (k : Asset) : Result :=
  match l.admit k with
  | none => (none,[])
  | some created =>
    let cache := retain l.mode created k
    match finish l cache with
    | none => (none,[])
    | some dst => guardKey post (if cache.isSome then none else principal e) dst true
        (fun _ => (some dst,[]))

private def beforeAdmission (l : Leg) (e : Entry) (post : World)
    (cached : Option Asset) : Result :=
  match initialHint l with
  | none => (none,[])
  | some h =>
    match select l.ctx.snapshot l.ctx.event h cached with
    | none => (none,[])
    | some k => guardKey l.ctx.permissions (changed cached k e) k false
        (fun _ => afterAdmission l e post k)

def run (l : Leg) (e : Entry) (post : World) : Result :=
  let calls := initialCalls l e
  match beginLeg l.ctx (ready l) e with
  | none => (none,calls)
  | some cached =>
    let rest := beforeAdmission l e post cached
    (rest.1,calls ++ rest.2)

def Pass (w : World) (actor : Option Nat) (k : Asset) : Prop :=
  ∀ a, actor = some a → Allowed w a k

private theorem guard_iff (w : World) (actor : Option Nat) (k : Asset) (post : Bool)
    (next : Unit → Result) (final : Asset) :
    (guardKey w actor k post next).1 = some final ↔
    Pass w actor k ∧ (next ()).1 = some final := by
  cases actor with
  | none => simp [guardKey,Pass]
  | some a =>
    cases h : TransferPolicy.check w a k <;>
      simp [guardKey,Pass,← TransferPolicy.check_iff,h]

private theorem after_iff (l : Leg) (e : Entry) (post : World) (k final : Asset) :
    (afterAdmission l e post k).1 = some final ↔
      ∃ created, l.admit k = some created ∧
        finish l (retain l.mode created k) = some final ∧
        Pass post (if (retain l.mode created k).isSome then none else principal e) final := by
  cases a : l.admit k with
  | none => simp [afterAdmission,a]
  | some created =>
    cases f : finish l (retain l.mode created k) with
    | none => simp [afterAdmission,a,f]
    | some dst =>
      simp [afterAdmission,a,f,guard_iff]
      constructor
      · rintro ⟨p,rfl⟩
        exact ⟨rfl,p⟩
      · rintro ⟨rfl,p⟩
        exact ⟨p,rfl⟩

private theorem before_iff (l : Leg) (e : Entry) (post : World)
    (cached : Option Asset) (final : Asset) :
    (beforeAdmission l e post cached).1 = some final ↔
      ∃ h k, initialHint l = some h ∧ select l.ctx.snapshot l.ctx.event h cached = some k ∧
        Pass l.ctx.permissions (changed cached k e) k ∧
        (afterAdmission l e post k).1 = some final := by
  cases first : initialHint l with
  | none => simp [beforeAdmission,first]
  | some h =>
    cases s : select l.ctx.snapshot l.ctx.event h cached <;>
      simp [beforeAdmission,first,s,guard_iff]

/-- Covers both typed and direct entry points, including protocol and genesis. -/
theorem run_iff (l : Leg) (e : Entry) (post : World) (final : Asset) :
    (run l e post).1 = some final ↔
      ∃ cached, beginLeg l.ctx (ready l) e = some cached ∧
      ∃ h k, initialHint l = some h ∧ select l.ctx.snapshot l.ctx.event h cached = some k ∧
        Pass l.ctx.permissions (changed cached k e) k ∧
      ∃ created, l.admit k = some created ∧
        finish l (retain l.mode created k) = some final ∧
        Pass post (if (retain l.mode created k).isSome then none else principal e) final := by
  cases b : beginLeg l.ctx (ready l) e <;> simp [run,b,before_iff,after_iff]

theorem projects {l : Leg} {e : Entry} {post : World} {final : Asset}
    (ok : (run l e post).1 = some final) : current l e = some final := by
  obtain ⟨cached,b,h,k,i,s,_,created,a,f,_⟩ := (run_iff ..).mp ok
  simp only [current,bind,Option.bind_eq_some_iff]
  exact ⟨cached,b,h,i,k,s,created,a,f⟩

theorem nonuser (l : Leg) (e : Entry) (post : World) (other : principal e = none) :
    (run l e post).1 = current l e := by
  have noChange (cached : Option Asset) (k : Asset) : changed cached k e = none := by
    cases cached <;> simp [changed,other]
  apply Option.ext
  intro final
  rw [run_iff]
  simp only [current,bind,Option.bind_eq_some_iff]
  simp [noChange,other,Pass,exists_and_left]

/-- World at the last permission check. The cache constructor identifies
the read-only ambient branch without any premise on the second hint. -/
def lastWorld (l : Leg) (post : World) (created : Bool) (k : Asset) : World :=
  if (retain l.mode created k).isSome then l.ctx.permissions else post

theorem reused {l : Leg} {created : Bool} {k final : Asset}
    (kept : (retain l.mode created k).isSome = true)
    (done : finish l (retain l.mode created k) = some final) : k = final := by
  cases m : l.mode <;> cases created <;> simp [retain,m] at kept
  cases s : l.second <;> simp [finish,retain,m,s] at done
  exact done

private theorem initial {l : Leg} {e : Entry} {actor : Nat} {cached : Option Asset}
    (user : e.check = some (.exactUser actor))
    (started : beginLeg l.ctx (ready l) e = some cached) :
    ∃ old, cached = some old ∧ resolve l.ctx.snapshot l.ctx.event none = some old ∧
      Allowed l.ctx.permissions actor old := by
  cases cached with
  | none =>
    cases e with
    | protocolAuthorized => contradiction
    | typed d =>
      cases r : ready l <;> cases a : authorityPolicy l.ctx d <;> simp [beginLeg,r,a] at started
    | userSource x =>
      cases r : ready l <;> cases a : authorityPolicy l.ctx (.exactUser x) <;>
        simp [beginLeg,r,a] at started
  | some old =>
    obtain ⟨_,d,hd,res,eligible⟩ := (checked_iff ..).mp started
    rw [user] at hd
    cases hd
    exact ⟨old,rfl,res,eligible⟩

/-- Exact success criterion for ordinary debits. Each holding is checked
in its own state. In particular a later permission cannot justify admission. -/
theorem user_iff {l : Leg} {e : Entry} {post : World} {actor : Nat} {final : Asset}
    (user : e.check = some (.exactUser actor)) :
    (run l e post).1 = some final ↔
      ∃ old h k created,
        beginLeg l.ctx (ready l) e = some (some old) ∧
        initialHint l = some h ∧ resolve l.ctx.snapshot l.ctx.event h = some k ∧
        Allowed l.ctx.permissions actor k ∧
        l.admit k = some created ∧ finish l (retain l.mode created k) = some final ∧
        Allowed (lastWorld l post created k) actor final := by
  have who : principal e = some actor := by simp [principal,user]
  rw [run_iff]
  constructor
  · rintro ⟨cached,b,h,k,i,s,p,created,a,f,late⟩
    obtain ⟨old,rfl,res,first⟩ := initial user b
    rw [select_equivalent res] at s
    have allowed : Allowed l.ctx.permissions actor k := by
      by_cases same : old = k
      · exact same ▸ first
      · exact p actor (by simp [changed,same,who])
    refine ⟨old,h,k,created,b,i,s,allowed,a,f,?_⟩
    cases kept : (retain l.mode created k).isSome with
    | true =>
      simp only [lastWorld,kept,↓reduceIte]
      exact (reused kept f) ▸ allowed
    | false =>
      simp [lastWorld,kept]
      exact late actor (by simp [kept,who])
  · rintro ⟨old,h,k,created,b,i,s,p,a,f,late⟩
    obtain ⟨t,eq,res,_⟩ := initial user b
    cases Option.some.inj eq
    refine ⟨some old,b,h,k,i,(select_equivalent res h).trans s,?_,created,a,f,?_⟩
    · by_cases same : old = k <;> simp [Pass,changed,who,same,p]
    · cases kept : (retain l.mode created k).isSome <;>
        simp [Pass,who,lastWorld,kept] at late ⊢
      exact late

/-- The chosen source can acquire a scope, but an explicit scope, account
and definition survive either resolution. No frame condition is used. -/
theorem final_identity {l : Leg} {e : Entry} {post : World} {actor : Nat} {final : Asset}
    (user : e.check = some (.exactUser actor))
    (ok : (run l e post).1 = some final) :
    final.account = l.ctx.event.account ∧ final.definition = l.ctx.event.definition ∧
    (l.ctx.event.scope ≠ none → final = l.ctx.event) := by
  obtain ⟨_,_,k,created,_,_,r,_,_,f,_⟩ := (user_iff user).mp ok
  cases m : l.mode with
  | bilateral =>
    cases p : l.partition <;> simp [finish,m,p] at f
    exact identity f
  | ambient =>
    cases created with
    | false =>
      rw [← reused (by simp [retain,m]) f]
      exact identity r
    | true =>
      cases route : l.postRoute <;> simp [finish,m,route,retain,Option.bind_eq_some_iff] at f
      obtain ⟨_,_,last⟩ := f
      exact identity last

/-- Permission at the final key. The only frame needed to state the result
in the post-admission world concerns *retained* keys. One-way preservation
of this one permission suffices. Fresh lookups require no such hypothesis. -/
def Frame (l : Leg) (post : World) (actor : Nat) : Prop :=
  ∀ k, l.mode = .ambient → l.admit k = some false →
    Allowed l.ctx.permissions actor k → Allowed post actor k

theorem final_allowed {l : Leg} {e : Entry} {post : World} {actor : Nat} {final : Asset}
    (user : e.check = some (.exactUser actor)) (frame : Frame l post actor)
    (ok : (run l e post).1 = some final) : Allowed post actor final := by
  obtain ⟨_,_,k,created,_,_,_,p,a,f,late⟩ := (user_iff user).mp ok
  cases kept : (retain l.mode created k).isSome with
  | false =>
    simp [lastWorld,kept] at late
    exact late
  | true =>
    have eq := reused kept f
    cases m : l.mode <;> cases created <;> simp [retain,m] at kept
    exact eq ▸ frame k m a p

/-- Reusing the read-only view needs no assumed permission at the final key. -/
theorem same_world {l : Leg} {e : Entry} {actor : Nat} {final : Asset}
    (user : e.check = some (.exactUser actor))
    (ok : (run l e l.ctx.permissions).1 = some final) :
    Allowed l.ctx.permissions actor final :=
  final_allowed user (fun _ _ _ p => p) ok

/-- A denial on a changed holding stops at the second lookup, independently
of the admission continuation, subsequent hints or the later world. -/
theorem refused {l : Leg} {e : Entry} {actor : Nat} {old k : Asset} {h : Hint}
    (user : e.check = some (.exactUser actor))
    (started : beginLeg l.ctx (ready l) e = some (some old))
    (read : initialHint l = some h) (selected : resolve l.ctx.snapshot l.ctx.event h = some k)
    (denied : ¬ Allowed l.ctx.permissions actor k) (post : World) :
    run l e post = (none, initialCalls l e ++ [⟨actor,k,false⟩]) := by
  obtain ⟨t,eq,r,first⟩ := initial user started
  cases Option.some.inj eq
  have ne : old ≠ k := fun same => denied (same ▸ first)
  have no : TransferPolicy.check l.ctx.permissions actor k = false := by
    cases c : TransferPolicy.check l.ctx.permissions actor k with
    | false => rfl
    | true => exact False.elim (denied ((TransferPolicy.check_iff ..).mp c))
  simp [run,started,beforeAdmission,read,select_equivalent r,selected,guardKey,
    changed,ne,principal,user,no]

end Fastpq.Security.RoutedDebit
