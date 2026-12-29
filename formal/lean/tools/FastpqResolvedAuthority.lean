import Fastpq.Security.TransferPolicy

/-! Source selection for one numeric transfer leg, compared with 1d2221496371.
The two typed callers (single movement and batch) pass the event key for this
leg. UserSource and ProtocolAuthorized enter prepare directly. A failure is
projected to none. Gates outside source selection supply their read results at
the original call sites, including both fallible ambient hint lookups.
TODO: discharge the read projections and the frame condition from compiled Rust,
including allocation, metering, error payloads and destination admission. -/

-- Rust: crates/iroha_core/src/state.rs::fn resolve_asset_scope_for_hint(
-- Rust: crates/iroha_core/src/state.rs::fn resolve_asset_id_for_scope_hint(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn authority_policy(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_numeric_asset_transfer_scope(

namespace Fastpq.Security.ResolvedAuthority
open TransferPolicy (Asset World Allowed)

abbrev Hint := Option UInt64

/-- Result of the stored definition and confined-home reads for this definition.
A failed read is represented by the outer option in Snapshot. -/
inductive Policy where
  | global
  | confined (home : UInt64)
  | restricted

structure Snapshot where
  policy : Option Policy
  ambient : Hint

private def fits (requested : Hint) (d : UInt64) : Bool :=
  requested.isNone || requested == some d

/-- In Rust the universal coordinator is data space zero. A hint overrides a
compatible explicit request, which in turn overrides the world route. -/
def scope (s : Snapshot) (requested hint : Hint) : Option Hint :=
  match s.policy with
  | none => none
  | some .global => if requested.isNone then some none else none
  | some (.confined home) =>
    if fits requested home && fits hint home && fits s.ambient home then some (some home)
    else none
  | some .restricted =>
    let compatible := requested.filter fun d => fits s.ambient d || s.ambient == some 0
    match hint.or (compatible.or s.ambient) with
    | none => none
    | some d => if fits requested d then some (some d) else none

def resolve (s : Snapshot) (event : Asset) (hint : Hint) : Option Asset :=
  (scope s event.scope hint).map fun d => {event with scope := d}

theorem identity {s : Snapshot} {event k : Asset} {hint : Hint}
    (ok : resolve s event hint = some k) :
    k.account = event.account ∧ k.definition = event.definition ∧
    (event.scope ≠ none → k = event) := by
  unfold resolve at ok
  obtain ⟨d,hd,rfl⟩ := Option.map_eq_some_iff.mp ok
  refine ⟨rfl,rfl,?_⟩
  rcases event with ⟨a,b,_ | req⟩
  · exact fun h => False.elim (h rfl)
  intro _
  simp only [scope] at hd
  split at hd
  · contradiction
  · contradiction
  · split at hd
    · rename_i home good
      have h := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp good).1).1
      simp [fits] at h
      simp [← Option.some.inj hd,h]
    · contradiction
  · split at hd
    · contradiction
    · split at hd
      · rename_i good
        simp [fits] at good
        simp [← Option.some.inj hd,good]
      · contradiction

theorem global_hint {s : Snapshot} {event k : Asset}
    (ok : resolve s event none = some k) (global : k.scope = none) (hint : Hint) :
    resolve s event hint = some k := by
  unfold resolve at ok ⊢
  obtain ⟨d,hd,rfl⟩ := Option.map_eq_some_iff.mp ok
  change d = none at global
  subst d
  cases hp : s.policy with
  | none => simp [scope,hp] at hd
  | some p =>
    cases p with
    | global => rw [show scope s event.scope hint = scope s event.scope none by simp [scope,hp],hd]; rfl
    | confined => simp [scope,hp] at hd
    | restricted =>
      simp only [scope,hp] at hd
      split at hd
      · contradiction
      · split at hd <;> simp at hd

inductive Debit where
  | exactUser (actor : Nat)
  | genesis (owner : Nat)
  | protocol

structure Context where
  permissions : World
  initialGenesis : Bool
  event : Asset
  snapshot : Snapshot

def admits (c : Context) (k : Asset) : Debit → Bool
  | .exactUser actor => TransferPolicy.check c.permissions actor k
  | .genesis owner => c.initialGenesis && decide (k.account = owner)
  | .protocol => true

def Eligible (c : Context) (k : Asset) : Debit → Prop
  | .exactUser actor => Allowed c.permissions actor k
  | .genesis owner => c.initialGenesis = true ∧ k.account = owner
  | .protocol => True

theorem admits_iff (c : Context) (k : Asset) (d : Debit) :
    admits c k d = true ↔ Eligible c k d := by
  cases d <;> simp [admits,Eligible,TransferPolicy.check_iff]

/-- The payload of AuthorizedSource. Resolution now occurs inside authority_policy. -/
def authorityPolicy (c : Context) (d : Debit) : Option Asset := do
  let k ← resolve c.snapshot c.event none
  if admits c k d then some k else none

theorem authorized_iff (c : Context) (d : Debit) (k : Asset) :
    authorityPolicy c d = some k ↔
      resolve c.snapshot c.event none = some k ∧ Eligible c k d := by
  cases h : resolve c.snapshot c.event none with
  | none => simp [authorityPolicy,h]
  | some t =>
    by_cases eq : t = k
    · subst k
      cases a : admits c t d <;> simp [authorityPolicy,h,← admits_iff,a]
    · cases a : admits c t d <;> simp [authorityPolicy,h,eq,a]

/-- In 1d2221496371 the caller resolved the key and authority_policy returned
ProtocolAuthorized on success. Only that success bit survives. -/
def priorCaller (c : Context) (d : Debit) : Option Unit := do
  let k ← resolve c.snapshot c.event none
  if admits c k d then some () else none

theorem caller_equivalent (c : Context) (d : Debit) :
    (authorityPolicy c d).map (fun _ => ()) = priorCaller c d := by
  cases h : resolve c.snapshot c.event none with
  | none => simp [authorityPolicy,priorCaller,h]
  | some t => cases a : admits c t d <;> simp [authorityPolicy,priorCaller,h,a]

/-- The private enum's direct protocol branch carries no checked key. -/
def select (s : Snapshot) (event : Asset) (hint : Hint) : Option Asset → Option Asset
  | some k =>
    if hint.isNone || k.scope.isNone then some k else resolve s event hint
  | none => resolve s event hint

theorem select_equivalent {s : Snapshot} {event k : Asset}
    (ok : resolve s event none = some k) (hint : Hint) :
    select s event hint (some k) = resolve s event hint := by
  cases hint with
  | none => simp [select,ok]
  | some d =>
    cases h : k.scope with
    | none => simp [select,h,global_hint ok h]
    | some t => simp [select,h]

inductive Entry where
  | typed (debit : Debit)
  | userSource (actor : Nat)
  | protocolAuthorized

def Entry.check : Entry → Option Debit
  | .typed d => some d
  | .userSource actor => some (.exactUser actor)
  | .protocolAuthorized => none

/-- The direct user check follows the common gates. The typed caller checks
before prepare. The direct protocol caller skips the authority gate. -/
def beginLeg (c : Context) (ready : Bool) : Entry → Option (Option Asset)
  | .typed d => (authorityPolicy c d).bind fun k => if ready then some (some k) else none
  | .userSource actor =>
    if ready then (authorityPolicy c (.exactUser actor)).map some else none
  | .protocolAuthorized => if ready then some none else none

def priorBegin (c : Context) (ready : Bool) : Entry → Option Unit
  | .typed d => (priorCaller c d).bind fun _ => if ready then some () else none
  | .userSource actor => if ready then priorCaller c (.exactUser actor) else none
  | .protocolAuthorized => if ready then some () else none

theorem begin_equivalent (c : Context) (ready : Bool) (entry : Entry) :
    (beginLeg c ready entry).map (fun _ => ()) = priorBegin c ready entry := by
  cases entry with
  | typed d =>
    simp only [beginLeg,priorBegin,← caller_equivalent]
    cases authorityPolicy c d <;> cases ready <;> rfl
  | userSource actor =>
    simp only [beginLeg,priorBegin,← caller_equivalent]
    cases authorityPolicy c (.exactUser actor) <;> cases ready <;> rfl
  | protocolAuthorized => cases ready <;> rfl

theorem checked_iff (c : Context) (ready : Bool) (entry : Entry) (k : Asset) :
    beginLeg c ready entry = some (some k) ↔
      ready = true ∧ ∃ d, entry.check = some d ∧
      resolve c.snapshot c.event none = some k ∧ Eligible c k d := by
  simp only [← authorized_iff]
  cases entry with
  | typed d =>
    cases ready <;> cases h : authorityPolicy c d <;> simp [beginLeg,Entry.check,h]
  | userSource actor =>
    cases ready <;> cases h : authorityPolicy c (.exactUser actor) <;>
      simp [beginLeg,Entry.check,h]
  | protocolAuthorized => cases ready <;> simp [beginLeg,Entry.check]

inductive Mode where
  | ambient
  | bilateral

/-- Inputs to the source part of prepare. The two hint reads are independent
including failure. The bilateral partition gate includes equal scopes and
validation of the committed public balance partition. -/
structure Leg where
  ctx : Context
  mode : Mode
  common : Bool
  route : Bool
  first : Option Hint
  admit : Asset → Option Bool
  post : Snapshot
  postRoute : Bool
  second : Option Hint
  partition : Bool

def ready (l : Leg) : Bool :=
  l.common && match l.mode with
    | .ambient => l.route
    | .bilateral => true

def initialHint (l : Leg) : Option Hint :=
  match l.mode with
  | .ambient => l.first
  | .bilateral => some l.ctx.event.scope

/-- The common gates include the nonzero and bond checks. The continuation
admit covers source protection, control and destination admission, returning
whether an account was created. The post-creation reads can differ freely. -/
def finish (l : Leg) (cache : Option Asset) : Option Asset :=
  match l.mode with
  | .ambient =>
    if cache.isSome || l.postRoute then
      l.second.bind fun h => match cache with
        | some k => some k
        | none => resolve l.post l.ctx.event h
    else none
  | .bilateral =>
    if l.partition then resolve l.post l.ctx.event l.ctx.event.scope else none

def retain (mode : Mode) (created : Bool) (k : Asset) : Option Asset :=
  match mode, created with
  | .ambient, false => some k
  | _, _ => none

def current (l : Leg) (entry : Entry) : Option Asset := do
  let cached ← beginLeg l.ctx (ready l) entry
  let h ← initialHint l
  let k ← select l.ctx.snapshot l.ctx.event h cached
  let created ← l.admit k
  finish l (retain l.mode created k)

def previous (l : Leg) (entry : Entry) : Option Asset := do
  let _ ← priorBegin l.ctx (ready l) entry
  let h ← initialHint l
  let k ← resolve l.ctx.snapshot l.ctx.event h
  let _ ← l.admit k
  finish l none

/-- Only the unchanged ambient path skips a second route and scope check.
Successful hint results agree there. A failed second read still aborts. -/
structure Stable (l : Leg) : Prop where
  unchanged : ∀ k, l.admit k = some false → l.mode = .ambient →
    l.post = l.ctx.snapshot ∧ l.postRoute = l.route ∧
    ∀ a b, l.first = some a → l.second = some b → a = b

theorem finish_equivalent {l : Leg} {h : Hint} {k : Asset} {created : Bool}
    (stable : Stable l) (ok : ready l = true) (readHint : initialHint l = some h)
    (selected : resolve l.ctx.snapshot l.ctx.event h = some k)
    (admitted : l.admit k = some created) :
    finish l (retain l.mode created k) = finish l none := by
  cases m : l.mode with
  | bilateral => simp [retain]
  | ambient =>
    cases created with
    | true => simp [retain]
    | false =>
      obtain ⟨post,route,hints⟩ := stable.unchanged k admitted m
      simp [ready,m] at ok
      simp [initialHint,m] at readHint
      cases second : l.second with
      | none => simp [finish,m,retain,second]
      | some b =>
        obtain rfl := hints h b readHint second
        simp [finish,m,retain,post,route,ok.2,second,selected]

private theorem ready_of_begin {c : Context} {b : Bool} {entry : Entry} {cache : Option Asset}
    (ok : beginLeg c b entry = some cache) : b = true := by
  cases b with
  | true => rfl
  | false =>
    cases entry with
    | typed d => cases h : authorityPolicy c d <;> simp [beginLeg,h] at ok
    | userSource | protocolAuthorized => simp [beginLeg] at ok

private theorem first_equivalent {c : Context} {b : Bool} {entry : Entry} {cache : Option Asset}
    (ok : beginLeg c b entry = some cache) (h : Hint) :
    select c.snapshot c.event h cache = resolve c.snapshot c.event h := by
  cases cache with
  | none => rfl
  | some k =>
    obtain ⟨_,_,_,resolved,_⟩ := (checked_iff ..).mp ok
    exact select_equivalent resolved h

/-- Equality includes all refusals, direct protocol calls and both typed
callers. The returned key is the input to the destination and balance checks. -/
theorem equivalent (l : Leg) (entry : Entry) (stable : Stable l) :
    current l entry = previous l entry := by
  unfold current previous
  rw [← begin_equivalent]
  cases start : beginLeg l.ctx (ready l) entry with
  | none => rfl
  | some cache =>
    simp only [bind,Option.map_some,Option.bind_some]
    cases readHint : initialHint l with
    | none => rfl
    | some h =>
      simp only [Option.bind_some,first_equivalent start]
      cases selected : resolve l.ctx.snapshot l.ctx.event h with
      | none => rfl
      | some k =>
        simp only [Option.bind_some]
        cases admitted : l.admit k with
        | none => rfl
        | some created =>
          exact finish_equivalent stable (ready_of_begin start) readHint selected admitted

private theorem finished {l : Leg} {final : Asset} (ok : finish l none = some final) :
    ∃ h, resolve l.post l.ctx.event h = some final := by
  cases m : l.mode with
  | ambient =>
    cases r : l.postRoute <;> simp [finish,m,r,Option.bind_eq_some_iff] at ok
    obtain ⟨h,_,selected⟩ := ok
    exact ⟨h,selected⟩
  | bilateral =>
    cases p : l.partition <;> simp [finish,m,p] at ok
    exact ⟨_,ok⟩

/-- A typed or direct-user success carries a current-scope authorization and
an independently resolved final balance. Explicit event scopes pin both. -/
theorem accepted {l : Leg} {entry : Entry} {d : Debit} {final : Asset}
    (stable : Stable l) (check : entry.check = some d)
    (ok : current l entry = some final) :
    ∃ k h, authorityPolicy l.ctx d = some k ∧ Eligible l.ctx k d ∧
      resolve l.post l.ctx.event h = some final ∧
      final.account = k.account ∧ final.definition = k.definition ∧
      (l.ctx.event.scope ≠ none → final = k) := by
  have acceptedNow := ok
  rw [equivalent l entry stable] at ok
  simp only [previous,bind,Option.bind_eq_some_iff] at ok
  obtain ⟨_,_,_,_,_,_,_,_,done⟩ := ok
  obtain ⟨h,last⟩ := finished done
  simp only [current,bind,Option.bind_eq_some_iff] at acceptedNow
  obtain ⟨cache,start,_⟩ := acceptedNow
  cases cache with
  | none =>
    cases entry with
    | protocolAuthorized => contradiction
    | typed t =>
      cases r : ready l <;> cases a : authorityPolicy l.ctx t <;> simp [beginLeg,r,a] at start
    | userSource actor =>
      cases r : ready l <;> cases a : authorityPolicy l.ctx (.exactUser actor) <;>
        simp [beginLeg,r,a] at start
  | some k =>
    obtain ⟨_,t,ty,resolved,eligible⟩ := (checked_iff ..).mp start
    rw [ty] at check
    cases check
    obtain ⟨ak,dk,ek⟩ := identity resolved
    obtain ⟨af,df,ef⟩ := identity last
    exact ⟨k,h,(authorized_iff ..).mpr ⟨resolved,eligible⟩,eligible,last,
      af.trans ak.symm,df.trans dk.symm,fun explicit => (ef explicit).trans (ek explicit).symm⟩

/-- A grant naming one balance, as opposed to its definition. -/
def ExactGrant (w : World) (actor : Nat) (k : Asset) : Prop :=
  (∃ ps, w.direct actor = some ps ∧ TransferPolicy.Permission.asset k ∈ ps) ∨
  ∃ r ∈ w.roles actor, ∃ ps, w.grants r = some ps ∧ TransferPolicy.Permission.asset k ∈ ps

private theorem across_scope {w : World} {actor : Nat} {k final : Asset}
    (allowed : Allowed w actor k)
    (account : final.account = k.account) (definition : final.definition = k.definition) :
    Allowed w actor final ∨ ExactGrant w actor k := by
  have free : w.privateFees = false ∨
      ∃ p, w.custody = some p ∧ (final.account ≠ p.1 ∨ final.definition ≠ p.2) := by
    rw [account,definition]
    exact allowed.1
  rcases allowed.2 with owner | ⟨ps,direct,grant⟩ | ⟨r,role,ps,held,grant⟩
  · exact .inl ⟨free,.inl (account.trans owner)⟩
  · rcases grant with asset | defn
    · exact .inr (.inl ⟨ps,direct,asset⟩)
    · rw [← definition] at defn
      exact .inl ⟨free,.inr (.inl ⟨ps,direct,.inr defn⟩)⟩
  · rcases grant with asset | defn
    · exact .inr (.inr ⟨r,role,ps,held,asset⟩)
    · rw [← definition] at defn
      exact .inl ⟨free,.inr (.inr ⟨r,role,ps,held,.inr defn⟩)⟩

/-- If a final balance lacks user permission, the event was unscoped, the
balance scope changed and authorization used a grant for the checked key.
The conclusion applies to both the original and the refactored selection. -/
theorem user_scope {l : Leg} {entry : Entry} {actor : Nat} {final : Asset}
    (stable : Stable l) (check : entry.check = some (.exactUser actor))
    (ok : current l entry = some final) :
    Allowed l.ctx.permissions actor final ∨
      ∃ k, authorityPolicy l.ctx (.exactUser actor) = some k ∧
        l.ctx.event.scope = none ∧ final.scope ≠ k.scope ∧
        ExactGrant l.ctx.permissions actor k := by
  obtain ⟨k,_,auth,allowed,_,account,definition,explicit⟩ := accepted stable check ok
  change Allowed l.ctx.permissions actor k at allowed
  by_cases same : final.scope = k.scope
  · have eq : final = k := by
      cases final; cases k
      simp_all only [Asset.mk.injEq]
    exact .inl (eq.symm ▸ allowed)
  rcases across_scope allowed account definition with valid | grant
  · exact .inl valid
  · refine .inr ⟨k,auth,?_,same,grant⟩
    by_cases eq : l.ctx.event.scope = none
    · exact eq
    · exact False.elim (same (congrArg Asset.scope (explicit eq)))

/-- A scoped event, ownership or the absence of a grant tied only to the
checked balance suffices to discharge the permission on the final source. -/
theorem final_allowed {l : Leg} {entry : Entry} {actor : Nat} {final : Asset}
    (stable : Stable l) (check : entry.check = some (.exactUser actor))
    (ok : current l entry = some final)
    (bound : l.ctx.event.scope ≠ none ∨ final.account = actor ∨
      ∀ k, authorityPolicy l.ctx (.exactUser actor) = some k →
        ¬ ExactGrant l.ctx.permissions actor k) :
    Allowed l.ctx.permissions actor final := by
  rcases user_scope stable check ok with valid | ⟨k,auth,bare,_,grant⟩
  · exact valid
  rcases bound with explicit | owner | independent
  · exact False.elim (explicit bare)
  · obtain ⟨_,_,_,eligible,_,account,definition,_⟩ := accepted stable check ok
    refine ⟨?_,.inl owner⟩
    rw [account,definition]
    exact (show Allowed _ _ _ from eligible).1
  · exact False.elim (independent k auth grant)

/-- Source calculation in typed_movement_rechecks_scope_hint_after_authority_resolution.
The unscoped input key is first resolved on the universal coordinator.
The source account's unique binding then selects data space seven. -/
theorem owner_rehint (a b : Nat) :
    let bare : Asset := ⟨a,b,none⟩
    let s : Snapshot := ⟨some .restricted,some 0⟩
    let c : Context := ⟨TransferPolicy.vacant,false,bare,s⟩
    let leg : Leg := ⟨c,.ambient,true,true,some (some 7),fun _ => some false,
      s,true,some (some 7),true⟩
    authorityPolicy c (.exactUser a) = some ⟨a,b,some 0⟩ ∧
    current leg (.typed (.exactUser a)) = some ⟨a,b,some 7⟩ ∧
    Allowed c.permissions a ⟨a,b,some 7⟩ := by
  dsimp only
  have auth : authorityPolicy ⟨TransferPolicy.vacant,false,⟨a,b,none⟩,
      ⟨some .restricted,some 0⟩⟩ (.exactUser a) = some ⟨a,b,some 0⟩ :=
    (authorized_iff ..).mpr ⟨rfl,(TransferPolicy.check_iff ..).mp (TransferPolicy.owner _)⟩
  refine ⟨auth,?_,(TransferPolicy.check_iff ..).mp (TransferPolicy.owner _)⟩
  simp only [current,beginLeg,auth]
  rfl

end Fastpq.Security.ResolvedAuthority
