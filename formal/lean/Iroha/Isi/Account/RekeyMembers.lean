import Iroha.Isi.Account.RekeyRoles
import Iroha.Isi.Account.RekeyNative
import Iroha.Isi.Account.Reopen
import Iroha.Isi.Registry.LifecycleAccount

/-! The part of replace_account_controller after rekey_account_id has returned. Reads old
native state from before relocation. Signatory materialization can register bare accounts and
reopen retained retail wallets. The native spec and home fields denote the matching metadata
keys in the accounts table. The ordinary permission and multisig events are omitted. -/
namespace Iroha.Isi.Account.Rekey.Members
open Iroha.Isi.Account.Alias (Check check need put readResult readResult_within)
open Iroha.Isi.Registry.LifecycleAccount (execBare)
abbrev SignerState := Iroha.Isi.Registry.LifecycleAccount.State
abbrev Maintenance := Iroha.Isi.Asset.Maintenance.State
abbrev RolesState := Iroha.Isi.Registry.Permissions.State

structure Codec extends toNativeCodec : Native.Codec where
  role : Roles.RoleName
  /-- Canonical ordering of account keys during BTreeMap iteration. -/
  rank : AccountId → Nat
  recordEncodes : Native.Record → Bool
  membershipsEncode : List AccountId → Bool

structure State where
  native : Native.State
  memberships : AccountId → Option (Option (List AccountId))
  signers : SignerState
  maintenance : Maintenance
  fees : Reopen.PolicySource
  roles : RolesState
  domains : Nat → Option AccountId

def signersLens : Lens State SignerState where
  get := State.signers
  put s v := {s with signers := v}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def maintenanceLens : Lens State Maintenance where
  get := State.maintenance
  put s v := {s with maintenance := v}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def rolesLens : Lens State RolesState where
  get := State.roles
  put s v := {s with roles := v}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def toSpec (c : Codec) (quorum : UInt16) (members : List (Nat × UInt16)) : Check Native.Spec := do
  let mut out : List (AccountId × UInt8) := []
  for (key,weight) in members do
    let signer := c.account (.single key)
    check (weight.toNat ≤ 255) .malformed
    out := (signer,weight.toUInt8) :: out.filter (·.1 != signer)
  check (quorum != 0) .malformed
  return ⟨out.mergeSort (fun a b => c.rank a.1 ≤ c.rank b.1),quorum,3600000⟩

def domainOwner (s : State) (home : Option Nat) (active : AccountId) : Check AccountId :=
  match home with | none => .ok active | some d => need (s.domains d)

def registerSigner (owner active signer : AccountId) : Prog State Unit := do
  let w ← view
  unless signer == active || w.ledger.account signer do
    (execBare owner signer [("iroha:created_via","\"multisig\"")]).lift signersLens
    (Reopen.exec w.fam.fees signer).lift maintenanceLens

def next (c : Codec) (active : AccountId) (home : Option Nat) (target : Admission.Controller) :
    Prog State (Option Native.Record) := do
  match target with
  | .single _ => pure none
  | .multisig q members =>
    let spec ← readResult (toSpec c q members)
    let w ← view
    let owner ← readResult (domainOwner w.fam home active)
    seq (spec.signatories.map (fun m => registerSigner owner active m.1))
    return some ⟨active,home,spec⟩

def memberIds (r : Option Native.Record) : List AccountId :=
  (r.map (fun v => v.spec.signatories.map Prod.fst)).getD []

def sync (c : Codec) (s : State) (prior target : Option Native.Record) : Check State := do
  let removed := memberIds prior
  let added := memberIds target
  let keys := (removed ++ added).eraseDups.mergeSort (fun a b => c.rank a ≤ c.rank b)
  let mut rows := s.memberships
  for k in keys do
    let values : List AccountId ← match rows k with | none => pure [] | some bytes => need bytes .malformed
    let mut ms := values
    if let some old := prior then
      if removed.contains k then ms := ms.filter (· != old.account)
    if let some new := target then
      if added.contains k && !ms.contains new.account then ms := new.account :: ms
    ms := ms.mergeSort (fun a b => c.rank a ≤ c.rank b)
    if !ms.isEmpty then check (c.membershipsEncode ms) .malformed
    rows := put rows k (if ms.isEmpty then none else some (some ms))
  return {s with memberships := rows}

def store (c : Codec) (prior : Option Native.Record) (r : Native.Record) : Prog State Unit := do
  let w ← view
  require (w.ledger.account r.account) .notFound
  let m := w.fam.native
  let m := {m with specMeta := put m.specMeta r.account (some (some r.spec)),
                   homeMeta := put m.homeMeta r.account (some (some r.home))}
  require (c.recordEncodes r) .malformed
  let m := {m with native := put m.native r.account (some (some r))}
  let s ← readResult (sync c {w.fam with native := m} prior (some r))
  setFam s

