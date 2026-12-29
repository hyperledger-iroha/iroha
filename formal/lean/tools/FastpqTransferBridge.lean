import FastpqTransferAuthority
import Fastpq.Security.BlockReader

/-! Independent replay of the registered ordinary transfer handler beside
the two-update AIR. The caller supplies the authenticated initial World,
authority, instruction, asset-incarnation numbering, key allocation and
leaf function. The proof checks the selected paths and normalized values
against the plan computed by that same instruction. It does not infer a
signature, permission or original state from a digest. -/

namespace Fastpq.Security.TransferBridge
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric
open Fastpq.SmtFixedRows QuantityWords FieldRealization FixedAirInputs
open EffectExecution (Entry pair)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

/-- Retain the plan just before the registered handler discards it. -/
def inspect (a : AccountId) (s : AssetKey) (t : AccountId) (q : Nat) :
    Prog Numeric.State Plan := do
  let dst := AssetKey.mk t s.definition .global
  let _ ← read (fun w => transferOwner w a s)
  let p ← prepare a s dst q true (ordinaryReceive a dst q) .payment none
  let hash ← read (fun w => lookup w.fam.callHash .policy)
  wrap a hash p
  return p

def Execution (a : AccountId) (s : AssetKey) (t : AccountId) (q : Nat) (w : W) (p : Plan) (v : W) :=
  let dst := AssetKey.mk t s.definition .global
  ∃ key m hash, transferOwner w a s = .ok key ∧
    Prepared a s dst q true (ordinaryReceive a dst q) .payment none w p m ∧
    lookup m.fam.callHash .policy = .ok hash ∧
    Transcript.Wrapped transcriptLens maintenanceLens a hash [p.toTranscript] (applyPlan p false) m () v

theorem inspect_ok (a s t q w p v) :
    (inspect a s t q).run w = .ok (p,v) ↔ Execution a s t q w p v := by
  isi_ok [inspect,Execution,read_ok,prepare_ok,wrap,Transcript.wrap_ok]
  grind

/-- Recording the plan preserves all successes and their exact output Worlds. -/
theorem faithful (a s t q w v) :
    (Transfer.exec a s t q).run w = .ok ((),v) ↔
      ∃ p, (inspect a s t q).run w = .ok (p,v) := by
  simp only [Transfer.ok, Transfer.Transition, inspect_ok, Execution]
  constructor
  · rintro ⟨k,p,m,h,ok⟩; exact ⟨p,k,m,h,ok⟩
  · rintro ⟨p,k,m,h,ok⟩; exact ⟨k,p,m,h,ok⟩

/-- The ISI model counts units of 10⁻²⁸. FASTPQ uses the chosen common scale. -/
def amount (u : Units) : Nat := units u * 10 ^ (Iroha.maxScale - u.scale.val)

structure Context where
  asset : AssetDefId → Nat
  path : AssetKey → UInt32
  hash : UInt32 → Units → Digest

def sameUpdates (x y : Fin 2 → Update) : Bool :=
  decide (∀ i : Fin 2, (x i).path = (y i).path ∧
    ∀ j : Fin 8, (x i).oldLeaf j = (y i).oldLeaf j ∧ (x i).newLeaf j = (y i).newLeaf j)

theorem sameUpdates_iff (x y) : sameUpdates x y = true ↔ x = y := by
  rw [sameUpdates,decide_eq_true_eq]
  constructor
  · intro h
    funext i
    have a := funext (fun j => ((h i).2 j).1)
    have b := funext (fun j => ((h i).2 j).2)
    have c := (h i).1
    cases hx : x i <;> cases hy : y i <;> simp_all only
  · rintro rfl; exact fun i => ⟨rfl,fun j => ⟨rfl,rfl⟩⟩

/-- The plan supplies the actual debit key. A bare source can resolve to
a different scope after routing. The proof below recovers the resolution
from preparation rather than requiring equality to the unhinted key. -/
def Matches (c : Context) (s : AssetKey) (t : AccountId) (p : Plan) (e : Entry) :=
  p.source.account = s.account ∧ p.destination.account = t ∧
  p.source.definition = s.definition ∧ p.destination.definition = s.definition ∧
  e.asset = c.asset s.definition ∧ e.first.path = c.path p.source ∧
  e.second.path = c.path p.destination ∧
  (e.first.path = e.second.path ↔ p.source = p.destination) ∧
  amount e.amount = p.amount ∧ amount e.first.before = p.delta.beforeSource ∧
  amount e.first.afterValue = p.delta.afterSource ∧
  amount e.second.before = p.delta.beforeDestination ∧
  amount e.second.afterValue = p.delta.afterDestination

instance (c s t p e) : Decidable (Matches c s t p e) := by
  unfold Matches
  infer_instance

/-- Only the two paths are read. For a self-transfer the initial value is
the source balance, and the credit reads the debit's output. -/
def beforeState (e : Entry) : EffectExecution.State :=
  fun i => if i = e.first.path then e.first.before else e.second.before

