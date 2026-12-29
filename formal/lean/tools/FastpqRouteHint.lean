import FastpqResolvedAuthority

/-! Source hints for ambient numeric transfers. A data space is a UInt64,
including the universal coordinator 0. Global scope is none, distinct from
some 0. The outer option represents a failed read or rejected operation.

State projects identity-preserving account, definition, UAID and alias keys.
It supplies the direct-home row read, catalog lookup and timestamped SNS
lease read. A second call may observe a different projection, even when
the only change is a metered read failure. No ledger storage, SNS lease
codec or allocator implementation is assumed to have been compiled here. -/
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn retain_smallest_dataspaces(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn unique_account_dataspace_hint(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn transfer_source_dataspace_hint(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset/public_balance_scope.rs::fn bare_restricted_asset_home_dataspace_hint(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset/public_balance_scope.rs::fn ensure_global_asset_write_on_authoritative_route(
-- Rust: crates/iroha_core/src/read_scope.rs::pub fn home_dataspace(
-- Rust: crates/iroha_core/src/read_scope.rs::pub fn confined_home(
-- Rust: crates/iroha_data_model/src/asset/dataspace_definition.rs::pub fn validate_definition(
-- Rust: crates/iroha_core/src/sns.rs::pub fn resolve_active_account_alias(
-- Rust: crates/iroha_core/src/state.rs::pub(crate) fn resolve_asset_scope_for_hint(
namespace Fastpq.Security.RouteHint
open ResolvedAuthority (Hint Policy Snapshot Context Leg Entry resolve authorityPolicy select)
open TransferPolicy (Asset World Allowed)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

/-- Reachable forms of the two slots in retain_smallest_dataspaces. -/
inductive Pair where
  | empty
  | one (first : UInt64)
  | two (first second : UInt64)
  deriving DecidableEq

def retain (v : UInt64) : Pair → Pair
  | .empty => .one v
  | .one a => if v = a then .one a else if v < a then .two v a else .two a v
  | .two a b =>
    if v = a then .two a b else if v < a then .two v a
    else if v < b then .two a v else .two a b

def sole : Pair → Option Hint
  | .empty => some none
  | .one d => some (some d)
  | .two _ _ => none

/-- A malformed lease terminates the scan. An ambiguous pair does not.
Absent, foreign and universal bindings contribute a successful empty row. -/
def scan : List (Option Hint) → Pair → Option Pair
  | [],p => some p
  | none::_,_ => none
  | some none::xs,p => scan xs p
  | some (some d)::xs,p => scan xs (retain d p)

theorem malformed (xs : List (Option Hint)) (p : Pair) :
    scan xs p = none ↔ none ∈ xs := by
  induction xs generalizing p with
  | nil => simp [scan]
  | cons r xs ih =>
    rcases r with _|(_|d) <;> simp [scan,ih]

def Unique (xs : List (Option Hint)) (h : Hint) : Prop :=
  (∀ r ∈ xs, r = some none ∨ r = some h) ∧ (h = none ∨ some h ∈ xs)

private theorem retain_sole (p : Pair) (d : UInt64) :
    sole (retain d p) =
      if sole p = some none ∨ sole p = some (some d) then some (some d) else none := by
  cases p with
  | empty => rfl
  | one a =>
    by_cases eq : d = a
    · subst d; simp [retain,sole]
    · by_cases lt : d < a <;> simp [retain,sole,lt,eq,Ne.symm eq]
  | two a b =>
    by_cases eq : d = a <;> by_cases lt : d < a <;> by_cases next : d < b <;>
      simp [retain,sole,eq,lt,next]

private theorem unique_scan (xs : List (Option Hint)) (p : Pair) (h : Hint) :
    (scan xs p).bind sole = some h ↔ Unique (sole p :: xs) h := by
  induction xs generalizing p with
  | nil =>
    cases p <;> cases h <;> simp [scan,sole,Unique,eq_comm]
  | cons r xs ih =>
    rcases r with _|(_|d)
    · simp [scan,Unique]
    · rw [scan,ih]
      cases h <;> simp [Unique]
    · rw [scan,ih,retain_sole]
      simp only [Unique,List.forall_mem_cons]
      simp only [List.mem_cons]
      split <;> grind

/-- Empty or a single distinct retained value, regardless of multiplicity. -/
theorem unique_iff (xs : List (Option Hint)) (h : Hint) :
    (scan xs .empty).bind sole = some h ↔ Unique xs h := by
  rw [unique_scan]
  simp [Unique,sole]

structure Alias where
  key : Nat
  space : UInt64
  deriving DecidableEq

structure Account where
  label : Option Alias
  uaid : Option Nat

structure Definition where
  restricted : Bool
  /-- No domain, an unknown catalog alias, or a catalog result (including zero). -/
  domain : Option Hint
  /-- Failed direct row read, no row, or the recorded data space. -/
  direct : Option Hint

structure State where
  tx : Hint
  world : Hint
  definition : Nat → Option Definition
  account : Nat → Option Account
  /-- Empty if absent, otherwise in index iteration order. -/
  indexed : Nat → List Alias
  /-- active_account_alias_owner under this world's catalog and block time. -/
  lease : Alias → Option (Option Nat)
  owner : Alias → Option Nat
  rekey : Alias → Option Nat
  bindings : Nat → List (UInt64 × List Nat)

def aliases (s : State) (a : Nat) (account : Account) :=
  let indexed := s.indexed a
  indexed ++ (account.label.filter fun label => decide (label ∉ indexed)).toList

def aliasRow (s : State) (a : Nat) (alias : Alias) : Option Hint := do
  let leased ← s.lease alias
  if leased = some a ∧ s.owner alias = some a ∧ s.rekey alias = some a ∧
      (s.account a).isSome ∧ alias.space ≠ 0 then
    return some alias.space
  else return none

def bindingRow (a : Nat) (row : UInt64 × List Nat) : Option Hint :=
  some (if row.1 ≠ 0 ∧ a ∈ row.2 then some row.1 else none)

def rows (s : State) (a : Nat) (c : Account) :=
  (aliases s a c).map (aliasRow s a) ++
    ((c.uaid.map s.bindings).getD []).map (bindingRow a)

def unique (s : State) (a : Nat) : Option Hint := do
  let c ← s.account a
  let p ← scan (rows s a c) .empty
  sole p

theorem account_iff {s a h} :
    unique s a = some h ↔ ∃ c, s.account a = some c ∧ Unique (rows s a c) h := by
  cases ha : s.account a with
  | none => simp [unique,ha]
  | some c => simp [unique,ha,unique_iff]

theorem alias_failure {s a c alias} (existsAccount : s.account a = some c)
    (present : alias ∈ aliases s a c) (bad : s.lease alias = none) : unique s a = none := by
  have absent : aliasRow s a alias = none := by simp [aliasRow,bad]
  have fail : scan (rows s a c) .empty = none := by
    apply (malformed ..).mpr
    exact List.mem_append_left _ (List.mem_map.mpr ⟨alias,present,absent⟩)
  simp [unique,existsAccount,fail]

theorem nonzero {s a d} (ok : unique s a = some (some d)) : d ≠ 0 := by
  obtain ⟨c,_,_,seen⟩ := account_iff.mp ok
  rcases seen with impossible | seen
  · contradiction
  rcases List.mem_append.mp seen with alias | binding
  · obtain ⟨label,_,h⟩ := List.mem_map.mp alias
    obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
    split at h
    · rename_i test
      cases h
      exact test.2.2.2.2
    · cases h
  · obtain ⟨row,_,h⟩ := List.mem_map.mp binding
    unfold bindingRow at h
    split at h
    · rename_i test; cases h; exact test.1
    · cases h

theorem ambiguous {s a c x y} (account : s.account a = some c)
    (first : some (some x) ∈ rows s a c) (second : some (some y) ∈ rows s a c)
    (different : x ≠ y) : unique s a = none := by
  cases answer : unique s a with
  | none => rfl
  | some h =>
    obtain ⟨other,found,only,_⟩ := account_iff.mp answer
    cases Option.some.inj (found.symm.trans account)
    have one := only _ first
    have two := only _ second
    simp at one two
    exact False.elim (different (Option.some.inj (one.trans two.symm)))

/-- Validate the direct row and owning domain before looking up the
catalog result. A missing catalog entry is a successful empty home. -/
def home (d : Definition) : Option Hint := do
  let direct ← d.direct
  match d.domain,direct with
  | some _,some _ => none
  | some h,none => some h
  | none,some x => if x = 0 then none else some (some x)
  | none,none => if d.restricted then none else some (some 0)

theorem home_iff {d h} : home d = some h ↔
    (d.direct = some none ∧ d.domain = some h) ∨
    (∃ x, d.direct = some (some x) ∧ d.domain = none ∧ x ≠ 0 ∧ h = some x) ∨
    (d.direct = some none ∧ d.domain = none ∧ d.restricted = false ∧ h = some 0) := by
  rcases d with ⟨restricted,domain,direct⟩
  rcases direct with _|(_|x) <;> cases domain <;> cases restricted <;>
    simp [home] <;> grind

def restrict (h : Hint) := h.filter (fun d => d != 0)

def confinement (h : Hint) : Policy :=
  match restrict h with
  | some d => .confined d
  | none => .restricted

def policy (d : Definition) : Option Policy :=
  if d.restricted then (home d).map confinement else some .global

/-- Scope resolution sees the world route. Hint discovery gives the
transaction's route priority. They need not coincide in this projection. -/
def snapshot (s : State) (event : Asset) : Snapshot :=
  ⟨(s.definition event.definition).bind policy,s.world⟩

def route (s : State) : Hint := s.tx.or s.world

def compatible (r : Hint) (d : UInt64) : Bool :=
  r.isNone || r == some 0 || r == some d

def globalRoute (s : State) (event : Asset) : Bool :=
  match s.definition event.definition with
  | none => false
  | some d =>
    if d.restricted then true
    else (home d).any fun h => compatible (route s) (h.getD 0)

theorem route_iff {s event} : globalRoute s event = true ↔
    ∃ d, s.definition event.definition = some d ∧
      (d.restricted = true ∨ ∃ h, home d = some h ∧
        (route s = none ∨ route s = some 0 ∨ route s = some (h.getD 0))) := by
  cases found : s.definition event.definition with
  | none => simp [globalRoute,found]
  | some d =>
    cases r : d.restricted <;> simp [globalRoute,found,r,compatible,Option.any_eq_true,or_assoc]

def bareHome (s : State) (event : Asset) : Option Hint :=
  if event.scope.isSome then some none
  else (snapshot s event).policy.map fun p => match p with
    | .confined d => some d
    | _ => none

theorem bare_iff {s event h} : bareHome s event = some h ↔
    (event.scope ≠ none ∧ h = none) ∨
    (event.scope = none ∧ ∃ d, s.definition event.definition = some d ∧
      ((d.restricted = false ∧ h = none) ∨
        (d.restricted = true ∧ ∃ x, home d = some x ∧ restrict x = h))) := by
  cases sc : event.scope with
  | some v => simp [bareHome,sc]; exact eq_comm
  | none =>
    cases found : s.definition event.definition with
    | none => simp [bareHome,snapshot,sc,found]
    | some d =>
      cases r : d.restricted with
      | false => simp [bareHome,snapshot,sc,found,policy,r]; exact eq_comm
      | true =>
        cases hh : home d with
        | none => simp [bareHome,snapshot,sc,found,policy,r,hh]
        | some x =>
          cases hv : restrict x <;> simp [bareHome,snapshot,sc,found,policy,r,hh,confinement,hv]

def transfer (s : State) (event : Asset) : Option Hint :=
  match event.scope with
  | some d => if compatible (route s) d then some (some d) else none
  | none =>
    if (route s).isSome && route s != some 0 then some (route s)
    else do
      let h ← bareHome s event
      match h with
      | some d => some (some d)
      | none => (unique s event.account).map fun result => result.or (route s)

def Fallback (s : State) (event : Asset) (h : Hint) : Prop :=
  (∃ d, bareHome s event = some (some d) ∧ h = some d) ∨
  (bareHome s event = some none ∧ ∃ a, unique s event.account = some a ∧ a.or (route s) = h)

theorem explicit {s event d h} (scope : event.scope = some d) :
    transfer s event = some h ↔
      (route s = none ∨ route s = some 0 ∨ route s = some d) ∧ h = some d := by
  simp [transfer,scope,compatible,or_assoc] <;> grind

theorem directed {s event d} (scope : event.scope = none)
    (r : route s = some d) (nonzero : d ≠ 0) :
    transfer s event = some (some d) := by
  simp [transfer,scope,r,nonzero]

theorem fallback {s event h} (scope : event.scope = none)
    (quiet : route s = none ∨ route s = some 0) :
    transfer s event = some h ↔ Fallback s event h := by
  have skip : ((route s).isSome && route s != some 0) = false := by
    rcases quiet with q|q <;> simp [q]
  cases a : bareHome s event with
  | none => simp [transfer,scope,skip,a,Fallback]
  | some m =>
    cases m <;> simp [transfer,scope,skip,a,Fallback,Option.map_eq_some_iff] <;> grind

theorem transfer_iff {s event h} : transfer s event = some h ↔
    (∃ d, event.scope = some d ∧
      (route s = none ∨ route s = some 0 ∨ route s = some d) ∧ h = some d) ∨
    (event.scope = none ∧
      ((∃ d, route s = some d ∧ d ≠ 0 ∧ h = some d) ∨
       ((route s = none ∨ route s = some 0) ∧ Fallback s event h))) := by
  cases sc : event.scope with
  | some d => simp [explicit sc]
  | none =>
    cases r : route s with
    | none => simp [fallback sc (.inl r)]
    | some d =>
      by_cases hz : d = 0
      · subst d; simp [fallback sc (.inr r)]
      · simp [directed sc r hz,hz,eq_comm]

/-- The source checks in ambient prepare for a direct user. A typed
caller checks the same key before the common gates. This projection
observes successful checks and selected keys, not diagnostic order. -/
def user (s : State) (w : World) (actor : Nat) (event : Asset) : Option Asset := do
  if globalRoute s event then
    let checked ← authorityPolicy ⟨w,false,event,snapshot s event⟩ (.exactUser actor)
    let hint ← transfer s event
    select (snapshot s event) event hint (some checked)
  else none

theorem user_iff {s w actor event key} :
    user s w actor event = some key ↔
      globalRoute s event = true ∧
      ∃ checked h, resolve (snapshot s event) event none = some checked ∧
        Allowed w actor checked ∧ transfer s event = some h ∧
        resolve (snapshot s event) event h = some key := by
  cases gate : globalRoute s event with
  | false => simp [user,gate]
  | true =>
    simp only [user,gate,↓reduceIte,bind,Option.bind_eq_some_iff,ResolvedAuthority.authorized_iff,
      ResolvedAuthority.Eligible,true_and]
    constructor
    · rintro ⟨k,⟨resolved,allowed⟩,h,read,ok⟩
      exact ⟨k,h,resolved,allowed,read,(ResolvedAuthority.select_equivalent resolved h).symm.trans ok⟩
    · rintro ⟨k,h,resolved,allowed,read,ok⟩
      exact ⟨k,⟨resolved,allowed⟩,h,read,(ResolvedAuthority.select_equivalent resolved h).trans ok⟩

theorem user_explicit {s w actor event key d}
    (ok : user s w actor event = some key) (sc : event.scope = some d) :
    key = event ∧ Allowed w actor event ∧
    (route s = none ∨ route s = some 0 ∨ route s = some d) := by
  obtain ⟨_,checked,h,auth,allowed,read,selected⟩ := user_iff.mp ok
  have scopedKey : event.scope ≠ none := by simp [sc]
  have eq := (ResolvedAuthority.identity auth).2.2 scopedKey
  exact ⟨(ResolvedAuthority.identity selected).2.2 scopedKey,eq ▸ allowed,
    ((explicit sc).mp read).1⟩

private theorem restricted {s : State} {event : Asset} (h : Hint)
    (bare : event.scope = none) (hp : (snapshot s event).policy = some .restricted) :
    resolve (snapshot s event) event h =
      (h.or s.world).map fun d => {event with scope := some d} := by
  simp only [resolve,ResolvedAuthority.scope,hp,bare]
  change (match h.or (none.or s.world) with
    | none => none
    | some d => some (some d)).map (fun d => {event with scope := d}) = _
  cases h <;> cases s.world <;> rfl

/-- A bound for coherent ambient execution. Only a bare restricted key
checked on route zero can move to a different bucket. In that case the
new bucket is the account's unique non-universal binding. -/
def Rehint (s : State) (event checked selected : Asset) : Prop :=
  event.scope = none ∧ (snapshot s event).policy = some .restricted ∧
    s.world = some 0 ∧ checked = {event with scope := some 0} ∧
    ∃ d, d ≠ 0 ∧ unique s event.account = some (some d) ∧
      selected = {event with scope := some d}

theorem choices {s event checked selected h} (coherent : route s = s.world)
    (auth : resolve (snapshot s event) event none = some checked)
    (read : transfer s event = some h)
    (chosen : resolve (snapshot s event) event h = some selected) :
    selected = checked ∨ Rehint s event checked selected := by
  by_cases bare : event.scope = none
  · cases hp : (snapshot s event).policy with
    | none => simp [resolve,ResolvedAuthority.scope,hp] at auth
    | some p =>
      cases p with
      | global =>
        simp only [resolve,ResolvedAuthority.scope,hp] at auth chosen
        exact .inl (Option.some.inj (chosen.symm.trans auth))
      | confined home =>
        have pinned {k : Asset} {hint : Hint}
            (ok : resolve (snapshot s event) event hint = some k) :
            k = {event with scope := some home} := by
          obtain ⟨v,eq,rfl⟩ := Option.map_eq_some_iff.mp ok
          simp only [ResolvedAuthority.scope,hp] at eq
          split at eq
          · cases eq; rfl
          · contradiction
        exact .inl ((pinned chosen).trans (pinned auth).symm)
      | restricted =>
        cases h with
        | none => exact .inl (Option.some.inj (chosen.symm.trans auth))
        | some d =>
          rw [restricted _ bare hp] at auth chosen
          obtain ⟨a,world,eq⟩ := Option.map_eq_some_iff.mp auth
          change s.world = some a at world
          change some {event with scope := some d} = some selected at chosen
          have selectedKey := (Option.some.inj chosen).symm
          by_cases same : d = a
          · subst d; exact .inl (selectedKey.trans eq)
          have routeA := coherent.trans world
          have universal : a = 0 := by
            by_cases zero : a = 0
            · exact zero
            · exact False.elim (same (Option.some.inj (Option.some.inj
                (read.symm.trans (directed bare routeA zero)))))
          subst a
          have absent : bareHome s event = some none := by simp [bareHome,bare,hp]
          have fallbackRead := (fallback bare (.inr routeA)).mp read
          rcases fallbackRead with ⟨_,found,_⟩ | ⟨_,u,answer,source⟩
          · rw [absent] at found; cases found
          · cases u with
            | none =>
              change route s = some d at source
              exact False.elim (same (Option.some.inj (source.symm.trans routeA)))
            | some v =>
              change some v = some d at source
              cases source
              exact .inr ⟨bare,hp,world,eq.symm,d,same,answer,selectedKey⟩
  · exact .inl (((ResolvedAuthority.identity chosen).2.2 bare).trans
      ((ResolvedAuthority.identity auth).2.2 bare).symm)

theorem coherent_user {s w actor event selected} (coherent : route s = s.world)
    (ok : user s w actor event = some selected) :
    (Allowed w actor selected ∧ resolve (snapshot s event) event none = some selected) ∨
    ∃ checked, Allowed w actor checked ∧ Rehint s event checked selected := by
  obtain ⟨_,checked,h,auth,allowed,read,chosen⟩ := user_iff.mp ok
  rcases choices coherent auth read chosen with rfl | changed
  · exact .inl ⟨allowed,auth⟩
  · exact .inr ⟨_,allowed,changed⟩

open ResolvedAuthority (beginLeg ready initialHint finish current)

/-- Fill the two ambient reads separately. The post-admission state is
a new input so account creation may change alias resolution. -/
def leg (before after : State) (l : Leg) : Leg :=
  { l with
    ctx := {l.ctx with snapshot := snapshot before l.ctx.event}
    mode := .ambient
    route := globalRoute before l.ctx.event
    first := transfer before l.ctx.event
    post := snapshot after l.ctx.event
    postRoute := globalRoute after l.ctx.event
    second := transfer after l.ctx.event }

private theorem start_gate {entry : Entry} {actor : Nat}
    (check : entry.check = some (.exactUser actor)) (c : Context) (ok : Bool) :
    beginLeg c ok entry =
      if ok then (authorityPolicy c (.exactUser actor)).map some else none := by
  cases entry with
  | protocolAuthorized => contradiction
  | userSource a => cases check; rfl
  | typed d =>
    cases check
    cases ok <;> cases h : authorityPolicy c (.exactUser actor) <;> simp [beginLeg,h]

private def start (l : Leg) (entry : Entry) : Option Asset := do
  let checked ← beginLeg l.ctx (ready l) entry
  let hint ← initialHint l
  select l.ctx.snapshot l.ctx.event hint checked

private theorem start_user {entry : Entry} {actor : Nat}
    (check : entry.check = some (.exactUser actor)) (s t : State) (l : Leg) :
    start (leg s t l) entry =
      if l.common then user s l.ctx.permissions actor l.ctx.event else none := by
  rw [start,start_gate check]
  have same : authorityPolicy (leg s t l).ctx (.exactUser actor) =
      authorityPolicy ⟨l.ctx.permissions,false,l.ctx.event,snapshot s l.ctx.event⟩
        (.exactUser actor) := rfl
  rw [same]
  cases common : l.common with
  | false => simp [leg,ready,common]
  | true =>
    cases r : globalRoute s l.ctx.event with
    | false => simp [leg,ready,common,user,r]
    | true =>
      cases which : authorityPolicy ⟨l.ctx.permissions,false,l.ctx.event,snapshot s l.ctx.event⟩
          (.exactUser actor) <;> simp [user,leg,common,ready,r,which,initialHint]

/-- A cached source still needs a successful second hint. Only a newly
created account causes a repeated route check and fresh resolution. -/
def Final (after : State) (event selected : Asset) (created : Bool) (key : Asset) : Prop :=
  ∃ h, transfer after event = some h ∧
    if created then globalRoute after event = true ∧
      resolve (snapshot after event) event h = some key
    else selected = key

private theorem finish_iff (s t : State) (l : Leg) (created : Bool) (k key : Asset) :
    finish (leg s t l) (ResolvedAuthority.retain (leg s t l).mode created k) = some key ↔
      Final t l.ctx.event k created key := by
  cases created <;> cases gate : globalRoute t l.ctx.event <;>
    cases read : transfer t l.ctx.event <;> simp [leg,finish,ResolvedAuthority.retain,Final,gate,read]

theorem current_iff {entry : Entry} {actor : Nat} {s t : State} {l : Leg} {key : Asset}
    (check : entry.check = some (.exactUser actor)) :
    current (leg s t l) entry = some key ↔
      l.common = true ∧ ∃ selected created,
        user s l.ctx.permissions actor l.ctx.event = some selected ∧
        l.admit selected = some created ∧ Final t l.ctx.event selected created key := by
  have regroup (a : Leg) :
      current a entry = (start a entry).bind fun k =>
        (a.admit k).bind fun created => finish a (ResolvedAuthority.retain a.mode created k) := by
    simp [current,start,Option.bind_assoc]
  rw [regroup,start_user check]
  cases h : l.common with
  | false => simp
  | true =>
    simp only [↓reduceIte,true_and,Option.bind_eq_some_iff,finish_iff]
    constructor
    · rintro ⟨k,read,c,admit,finish⟩
      exact ⟨k,c,read,admit,finish⟩
    · rintro ⟨k,c,read,admit,finish⟩
      exact ⟨k,read,c,admit,finish⟩

theorem second_failure {entry : Entry} {actor : Nat} {s t : State} {l : Leg}
    (check : entry.check = some (.exactUser actor))
    (failed : transfer t l.ctx.event = none) : current (leg s t l) entry = none := by
  cases h : current (leg s t l) entry with
  | none => rfl
  | some key =>
    obtain ⟨_,_,_,_,_,_,read,_⟩ := (current_iff check).mp h
    rw [failed] at read
    contradiction

theorem retained {entry : Entry} {actor : Nat} {s t : State} {l : Leg} {key : Asset}
    (check : entry.check = some (.exactUser actor)) (coherent : route s = s.world)
    (unchanged : ∀ k, l.admit k ≠ some true) (ok : current (leg s t l) entry = some key) :
    Allowed l.ctx.permissions actor key ∨ ∃ checked, Allowed l.ctx.permissions actor checked ∧
      Rehint s l.ctx.event checked key := by
  obtain ⟨_,k,c,selected,admitted,_,_,last⟩ := (current_iff check).mp ok
  cases c with
  | true => exact False.elim (unchanged k admitted)
  | false =>
    change k = key at last
    subst k
    exact (coherent_user coherent selected).imp_left And.left

end Fastpq.Security.RouteHint