def reconcile (c : Codec) (who active : AccountId) (prior target : Option Native.Record) :
    Prog State Unit := do
  let w ← view
  let home := (prior.bind (·.home)).orElse (fun _ => target.bind (·.home))
  let roleWorld : Roles.W := ⟨w.ledger,w.authz,w.fam.roles⟩
  let old ← readResult (Roles.resolve roleWorld (memberIds prior))
  let new ← readResult (Roles.resolve roleWorld (memberIds target))
  if prior.isSome then
    (Roles.commit (fun v => Roles.removePrior c.role v who active home old new target.isNone)).lift rolesLens
    if target.isNone then
      let m ← view
      let s ← readResult (sync c m.fam prior none)
      setFam s
      require (m.ledger.account active) .notFound
      modifyFam fun st =>
        {st with native := {st.native with
          specMeta := put st.native.specMeta active none
          homeMeta := put st.native.homeMeta active none}}
  if let some r := target then
    store c prior r
    let m ← view
    let owner ← readResult (domainOwner m.fam r.home r.account)
    (Roles.commit (fun v => Roles.configure c.role v owner r.account r.home
      (r.spec.signatories.map Prod.fst))).lift rolesLens

def finish (c : Codec) (who old active : AccountId) (prior : Option Native.Record)
    (target : Admission.Controller) : Prog State Unit := do
  if prior.isSome then
    modifyFam fun s => {s with native := {s.native with native := put s.native.native old none}}
  let r ← next c active (prior.bind (·.home)) target
  reconcile c who active prior r

def bounds : Effects := {fam := true, authz := true, registers := true, moves := true}

theorem liftBare (owner signer : AccountId) (m : Iroha.Isi.Registry.LifecycleAccount.Fields) :
    ((execBare owner signer m).lift signersLens).Within bounds := by
  apply Prog.Within.mono (c' := bounds) (h := (Iroha.Isi.Registry.LifecycleAccount.bare_within owner signer m).lift signersLens)
  · decide
  · decide
  · intro e; cases e <;> simp [Effects.allows, bounds]

theorem liftOpen (source : Reopen.PolicySource) (a : AccountId) :
    ((Reopen.exec source a).lift maintenanceLens).Within bounds := by
  apply Prog.Within.mono (c' := bounds) (h := (Reopen.exec_within source a).lift maintenanceLens)
  · decide
  · decide
  · intro e; cases e <;> simp [Effects.allows, bounds, Effects.transfers]

theorem liftRoles (p : Roles.W → Check Roles.W) :
    ((Roles.commit p).lift rolesLens).Within bounds := by
  apply Prog.Within.mono (c' := bounds) (h := (Roles.commit_within p).lift rolesLens)
  · decide
  · decide
  · intro e; cases e <;> simp [Effects.allows, bounds, Registry.Permissions.bounds]

theorem register_within (a b d : AccountId) : (registerSigner a b d).Within bounds := by
  unfold registerSigner
  effects [liftBare,liftOpen]

theorem registers_within (owner active : AccountId) (ms : List (AccountId × UInt8)) :
    (seq (ms.map (fun m => registerSigner owner active m.1))).Within bounds := by
  apply Prog.Within.seq
  simp only [List.forall_mem_map]
  intro m _
  exact register_within owner active m.1

theorem next_within (c : Codec) (active : AccountId) (d : Option Nat) (target : Admission.Controller) :
    (next c active d target).Within bounds := by
  cases target <;> unfold next <;> effects [registers_within,readResult_within]

theorem store_within (c : Codec) (p : Option Native.Record) (r : Native.Record) :
    (store c p r).Within bounds := by unfold store; effects [readResult_within]

theorem reconcile_within (c : Codec) (who a : AccountId) (p r : Option Native.Record) :
    (reconcile c who a p r).Within bounds := by
  unfold reconcile
  effects [readResult_within,liftRoles,store_within]

theorem finish_within (c : Codec) (who old active : AccountId) (p : Option Native.Record)
    (target : Admission.Controller) : (finish c who old active p target).Within bounds := by
  unfold finish
  effects [next_within,reconcile_within]

theorem conservation (h : (finish c who old active p t).run w = .ok ((),z)) :
    z.ledger.supply = w.ledger.supply := (finish_within ..).supply_eq rfl rfl rfl h

end Iroha.Isi.Account.Rekey.Members