/-- Replay the registered transfer, then check the entry against its plan
and both complete leaf pairs against the public statement. -/
def check (c : Context) (a : AccountId) (s : AssetKey) (t : AccountId) (q : Nat)
    (w : W) (e : Entry) (src : Checked) : Bool :=
  match (inspect a s t q).run w with
  | .error _ => false
  | .ok (p,_) =>
    match e.kind with
    | .transfer =>
      decide (Matches c s t p e) &&
      (EffectExecution.applyEntry (beforeState e) e).isSome &&
      sameUpdates src.statement.updates (pair c.hash e)
    | _ => false

/-- Acceptance is exactly a successful plan with these matching rows. -/
theorem replay_iff {c a s t q w e src} : check c a s t q w e src = true ↔
    ∃ p v afterState, (inspect a s t q).run w = .ok (p,v) ∧
      Matches c s t p e ∧ e.kind = .transfer ∧
      EffectExecution.applyEntry (beforeState e) e = some afterState ∧
      src.statement.updates = pair c.hash e := by
  constructor
  · intro ok
    unfold check at ok
    cases h : (inspect a s t q).run w with
    | error _ => simp [h] at ok
    | ok r =>
      obtain ⟨p,v⟩ := r
      rw [h] at ok
      cases hk : e.kind <;> simp [hk,Option.isSome_iff_exists,sameUpdates_iff] at ok
      obtain ⟨⟨ha,⟨after,hb⟩⟩,hc⟩ := ok
      exact ⟨p,v,after,rfl,ha,rfl,hb,hc⟩
  · rintro ⟨p,v,after,h,matched,kind,applyOk,updates⟩
    simp [check,h,kind,matched,applyOk,sameUpdates_iff,updates]

private theorem aligned_of_run {p x y} (h : (principal p).run x = .ok ((),y)) :
    BalanceEquations x.ledger p.source p.destination p.amount p.delta := by
  unfold principal at h
  simp only [Iroha.run_bind,Iroha.run_view] at h
  cases hc : applyChecks x p with
  | error e => simp [hc,readResult] at h
  | ok rows =>
    cases ha : aligned x.ledger p <;> simp [hc,ha,readResult] at h
    simpa [aligned,BalanceEquations,and_assoc] using ha

/-- The two FASTPQ rows are the principal. Fees and admission need the
full instruction trace, so the two conservation laws are kept separate. -/
structure Admitted (c : Context) (a : AccountId) (s : AssetKey) (t : AccountId) (q : Nat)
    (w : W) (e : Entry) (p : Plan) (v x y : W) : Prop where
  run : (Transfer.exec a s t q).run w = .ok ((),v)
  recorded : (inspect a s t q).run w = .ok (p,v)
  matched : Matches c s t p e
  transfer : e.kind = .transfer
  submitted : sourceAuthority w a s = true
  initial : ∃ key, Routing.resolve w.fam.routing w.ledger s = .ok key ∧
    sourceAuthority w a key = true
  resolved : ∃ admitted hint,
    (ordinaryReceive a ⟨t,s.definition,.global⟩ q).run w = .ok ((),admitted) ∧
    Routing.sourceHint admitted.fam.routing admitted.ledger s = .ok hint ∧
    Routing.resolve admitted.fam.routing admitted.ledger s hint = .ok p.source ∧
    sourceAuthority admitted a p.source = true
  authorized : sourceAuthority w a p.source = true
  positive : 0 < q
  quantity : amount e.amount = q
  conservation : ∀ d, v.ledger.supply d + burnedBy d ((Transfer.exec a s t q).trace w) =
    w.ledger.supply d
  moved : (principal p).run x = .ok ((),y)
  equations : BalanceEquations x.ledger p.source p.destination q p.delta
  supply : y.ledger.supply = x.ledger.supply
  sourceBefore : x.ledger.amount p.source = amount e.first.before
  destinationBefore : amount e.second.before =
    if p.source = p.destination then amount e.first.afterValue else x.ledger.amount p.destination
  sourceAfter : y.ledger.amount p.source =
    if p.source = p.destination then amount e.second.afterValue else amount e.first.afterValue
  destinationAfter : y.ledger.amount p.destination = amount e.second.afterValue
  frame : ∀ k, k ≠ p.source → k ≠ p.destination → y.ledger.amount k = x.ledger.amount k

