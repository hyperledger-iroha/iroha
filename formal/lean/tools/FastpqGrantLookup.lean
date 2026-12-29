import FastpqResolvedAuthority
import Fastpq.Security.TransferWire
import Std.Data.String.ToNat

/-! User debit lookup at a resolved AssetId. Rust compares Permission by
schema name and the exact stored Json text. It constructs both tokens after
the owner shortcut, and runs both iterators before combining their results.

The Base58 and I105 writers (including the chain discriminant) are parameters.
Only the queried components need separator exclusion and a left inverse.
The one-field canonical Json spelling assumes successful, unescaped writing.
State inputs are the predecessor fee policy, selected sponsorship bit, account
and role lookups and iterator contents in visitation order.
TODO: derive the component writers, State reads and successful allocation
and serialization from the compiled path. Probe lists record logical reads
and equality tests, not time, charges or memory effects. -/

-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_user_numeric_asset_source_authority(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_not_private_fee_custody(
-- Rust: crates/iroha_core/src/state.rs::fn account_permissions_iter<
-- Rust: crates/iroha_core/src/state.rs::fn account_roles_iter<
-- Rust: crates/iroha_executor_data_model_derive/src/permission.rs::pub fn impl_derive_permission(
-- Rust: crates/iroha_data_model/src/asset/id.rs::impl norito::json::FastJsonWrite for AssetId {
-- Rust: crates/iroha_primitives/src/json/custody.rs::impl PartialEq for Json {

namespace Fastpq.Security.GrantLookup
open TransactionAuth (Account actorId)
open TransferWire (Definition)
open TransferPolicy (Asset Permission World Allowed)

set_option maxHeartbeats 800000

structure Key where
  account : Account
  definition : Definition
  scope : Option UInt64
  deriving DecidableEq

def defId (d : Definition) := StatementBinding.name d.toList

def Key.project (k : Key) : Asset :=
  ⟨actorId k.account,defId k.definition,k.scope⟩

theorem wire (x : TransferWire.Fields) :
    (Key.mk x.source x.definition x.scope).project = (TransferWire.project x).source := rfl

theorem def_eq {x y : Definition} : defId x = defId y ↔ x = y :=
  ⟨fun h => Vector.toList_inj.mp (StatementBinding.name_eq h),fun h => h ▸ rfl⟩

theorem key_eq {k l : Key} : k.project = l.project ↔ k = l := by
  cases k; cases l
  simp only [Key.project,Asset.mk.injEq,Key.mk.injEq,def_eq]
  exact ⟨fun h => ⟨TransactionAuth.actor_eq h.1,h.2⟩,fun h => ⟨congrArg actorId h.1,h.2⟩⟩

abbrev Text := List Char

structure Render where
  i105 : Account → Text
  base58 : Definition → Text
  account : Text → Option Account
  definition : Text → Option Definition

structure Good (r : Render) (k : Key) : Prop where
  account : r.account (r.i105 k.account) = some k.account
  definition : r.definition (r.base58 k.definition) = some k.definition
  accountSep : '#' ∉ r.i105 k.account
  definitionSep : '#' ∉ r.base58 k.definition

structure Token where
  name : String
  payload : Text
  deriving DecidableEq

def suffix : Option UInt64 → Text
  | none => []
  | some d => '#' :: ("dataspace:".toList ++ d.toNat.repr.toList)

def literal (r : Render) (k : Key) : Text :=
  r.base58 k.definition ++ ('#' :: (r.i105 k.account ++ suffix k.scope))

private def json (pre body : Text) := pre ++ (body ++ ['"', '}'])

def exactAsset (r : Render) (k : Key) : Token :=
  ⟨"CanTransferAsset",json "{\"asset\":\"".toList (literal r k)⟩

def exactDefinition (r : Render) (d : Definition) : Token :=
  ⟨"CanTransferAssetWithDefinition",json "{\"asset_definition\":\"".toList (r.base58 d)⟩

/- The projection below is a proof device. It extracts candidates, then
requires exact reconstruction. No parsing is performed by the Rust check. -/
private def body (pre t : Text) : Text := ((t.drop pre.length).dropLast).dropLast

private theorem body_json (pre s : Text) : body pre (json pre s) = s := by
  simp [body,json]

private def cut : Text → Text × Option Text
  | [] => ([],none)
  | c :: cs =>
    if c = '#' then ([],some cs) else (c :: (cut cs).1,(cut cs).2)

private theorem cut_some (s t : Text) (h : '#' ∉ s) :
    cut (s ++ ('#' :: t)) = (s,some t) := by
  induction s with
  | nil => simp [cut]
  | cons c cs ih =>
    simp only [List.mem_cons,not_or] at h
    simp [cut,Ne.symm h.1,ih h.2]

private theorem cut_none (s : Text) (h : '#' ∉ s) : cut s = (s,none) := by
  induction s with
  | nil => rfl
  | cons c cs ih =>
    simp only [List.mem_cons,not_or] at h
    simp [cut,Ne.symm h.1,ih h.2]

private def readSuffix : Option Text → Option UInt64
  | none => none
  | some t => (String.ofList (t.drop "dataspace:".toList.length)).toNat?.map UInt64.ofNat

private theorem cut_scope (s : Text) (h : '#' ∉ s) (d : Option UInt64) :
    let p := cut (s ++ suffix d)
    p.1 = s ∧ readSuffix p.2 = d := by
  cases d with
  | none => simp [suffix,cut_none s h,readSuffix]
  | some u =>
    simp only [suffix,cut_some _ _ h,readSuffix,List.drop_left,String.ofList_toList,
      Nat.toNat?_repr,Option.map_some,UInt64.ofNat_toNat,and_self]

private def assetCandidate (r : Render) (t : Text) : Option Key := do
  let p := cut (body "{\"asset\":\"".toList t)
  let a := cut (← p.2)
  return ⟨← r.account a.1,← r.definition p.1,readSuffix a.2⟩

private theorem asset_read {r : Render} {k : Key} (ok : Good r k) :
    assetCandidate r (exactAsset r k).payload = some k := by
  obtain ⟨a,d⟩ := cut_scope _ ok.accountSep k.scope
  simp only [assetCandidate,exactAsset,body_json,literal,cut_some _ _ ok.definitionSep,
    bind,Option.bind,a,d,ok.account,ok.definition,pure]

theorem exact_asset_eq {r : Render} {k l : Key} (hk : Good r k) (hl : Good r l) :
    exactAsset r k = exactAsset r l ↔ k = l := by
  constructor
  · intro h
    exact Option.some.inj ((asset_read hk).symm.trans
      ((congrArg (fun t => assetCandidate r t.payload) h).trans (asset_read hl)))
  · rintro rfl
    rfl

theorem change_scope {r : Render} {k l : Key} (hk : Good r k) (hl : Good r l)
    (same : k.definition = l.definition) (diff : k.scope ≠ l.scope) :
    exactAsset r k ≠ exactAsset r l ∧ exactDefinition r k.definition = exactDefinition r l.definition :=
  ⟨fun eq => diff (congrArg Key.scope ((exact_asset_eq hk hl).mp eq)),
   congrArg (exactDefinition r) same⟩

private def fromAsset (r : Render) (t : Token) : Option Key :=
  (assetCandidate r t.payload).filter fun k => decide (t = exactAsset r k)

private def fromDef (r : Render) (t : Token) : Option Definition :=
  (r.definition (body "{\"asset_definition\":\"".toList t.payload)).filter fun d =>
    decide (t = exactDefinition r d)

/-- Any text, including unrelated or nonmatching permission content.
The single other class suffices for this transfer policy. -/
def classify (r : Render) (t : Token) : Permission :=
  match fromAsset r t with
  | some a => .asset a.project
  | none =>
    match fromDef r t with
    | some d => .definition (defId d)
    | none => .other 0

theorem asset_iff {r : Render} {k : Key} (ok : Good r k) (t : Token) :
    classify r t = .asset k.project ↔ t = exactAsset r k := by
  constructor
  · unfold classify
    split
    · rename_i a ha
      intro e
      have same := key_eq.mp (Permission.asset.inj e)
      subst a
      exact of_decide_eq_true (Option.filter_eq_some_iff.mp ha).2
    · split <;> simp
  · rintro rfl
    simp [classify,fromAsset,asset_read ok,Option.filter]

theorem definition_iff {r : Render} {k : Key} (ok : Good r k) (t : Token) :
    classify r t = .definition k.project.definition ↔ t = exactDefinition r k.definition := by
  constructor
  · unfold classify
    split
    · simp
    · split
      · rename_i d hd
        intro e
        have same := def_eq.mp (Permission.definition.inj e)
        subst d
        exact of_decide_eq_true (Option.filter_eq_some_iff.mp hd).2
      · simp
  · rintro rfl
    have miss : fromAsset r (exactDefinition r k.definition) = none := by
      unfold fromAsset
      cases assetCandidate r _ <;> simp [Option.filter,exactDefinition,exactAsset]
    rw [classify,miss]
    simp only [fromDef,exactDefinition,body_json,ok.definition]
    simp [Key.project,Option.filter]

/-- RoleId is a Name, represented here by its UTF-8 bytes. The state
functions use the injective byte labels of the corresponding map keys. -/
abbrev Role := List UInt8
def roleId (id : Role) := StatementBinding.name id

theorem role_eq {a b : Role} : roleId a = roleId b ↔ a = b :=
  ⟨StatementBinding.name_eq,fun e => e ▸ rfl⟩

structure Reads where
  privateFees : Bool
  beforeBlock : Option (Account × Definition)
  accountFound : Nat → Bool
  inherent : Nat → Option (List Token)
  roles : Nat → List Role
  grants : Nat → Option (List Token)

def direct (w : Reads) (a : Nat) : Option (List Token) :=
  if w.accountFound a then some ((w.inherent a).getD []) else none

def projectList (r : Render) (ts : Option (List Token)) :=
  ts.map (List.map (classify r))

def world (r : Render) (w : Reads) : World where
  privateFees := w.privateFees
  custody := w.beforeBlock.map (fun p => (actorId p.1,defId p.2))
  direct a := projectList r (direct w a)
  roles a := (w.roles a).map roleId
  grants id := projectList r (w.grants id)

inductive Event where
  | beforeBlock | selected | owner | construct
  | account | inherent | roles | role (id : Role)
  | asset (t : Token) | definition (t : Token)

structure Probe where
  pass : Bool
  trace : List Event

def probe (r : Render) (k : Key) (t : Token) : Probe :=
  if t = exactAsset r k then ⟨true,[.asset t]⟩
  else ⟨decide (t = exactDefinition r k.definition),[.asset t,.definition t]⟩

theorem probe_eq {r : Render} {k : Key} (ok : Good r k) (t : Token) :
    (probe r k t).pass = TransferPolicy.matchesKey k.project (classify r t) := by
  apply Bool.eq_iff_iff.mpr
  simp only [TransferPolicy.matchesKey,Bool.or_eq_true,decide_eq_true_eq,
    asset_iff ok,definition_iff ok,probe]
  split <;> simp_all

/-- Both layers of Rust's any stop immediately at a hit. -/
def walk {α} (f : α → Probe) : List α → Probe
  | [] => ⟨false,[]⟩
  | x :: xs =>
    let p := f x
    if p.pass then p
    else
      let q := walk f xs
      ⟨q.pass,p.trace ++ q.trace⟩

theorem walk_hit {α} {f : α → Probe} {x : α} (hit : (f x).pass = true) (xs : List α) :
    walk f (x :: xs) = f x := by simp [walk,hit]

theorem walk_eq {α} (f : α → Probe) (xs : List α) :
    (walk f xs).pass = xs.any fun x => (f x).pass := by
  induction xs with
  | nil => rfl
  | cons x xs ih => cases h : (f x).pass <;> simp [walk,h,ih]

def inspect (r : Render) (k : Key) (ts : Option (List Token)) :=
  walk (probe r k) (ts.getD [])

theorem inspect_eq {r : Render} {k : Key} (ok : Good r k) (ts : Option (List Token)) :
    (inspect r k ts).pass = TransferPolicy.held k.project (projectList r ts) := by
  cases ts <;> simp [inspect,walk_eq,TransferPolicy.held,projectList,List.any_map,
    Function.comp_def,probe_eq ok]

def roleProbe (r : Render) (w : Reads) (k : Key) (id : Role) : Probe :=
  let p := inspect r k (w.grants (roleId id))
  ⟨p.pass,.role id :: p.trace⟩

/-- These are distinct let bindings in Rust. A direct hit does not skip
account_roles_iter, even if its first role record is absent. -/
def delegated (r : Render) (w : Reads) (a : Account) (k : Key) : Probe :=
  let d := inspect r k (direct w (actorId a))
  let rs := walk (roleProbe r w k) (w.roles (actorId a))
  ⟨d.pass || rs.pass,[.construct,.account] ++
    (if w.accountFound (actorId a) then [.inherent] else []) ++
    d.trace ++ (.roles :: rs.trace)⟩

theorem direct_hit {r : Render} {w : Reads} {a : Account} {k : Key}
    (hit : (inspect r k (direct w (actorId a))).pass = true) :
    (delegated r w a k).pass = true ∧
      ∃ pre, (delegated r w a k).trace =
        pre ++ (.roles :: (walk (roleProbe r w k) (w.roles (actorId a))).trace) :=
  ⟨by simp [delegated,hit],⟨_,rfl⟩⟩

theorem delegated_eq {r : Render} {k : Key} (ok : Good r k) (w : Reads) (a : Account) :
    let v := world r w
    (delegated r w a k).pass =
      (TransferPolicy.held k.project (v.direct (actorId a)) ||
       (v.roles (actorId a)).any (fun id => TransferPolicy.held k.project (v.grants id))) := by
  simp [delegated,roleProbe,walk_eq,inspect_eq ok,world,List.any_map,Function.comp_def]

/-- The debit branch never consults the genesis credit fallback.
An unrelated account or definition skips the selection read. -/
def custody (w : Reads) (k : Key) : Probe :=
  if w.beforeBlock.any (fun p => decide (k.account ≠ p.1) || decide (k.definition ≠ p.2))
  then ⟨true,[.beforeBlock]⟩
  else ⟨!w.privateFees,[.beforeBlock,.selected]⟩

private theorem account_eq {x y : Account} : actorId x = actorId y ↔ x = y :=
  ⟨TransactionAuth.actor_eq,fun h => h ▸ rfl⟩

theorem custody_eq (r : Render) (w : Reads) (k : Key) :
    (custody w k).pass = TransferPolicy.free (world r w) k.project := by
  cases h : w.beforeBlock with
  | none => simp [custody,h,world,TransferPolicy.free]
  | some p =>
    apply Bool.eq_iff_iff.mpr
    simp only [custody,TransferPolicy.free,world,Key.project,h,Option.map_some,Option.any]
    by_cases a : k.account = p.1 <;> by_cases b : k.definition = p.2 <;>
      simp [a,b,account_eq,def_eq]

def ensure (r : Render) (w : Reads) (a : Account) (k : Key) : Probe :=
  let g := custody w k
  if g.pass then
    let pre := g.trace ++ [.owner]
    if k.account = a then ⟨true,pre⟩
    else
      let p := delegated r w a k
      ⟨p.pass,pre ++ p.trace⟩
  else g

theorem reserved (r : Render) (w : Reads) (a : Account) (k : Key)
    (enabled : w.privateFees = true)
    (h : w.beforeBlock = none ∨ w.beforeBlock = some (k.account,k.definition)) :
    ensure r w a k = ⟨false,[.beforeBlock,.selected]⟩ := by
  rcases h with h|h <;> simp [ensure,custody,h,enabled]

theorem owner (r : Render) (w : Reads) (k : Key) (free : (custody w k).pass = true) :
    ensure r w k.account k = ⟨true,(custody w k).trace ++ [.owner]⟩ := by
  simp [ensure,free]

theorem check_eq {r : Render} {k : Key} (ok : Good r k) (w : Reads) (a : Account) :
    (ensure r w a k).pass = TransferPolicy.check (world r w) (actorId a) k.project := by
  have id : k.project.account = actorId a ↔ k.account = a := account_eq
  unfold ensure TransferPolicy.check
  rw [← custody_eq r]
  cases g : (custody w k).pass <;> by_cases h : k.account = a <;>
    simp [g,id,h,delegated_eq ok]

theorem allowed_iff {r : Render} {k : Key} (ok : Good r k) (w : Reads) (a : Account) :
    (ensure r w a k).pass = true ↔ Allowed (world r w) (actorId a) k.project := by
  rw [check_eq ok,TransferPolicy.check_iff]

/-- The second user check in PreparedNumericTransferPlan::prepare,
following a successful first check. Protocol-authorized legs are separate. -/
def routed (r : Render) (w : Reads) (a : Account) (checked final : Key) : Probe :=
  if checked = final then ⟨true,[]⟩ else ensure r w a final

theorem skip {checked final : Key} (r : Render) (w : Reads) (a : Account)
    (same : checked.project = final.project) :
    routed r w a checked final = ⟨true,[]⟩ := by
  simp [routed,key_eq.mp same]

theorem changed {checked final : Key} (r : Render) (w : Reads) (a : Account)
    (different : checked.scope ≠ final.scope) :
    routed r w a checked final = ensure r w a final := by
  have ne : checked ≠ final := fun eq => different (congrArg Key.scope eq)
  simp [routed,ne]

/-- Only the equal-key branch needs the read frame condition. If the key
changes the second authorization uses the then-current world. -/
theorem routed_iff {r s : Render} {w v : Reads} {a : Account} {checked final : Key}
    (first : Good r checked) (last : Good s final)
    (passed : (ensure r w a checked).pass = true)
    (stable : checked.project = final.project → world r w = world s v) :
    (routed s v a checked final).pass = true ↔
      Allowed (world s v) (actorId a) final.project := by
  unfold routed
  split
  · rename_i eq
    subst final
    rw [← stable rfl]
    exact ⟨fun _ => (allowed_iff first w a).mp passed,fun _ => rfl⟩
  · exact allowed_iff last v a

theorem reuse {r s : Render} {w v : Reads} {a : Account} {checked final : Key}
    (first : Good r checked) (last : Good s final)
    (passed : (ensure r w a checked).pass = true)
    (same : checked.project = final.project) (stable : world r w = world s v) :
    routed s v a checked final = ⟨true,[]⟩ ∧
    (ensure s v a final).pass = true := by
  refine ⟨skip s v a same,?_⟩
  rw [check_eq last,← same,← stable,← check_eq first]
  exact passed

/-- This characterization needs neither address decoder. It applies to
arbitrary stored texts, including tokens not produced by a typed writer. -/
def HasToken (r : Render) (k : Key) (ts : Option (List Token)) : Prop :=
  exactAsset r k ∈ ts.getD [] ∨ exactDefinition r k.definition ∈ ts.getD []

theorem inspect_iff (r : Render) (k : Key) (ts : Option (List Token)) :
    (inspect r k ts).pass = true ↔ HasToken r k ts := by
  have one (t : Token) : (probe r k t).pass = true ↔
      t = exactAsset r k ∨ t = exactDefinition r k.definition := by
    unfold probe
    split <;> simp_all
  simp only [inspect,walk_eq,List.any_eq_true,one,HasToken]
  constructor
  · rintro ⟨t,mem,rfl|rfl⟩
    · exact .inl mem
    · exact .inr mem
  · rintro (mem|mem)
    · exact ⟨_,mem,.inl rfl⟩
    · exact ⟨_,mem,.inr rfl⟩

theorem delegated_iff (r : Render) (w : Reads) (a : Account) (k : Key) :
    (delegated r w a k).pass = true ↔
      (w.accountFound (actorId a) = true ∧ HasToken r k (w.inherent (actorId a))) ∨
      ∃ id ∈ w.roles (actorId a), HasToken r k (w.grants (roleId id)) := by
  simp only [delegated,Bool.or_eq_true,walk_eq,List.any_eq_true,roleProbe,inspect_iff]
  cases h : w.accountFound (actorId a) <;> simp [direct,h,HasToken]

/-- Link the user branch to the successful unhinted resolution and lookup.
An unresolved event cannot be admitted by a permission alone. -/
theorem authorized_iff {r : Render} {w : Reads} {k : Key}
    (ok : Good r k) (c : ResolvedAuthority.Context) (a : Account)
    (reads : c.permissions = world r w) :
    ResolvedAuthority.authorityPolicy c (.exactUser (actorId a)) = some k.project ↔
      ResolvedAuthority.resolve c.snapshot c.event none = some k.project ∧
      (ensure r w a k).pass = true := by
  rw [ResolvedAuthority.authorized_iff,allowed_iff ok]
  simp only [ResolvedAuthority.Eligible,reads]

end Fastpq.Security.GrantLookup