theorem authorized {c a s t q w e src} (ok : check c a s t q w e src = true) :
    ∃ p v x y, Admitted c a s t q w e p v x y := by
  obtain ⟨p,v,_,recorded,hm,kind,_,_⟩ := replay_iff.mp ok
  have hv := (faithful a s t q w v).mpr ⟨p,recorded⟩
  have initial := Transfer.authority _ _ _ _ _ _ hv
  obtain ⟨_,m,_,owner,prep,_,wrapped⟩ := (inspect_ok ..).mp recorded
  have ha := TransferAuthority.preworld owner prep
  obtain ⟨_,admitted,⟨srcKey,dstKey⟩,_,_,receive,checked,_,_,finish⟩ := prep
  obtain ⟨movement,permission⟩ := (routedMovement_ok ..).mp checked
  obtain ⟨hint,read,chosen⟩ := TransferAuthority.routed movement
  change Routing.resolve admitted.fam.routing admitted.ledger s hint = .ok srcKey at chosen
  have final : p.source = srcKey := (prepared_endpoints finish).1
  rw [← final] at chosen
  have pass : sourceAuthority admitted a p.source = true := by
    rw [final]
    exact permission rfl
  have hq := (prepared_endpoints finish).2.2
  obtain ⟨_,_,_,_,_,_,body,_⟩ := wrapped
  obtain ⟨_,_,x,y,_,_,_,moveOk,_⟩ := applyPlan_window body
  have bal := aligned_of_run moveOk
  obtain ⟨supply,move⟩ := principal_conservation moveOk
  obtain ⟨_,_,_,_,_,_,_,_,am,bs,asrc,bd,ad⟩ := id hm
  obtain ⟨hb,sub,dest,add⟩ := id bal
  have source : x.ledger.amount p.source = p.delta.beforeSource := by simp [Ledger.amount,hb]
  have debit := checkedSub_eq_some.mp sub
  have credit := (checkedAdd_eq_some.mp add).2
  refine ⟨p,v,x,y,hv,recorded,hm,kind,TransferAuthority.submitted owner,initial,
    ⟨admitted,hint,receive,read,chosen,pass⟩,ha,Nat.pos_of_ne_zero (Transfer.positive hv),am.trans hq,
    Transfer.conservation _ _ _ _ _ _ hv,moveOk,hq ▸ bal,supply,?_,?_,?_,?_,?_⟩
  · exact source.trans bs.symm
  · rw [bd,asrc,dest]
  · rw [move,asrc,ad]
    by_cases same : p.source = p.destination
    · rw [if_pos same] at dest
      rw [if_pos same,if_pos same,source]; omega
    · simp [same,source,debit.2.2]
  · rw [move,ad]
    by_cases same : p.source = p.destination
    · rw [if_pos same] at dest
      rw [if_pos same,← same,source]; omega
    · rw [if_neg same] at dest
      simp [same,Ne.symm same,credit,dest]
  · intro k hs hd
    rw [move]
    simp [hs,hd]

open LedgerRows (Run old fresh liftDigest Witness Columns)

/-- For every pointwise witness on a checked transfer, the four physical
leaf ports correspond to the debit and credit of the authorized plan, in
order. The state root between legs is shared even when keys coincide. -/
theorem witness {profile : Verifier.Profile Base Extension} {src : Checked}
    {program : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    {r : Columns} (air : Witness profile program sheet src.statement r)
    {c a s t q w e} (ok : check c a s t q w e src = true) :
    let trace := LedgerRows.project profile src.statement r
    ∃ p v x y, Admitted c a s t q w e p v x y ∧
      Fastpq.Effects.Valid (EffectExecution.view e) ∧
      Nonempty (Run src.statement trace) ∧
      old trace 0 = liftDigest (c.hash (c.path p.source) e.first.before) ∧
      fresh trace 0 = liftDigest (c.hash (c.path p.source) e.first.afterValue) ∧
      old trace 32768 = liftDigest (c.hash (c.path p.destination) e.second.before) ∧
      fresh trace 32768 = liftDigest (c.hash (c.path p.destination) e.second.afterValue) ∧
      old trace 32767 = liftDigest src.statement.roots.oldRoot ∧
      old trace 65535 = fresh trace 32767 ∧
      fresh trace 65535 = liftDigest src.statement.roots.newRoot := by
  obtain ⟨p,v,x,y,admitted⟩ := authorized ok
  obtain ⟨_,_,_,_,_,_,applied,updates⟩ := replay_iff.mp ok
  obtain ⟨valid,_,_,_⟩ := EffectExecution.applied applied
  obtain ⟨run⟩ := LedgerRows.all_runs (s := src) air
  have debit := LedgerRows.leaves run 0
  have credit := LedgerRows.leaves run 1
  rw [updates] at debit credit
  obtain ⟨_,_,_,_,_,left,right,_⟩ := admitted.matched
  refine ⟨p,v,x,y,admitted,valid,⟨run⟩,?_,?_,?_,?_,?_,?_,LedgerRows.final_root run⟩
  · rw [← left]; exact debit.1
  · rw [← left]; exact debit.2
  · rw [← right]; exact credit.1
  · rw [← right]; exact credit.2
  · rw [LedgerRows.prior_root run (.inl rfl)]
    exact LedgerRows.startAt run 32767 (by decide)
  · rw [LedgerRows.prior_root run (.inr rfl)]
    exact LedgerRows.startAt run 65535 (by decide)

#check faithful
#print axioms faithful
#check replay_iff
#print axioms replay_iff
#check authorized
#print axioms authorized
#check witness
#print axioms witness

/-- The private fee setting and its independent custody lookup are
additional inputs to the Rust source policy, distinct from reserve rows. -/
structure Custody where
  enabled : Bool
  pair : Option (Nat × Nat)

def clear (fee : Custody) (k : AssetKey) : Bool :=
  !fee.enabled || fee.pair.any fun p =>
    decide (k.account.id ≠ p.1) || decide (k.definition.id ≠ p.2)

def asset (k : AssetKey) : TransferPolicy.Asset :=
  ⟨k.account.id,k.definition.id,match k.scope with
    | .global => none
    | .dataspace d => some d.id.toUInt64⟩

def fits (k : AssetKey) : Prop :=
  match k.scope with
  | .global => True
  | .dataspace d => d.id < 2^64

def decode (k : TransferPolicy.Asset) : AssetKey :=
  ⟨⟨k.account⟩,⟨k.definition⟩,match k.scope with
    | none => .global
    | some d => .dataspace ⟨d.toNat⟩⟩

theorem decode_asset (k : AssetKey) (h : fits k) : decode (asset k) = k := by
  rcases k with ⟨a,d,_|⟨i⟩⟩
  · rfl
  · cases i with | mk i =>
      change i < 2^64 at h
      simp [decode,asset,Nat.toUInt64,Nat.mod_eq_of_lt h]

def exactGrant (k : AssetKey) : Perm := ⟨"CanTransferAsset",tokenKey k⟩
def definitionGrant (k : AssetKey) : Perm := ⟨"CanTransferAssetWithDefinition",[k.definition.id]⟩

/-- Project a single permission for one resolved source query. Unrelated
tokens remain inert, including grants on a different balance scope. -/
def projectGrant (k : AssetKey) (p : Perm) : TransferPolicy.Permission :=
  if p = exactGrant k then .asset (asset k)
  else if p = definitionGrant k then .definition k.definition.id
  else .other 0

def hasGrant (k : AssetKey) (ps : List Perm) : Bool :=
  ps.contains (exactGrant k) || ps.contains (definitionGrant k)

theorem projected_grants (k : AssetKey) (ps : List Perm) :
    (ps.map (projectGrant k)).any (TransferPolicy.matchesKey (asset k)) = hasGrant k ps := by
  induction ps with
  | nil => rfl
  | cons p ps ih =>
    rw [List.map_cons,List.any_cons,ih]
    by_cases x : p = exactGrant k <;> by_cases y : p = definitionGrant k <;>
      simp [projectGrant,TransferPolicy.matchesKey,x,y,asset,hasGrant,eq_comm] <;> grind

def policy (fee : Custody) (w : W) (k : AssetKey) : TransferPolicy.World where
  privateFees := fee.enabled
  custody := fee.pair
  direct i := if w.ledger.account ⟨i⟩ then some ((w.authz.direct ⟨i⟩).map (projectGrant k)) else none
  roles i := (w.authz.roles ⟨i⟩).map RoleId.id
  grants r := (w.authz.rolePerms ⟨r⟩).map (List.map (projectGrant k))

theorem role_grants (k : AssetKey) (rs : List RoleId) (w : W) (fee : Custody) :
    (rs.map RoleId.id).any (fun r => TransferPolicy.held (asset k) ((policy fee w k).grants r)) =
      rs.any (fun r => (w.authz.rolePerms r).any (hasGrant k)) := by
  induction rs with
  | nil => rfl
  | cons r rs ih =>
    rw [List.map_cons,List.any_cons,List.any_cons,ih]
    cases r with
    | mk i =>
      cases h : w.authz.rolePerms ⟨i⟩ <;>
        simp only [policy,TransferPolicy.held,h,Option.map,Option.any,projected_grants]

theorem policy_check (fee : Custody) (w : W) (a : AccountId) (k : AssetKey) :
    TransferPolicy.check (policy fee w k) a.id (asset k) =
      (clear fee k && sourceAuthority w a k) := by
  have free : TransferPolicy.free (policy fee w k) (asset k) = clear fee k := by
    unfold TransferPolicy.free clear
    exact Bool.or_comm _ _
  have direct : TransferPolicy.held (asset k) ((policy fee w k).direct a.id) =
      (w.ledger.account a && hasGrant k (w.authz.direct a)) := by
    cases a with
    | mk i =>
      cases h : w.ledger.account ⟨i⟩ <;>
        simp [policy,TransferPolicy.held,h,projected_grants,-List.any_map]
  have roles := role_grants k (w.authz.roles a) w fee
  have owner : (asset k).account = a.id ↔ a = k.account := by
    cases a; rcases k with ⟨⟨_⟩,_,_⟩; simp [asset,eq_comm]
  unfold TransferPolicy.check
  rw [free,direct,show (policy fee w k).roles a.id = (w.authz.roles a).map RoleId.id from rfl,roles]
  change _ = (clear fee k && ((a == k.account || (w.ledger.account a &&
    hasGrant k (w.authz.direct a))) || (w.authz.roles a).any
      (fun r => (w.authz.rolePerms r).any (hasGrant k))))
  simp only [owner]
  cases clear fee k <;> by_cases eq : a = k.account <;> simp [eq]
  have ne : (a == k.account) = false := Bool.eq_false_iff.mpr (fun h => eq (beq_iff_eq.mp h))
  simp [ne]

#print axioms decode_asset
#print axioms projected_grants
#print axioms role_grants
#print axioms policy_check

/-- The fixed source identity, caller context and roots are independent
of the replay. The dictionary covers just the two touched allocations. -/
structure Public where
  fee : Custody
  identity : NoritoProof.Bytes
  context : NoritoProof.Bytes
  roots : AirEvaluator.Statement

def dictionary (c : Context) (p : Plan) (i : UInt32) : Option TransferPolicy.Asset :=
  if i = c.path p.source then some (asset p.source)
  else if i = c.path p.destination then some (asset p.destination)
  else none

def request (u : Public) (c : Context) (w : W) (a : AccountId) (p : Plan) (e : Entry) :
    TransferAdmission.Request :=
  ⟨policy u.fee w p.source,a.id,asset p.source,asset p.destination,dictionary c p,
    c.asset p.source.definition,beforeState e,e,c.hash,u.roots,u.identity,u.context⟩

theorem admission {src : StatementBinding.Source} {u : Public} {c a s t q w e p v x y}
    (ok : check c a s t q w e src.fixed = true)
    (ad : Admitted c a s t q w e p v x y)
    (fee : clear u.fee p.source = true)
    (hs : fits p.source) (hd : fits p.destination)
    (ident : src.identity = u.identity) (caller : src.caller = some u.context)
    (roots : src.fixed.statement.roots = u.roots) :
    TransferAdmission.gate (request u c w a p e) src = true := by
  obtain ⟨_,_,_,_,_,_,exec,updates⟩ := replay_iff.mp ok
  obtain ⟨_,_,sd,dd,inc,left,right,alias,_⟩ := ad.matched
  have pos : 0 < units e.amount := by
    apply Nat.pos_of_ne_zero
    intro zero
    have q0 := ad.quantity
    simp [amount,zero] at q0
    exact (Nat.ne_of_gt ad.positive) q0.symm
  apply (TransferAdmission.gate_iff ..).mpr
  refine ⟨(TransferPolicy.check_iff ..).mp ?_,?_,?_⟩
  · exact (policy_check u.fee w a p.source).trans (by rw [fee,ad.authorized]; rfl)
  · refine ⟨ident,caller,?_,ad.transfer,?_,?_,?_,?_,?_,pos⟩
    · change src.fixed.statement = ⟨u.roots,pair c.hash e⟩
      rw [← roots,← updates]
    · change e.asset = c.asset p.source.definition
      rw [sd,inc]
    · exact congrArg AssetDefId.id (sd.trans dd.symm)
    · change dictionary c p e.first.path = some (asset p.source)
      simp [dictionary,left]
    · change dictionary c p e.second.path = some (asset p.destination)
      unfold dictionary
      by_cases h : e.second.path = c.path p.source
      · rw [if_pos h,alias.mp (left.trans h.symm)]
      · rw [if_neg h,if_pos right]
    · exact alias.trans ⟨congrArg asset,fun eq => by
        change asset p.source = asset p.destination at eq
        rw [← decode_asset _ hs,← decode_asset _ hd,eq]⟩
  · obtain ⟨_,_,_,rfl⟩ := EffectExecution.applied exec
    exact exec

#print axioms admission

/-- The external checks are independent of the permission decision.
They concern only custody and the widths of the two resolved scopes. -/
def eligible (u : Public) (a : AccountId) (s : AssetKey) (t : AccountId) (q : Nat) (w : W) : Prop :=
  ∀ p v, (inspect a s t q).run w = .ok (p,v) →
    clear u.fee p.source = true ∧ fits p.source ∧ fits p.destination

theorem admitted_witness {profile : Verifier.Profile Base Extension}
    {program : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    {src : StatementBinding.Source} {r : Columns}
    (air : Witness profile program sheet src.fixed.statement r)
    {u : Public} {c a s t q w e} (ok : check c a s t q w e src.fixed = true)
    (eligiblePlan : eligible u a s t q w)
    (ident : src.identity = u.identity) (caller : src.caller = some u.context)
    (roots : src.fixed.statement.roots = u.roots) :
    ∃ p v x y, Admitted c a s t q w e p v x y ∧
      TransferAdmission.Corresponds (request u c w a p e) profile program sheet src r := by
  obtain ⟨p,v,x,y,ad⟩ := authorized ok
  obtain ⟨fee,hs,hd⟩ := eligiblePlan p v ad.recorded
  exact ⟨p,v,x,y,ad,TransferAdmission.every_witness.mp
    ⟨admission ok ad fee hs hd ident caller roots,air⟩⟩

#check admitted_witness
#print axioms admitted_witness

/-- The resolver may choose a scope for a global source. An explicit
data space must survive resolution unchanged. -/
theorem scope_preserved {s l k hint r} (ok : Routing.resolve s l k hint = .ok r) :
    (asset k).scope = none ∨ (asset k).scope = (asset r).scope := by
  rcases k with ⟨a,d,_ | space⟩
  · exact .inl rfl
  right
  unfold Routing.resolve at ok
  simp only [bind, Except.bind, pure, Except.pure, Iroha.Isi.Asset.check, lookup] at ok
  repeat' first | split at ok | contradiction | cases ok; rfl
  all_goals simp_all [asset] <;> grind

/-- Compare the archived effect with the concrete instruction's plan.
The handler itself supplies the resolved accounts, asset and amount. -/
def selected (d : AuthenticatedExecution.Evidence) (u : Public) (c : Context)
    (w : W) (a : AccountId) (p : Plan) (e : Entry) : Prop :=
  let o := d.origin
  let i := d.ordinal
  SourceAdmission.Matches (2^64-1) o.tape o.inputs o.leaf ∧
  o.leaf.entry.kind = .executionCall ∧ o.rows.length = 2 * o.tape.effects.length ∧
  (∀ z ∈ o.intermediate, SmtFixedRows.marker z = true) ∧
  o.tape.effects[i.toNat]? = some (EffectSelection.expected o i (request u c w a p e)) ∧
  EffectFrame.select (EffectSelection.batch o) i = some u.context ∧ u.identity = EffectFrame.identity ∧
  (EffectSelection.chain o)[i.toNat]? = some u.roots.oldRoot ∧
  (EffectSelection.chain o)[i.toNat+1]? = some u.roots.newRoot

theorem authenticated_witness {profile : Verifier.Profile Base Extension}
    {program : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    {src : StatementBinding.Source} {r : Columns}
    (air : Witness profile program sheet src.fixed.statement r)
    {u : Public} {c a s t q w e} (ok : check c a s t q w e src.fixed = true)
    (eligiblePlan : eligible u a s t q w)
    (ident : src.identity = u.identity) (caller : src.caller = some u.context)
    (roots : src.fixed.statement.roots = u.roots)
    (d : AuthenticatedExecution.Evidence)
    (block : AuthenticatedExecution.custody d = true)
    (action : d.action = ⟨asset s,t.id,q⟩)
    (signed : TransactionAuth.check d.env d.tx d.block.source.network d.origin.leaf.entry.hash
      a.id ⟨asset s,t.id,q⟩ = true)
    (record : ∀ p v, (inspect a s t q).run w = .ok (p,v) → selected d u c w a p e) :
    ∃ p v x y, Admitted c a s t q w e p v x y ∧
      AuthenticatedExecution.Corresponds d (request u c w a p e) profile program sheet src r := by
  obtain ⟨p,v,x,y,ad,wit⟩ := admitted_witness air ok eligiblePlan ident caller roots
  refine ⟨p,v,x,y,ad,(AuthenticatedExecution.prepared_iff ..).mp ?_,wit⟩
  rw [AuthenticatedExecution.prepared,Bool.and_eq_true,Bool.and_eq_true,action,
    EffectSelection.binding_iff]
  obtain ⟨sa,da,sd,_⟩ := ad.matched
  obtain ⟨_,_,_,_,resolved,_⟩ := ad.resolved
  obtain ⟨h₁,h₂,h₃,h₄,h₅,h₆,h₇,h₈,h₉⟩ := record p v ad.recorded
  exact ⟨⟨block,signed⟩,h₁,h₂,h₃,h₄,h₅,h₆,h₇,h₈,h₉,
    congrArg AccountId.id sa.symm,congrArg AssetDefId.id sd.symm,scope_preserved resolved,
    congrArg AccountId.id da.symm,ad.quantity.symm⟩

#check scope_preserved
#print axioms scope_preserved
#check authenticated_witness
#print axioms authenticated_witness

/-- A successfully decoded external signed transaction and the verified
plan refer to the same actor, signature, payload and entrypoint. -/
theorem signed_witness {profile : Verifier.Profile Base Extension}
    {program : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    {src : StatementBinding.Source} {r : Columns}
    (air : Witness profile program sheet src.fixed.statement r)
    {u : Public} {c a s t q w e} (ok : check c a s t q w e src.fixed = true)
    (eligiblePlan : eligible u a s t q w)
    (ident : src.identity = u.identity) (caller : src.caller = some u.context)
    (roots : src.fixed.statement.roots = u.roots)
    (d : AuthenticatedExecution.Evidence) (raw : NoritoProof.Bytes)
    (wire : SignedWire.read d.env raw = some d.tx)
    (block : AuthenticatedExecution.custody d = true)
    (action : d.action = ⟨asset s,t.id,q⟩)
    (signed : TransactionAuth.check d.env d.tx d.block.source.network d.origin.leaf.entry.hash
      a.id ⟨asset s,t.id,q⟩ = true)
    (record : ∀ p v, (inspect a s t q).run w = .ok (p,v) → selected d u c w a p e) :
    ∃ p v x y, Admitted c a s t q w e p v x y ∧
      SignedWire.Corresponds raw d (request u c w a p e) profile program sheet src r := by
  obtain ⟨p,v,x,y,ad,wit⟩ :=
    authenticated_witness air ok eligiblePlan ident caller roots d block action signed record
  exact ⟨p,v,x,y,ad,wire,wit,SignedWire.signed_call wire
    ((AuthenticatedExecution.prepared_iff ..).mpr wit.1)⟩

#check signed_witness
#print axioms signed_witness

/-- The fixed payload, frame and replay readers bind the original
transaction to the plan, public context and each satisfying pair of rows. -/
theorem payment_witness {profile : Verifier.Profile Base Extension}
    {program : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    {src : StatementBinding.Source} {r : Columns}
    (air : Witness profile program sheet src.fixed.statement r)
    {u : Public} {c a s t q w e} (ok : check c a s t q w e src.fixed = true)
    (eligiblePlan : eligible u a s t q w)
    (ident : src.identity = u.identity) (caller : src.caller = some u.context)
    (roots : src.fixed.statement.roots = u.roots)
    (d : AuthenticatedExecution.Evidence) (raw : NoritoProof.Bytes)
    (text : Payment.Text) (policy : d.tx.payload.metadata.all (Payment.accepts text) = true)
    (wire : SignedWire.read (Payment.environment raw d.env) raw = some d.tx)
    (block : AuthenticatedExecution.custody d = true)
    (action : d.action = ⟨asset s,t.id,q⟩)
    (signed : TransactionAuth.check (Payment.environment raw d.env) d.tx d.block.source.network d.origin.leaf.entry.hash
      a.id ⟨asset s,t.id,q⟩ = true)
    (record : ∀ p v, (inspect a s t q).run w = .ok (p,v) → selected d u c w a p e) :
    ∃ p v x y, Admitted c a s t q w e p v x y ∧
      Payment.Corresponds text raw d (request u c w a p e) profile program sheet src r := by
  obtain ⟨p,v,x,y,ad,wit⟩ :=
    signed_witness air ok eligiblePlan ident caller roots (Payment.specialize raw d) raw
      wire block action signed record
  obtain ⟨gate,rows⟩ := SignedWire.every_witness.mpr wit
  exact ⟨p,v,x,y,ad,Payment.every_witness.mp ⟨⟨gate,policy⟩,rows⟩⟩

#check payment_witness
#print axioms payment_witness

/-- Match the independently priced signed call with the concrete plan.
The header supplies creation time. The original policy supplies custody.
The checks refer to the same selected entry and its routed data space. -/
theorem funded_payment_witness {profile : Verifier.Profile Base Extension}
    {program : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    {src : StatementBinding.Source} {r : Columns}
    (air : Witness profile program sheet src.fixed.statement r)
    {u : Public} {c a s t q w e} (ok : check c a s t q w e src.fixed = true)
    (eligiblePlan : eligible u a s t q w)
    (ident : src.identity = u.identity) (caller : src.caller = some u.context)
    (roots : src.fixed.statement.roots = u.roots)
    (d : AuthenticatedExecution.Evidence) (raw : NoritoProof.Bytes)
    (text : Payment.Text) (metadata : d.tx.payload.metadata.all (Payment.accepts text) = true)
    (wire : SignedWire.read (Payment.environment raw d.env) raw = some d.tx)
    (block : AuthenticatedExecution.custody d = true)
    (action : d.action = ⟨asset s,t.id,q⟩)
    (signed : TransactionAuth.check (Payment.environment raw d.env) d.tx d.block.source.network
      d.origin.leaf.entry.hash a.id ⟨asset s,t.id,q⟩ = true)
    (record : ∀ p v, (inspect a s t q).run w = .ok (p,v) → selected d u c w a p e)
    (f : FundedPayment.Context)
    (network : f.fees.network = d.block.source.network)
    (height : f.fees.height = d.block.source.height)
    (clock : f.blockTime d.block.hash = some f.fees.timeMs)
    (route : f.fees.route = some d.origin.tape.entry.dataSpace)
    (privateFees : u.fee.enabled = f.fees.privateSponsorship)
    (vault : u.fee.pair = FundedPayment.vault f)
    (quoted : ValidationFee.admit f.fees d.tx = .accepted) :
    ∃ p v x y, Admitted c a s t q w e p v x y ∧
      FundedPayment.Corresponds f text raw d (request u c w a p e) profile program sheet src r := by
  obtain ⟨p,v,x,y,ad,wit⟩ :=
    payment_witness air ok eligiblePlan ident caller roots d raw text metadata wire block
      action signed record
  obtain ⟨gate,rows⟩ := Payment.every_witness.mpr wit
  have bound : FundedPayment.Bound f d (request u c w a p e) :=
    ⟨network,height,clock,route,privateFees,vault⟩
  exact ⟨p,v,x,y,ad,FundedPayment.every_witness.mp
    ⟨⟨gate,(FundedPayment.link_iff ..).mpr bound,quoted⟩,rows⟩⟩

#check funded_payment_witness
#print axioms funded_payment_witness

/-- Check the selected transfer against the gated block row, published
membership index and live account tables. The signature check and the
fee quote use the candidate header's creation time. -/
theorem origin_witness {profile : Verifier.Profile Base Extension}
    {program : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    {src : StatementBinding.Source} {r : Columns}
    (air : Witness profile program sheet src.fixed.statement r)
    {u : Public} {c a s t q w e} (ok : check c a s t q w e src.fixed = true)
    (eligiblePlan : eligible u a s t q w)
    (ident : src.identity = u.identity) (caller : src.caller = some u.context)
    (roots : src.fixed.statement.roots = u.roots)
    (d : AuthenticatedExecution.Evidence) (raw : NoritoProof.Bytes)
    (text : Payment.Text) (metadata : d.tx.payload.metadata.all (Payment.accepts text) = true)
    (wire : SignedWire.read (Payment.environment raw d.env) raw = some d.tx)
    (o : PaymentOrigin.Context) (source : PaymentOrigin.check o raw d = true)
    (block : AuthenticatedExecution.custody (PaymentOrigin.specialize o d) = true)
    (action : d.action = ⟨asset s,t.id,q⟩)
    (signed : TransactionAuth.check (Payment.environment raw (PaymentOrigin.environment o d.env))
      d.tx d.block.source.network d.origin.leaf.entry.hash a.id ⟨asset s,t.id,q⟩ = true)
    (record : ∀ p v, (inspect a s t q).run w = .ok (p,v) → selected d u c w a p e)
    (network : o.funded.fees.network = d.block.source.network)
    (height : o.funded.fees.height = d.block.source.height)
    (clock : o.funded.blockTime d.block.hash = some o.funded.fees.timeMs)
    (route : o.funded.fees.route = some d.origin.tape.entry.dataSpace)
    (privateFees : u.fee.enabled = o.funded.fees.privateSponsorship)
    (vault : u.fee.pair = FundedPayment.vault o.funded)
    (quoted : ValidationFee.admit o.funded.fees d.tx = .accepted) :
    ∃ p v x y, Admitted c a s t q w e p v x y ∧
      PaymentOrigin.Corresponds o text raw d (request u c w a p e) profile program sheet src r := by
  obtain ⟨p,v,x,y,ad,wit⟩ :=
    funded_payment_witness air ok eligiblePlan ident caller roots (PaymentOrigin.specialize o d)
      raw text metadata wire block action signed record o.funded network height clock route
      privateFees vault quoted
  obtain ⟨gate,rows⟩ := FundedPayment.every_witness.mpr wit
  exact ⟨p,v,x,y,ad,PaymentOrigin.every_witness.mp ⟨⟨source,gate⟩,rows⟩⟩

#check origin_witness
#print axioms origin_witness

/-- The numeric plan uses the ordinary signed transaction at the archived
source position, with the frozen route and the matching prepared owner. -/
theorem reader_witness {profile : Verifier.Profile Base Extension}
    {program : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    {src : StatementBinding.Source} {r : Columns}
    (air : Witness profile program sheet src.fixed.statement r)
    {u : Public} {c a s t q w e} (ok : check c a s t q w e src.fixed = true)
    (eligiblePlan : eligible u a s t q w)
    (ident : src.identity = u.identity) (caller : src.caller = some u.context)
    (roots : src.fixed.statement.roots = u.roots)
    (d : AuthenticatedExecution.Evidence) (raw : NoritoProof.Bytes)
    (text : Payment.Text) (metadata : d.tx.payload.metadata.all (Payment.accepts text) = true)
    (wire : SignedWire.read (Payment.environment raw d.env) raw = some d.tx)
    (o : BlockReader.Context)
    (source : PaymentOrigin.check (BlockReader.specialize o) raw d = true)
    (bound : BlockReader.binding o d = true)
    (block : AuthenticatedExecution.custody (PaymentOrigin.specialize o.origin d) = true)
    (action : d.action = ⟨asset s,t.id,q⟩)
    (signed : TransactionAuth.check (Payment.environment raw (PaymentOrigin.environment o.origin d.env))
      d.tx d.block.source.network d.origin.leaf.entry.hash a.id ⟨asset s,t.id,q⟩ = true)
    (record : ∀ p v, (inspect a s t q).run w = .ok (p,v) → selected d u c w a p e)
    (network : o.origin.funded.fees.network = d.block.source.network)
    (height : o.origin.funded.fees.height = d.block.source.height)
    (clock : o.origin.funded.blockTime d.block.hash = some o.origin.funded.fees.timeMs)
    (route : o.origin.funded.fees.route = some d.origin.tape.entry.dataSpace)
    (privateFees : u.fee.enabled = o.origin.funded.fees.privateSponsorship)
    (vault : u.fee.pair = FundedPayment.vault o.origin.funded)
    (quoted : ValidationFee.admit o.origin.funded.fees d.tx = .accepted) :
    ∃ p v x y, Admitted c a s t q w e p v x y ∧
      BlockReader.Corresponds o text raw d (request u c w a p e) profile program sheet src r := by
  obtain ⟨p,v,x,y,ad,h⟩ :=
    origin_witness air ok eligiblePlan ident caller roots d raw text metadata wire
      (BlockReader.specialize o) source block action signed record network height clock route
      privateFees vault quoted
  exact ⟨p,v,x,y,ad,BlockReader.promote bound h⟩

#check reader_witness
#print axioms reader_witness

end Fastpq.Security.TransferBridge
