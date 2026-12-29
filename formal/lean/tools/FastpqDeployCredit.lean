import FastpqDeployDurable
import FastpqDeployRequest
import FastpqDeployAttempt
import FastpqDeployMaterial
import FastpqDeployRefund

/-! A projected Core recovery with executable allocation and
materialization calls. The credit used for public work is partitioned
away from the caller's verification credit. No assumption about the
identity or amount of that outer balance is made at the materializer's
return. Missing call results cannot satisfy the caller's success tags.

TODO: instantiate the external costs, memory views, TLS chain, allocation
and witness-library observations and cleanup events with a single Rust
execution. Failure placeholders below exclude nonreturns from the normal
path. They do not describe a Rust return value on unwind. -/

-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
-- Rust: crates/iroha_allocation/src/lib.rs::pub fn try_reserve_bytes(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::pub fn materialize_source_execution_effect_statement
namespace Fastpq.Security.DeployCredit

open DeployResult (Image)
open DeployContext (read64 read encode readWritten)
open DeployPrepare (window policy maxWord Entry Invocation)
open DeploySplit (Account fromImage)
open DeployBinding (Context)
open DeployRecover (Observation)
set_option maxRecDepth 8192
set_option maxHeartbeats 750000

structure Environment where
  tls : Nat
  frames : List Nat
  initial : UInt64
  history : List DeployReserve.Sample
  strong : UInt64
  token : Image
  scratch : Image
  locking : DeployRequest.Calls
  material : DeployMaterial.Calls

def allocation (c : Context) (env : Environment) (budget bytes : Nat) : DeployReserve.Inputs :=
  ⟨c.m,budget,DeployAttempt.pick c.m budget env.frames,UInt64.ofNat bytes,env.initial,
    env.history,env.strong,env.token,env.scratch⟩

def owner (c : Context) (env : Environment) (budget : Nat) :=
  c.m (DeployAttempt.slot budget (DeployAttempt.pick c.m budget env.frames))

theorem selected (c : Context) (env : Environment) (budget bytes : Nat) :
    DeployReserve.route (allocation c env budget bytes) = owner c env budget ∧
    c.m (owner c env budget + 8) = c.m (c.m budget + 8) :=
  ⟨rfl,DeployAttempt.samePool c.m budget env.frames⟩

def missing : Image := fun _ => none
def failed : Image := fun _ => some 255

/-- Core's call to try_reserve_bytes starts the lookup at this thread's
active list. In the absence of a matching attempt it uses the budget's
default route. The result is relative to the return buffer. -/
def reserve (c : Context) (env : Environment) (budget bytes : Nat) : Image :=
  let grant := fun (_ slot n scope : Nat) =>
    DeployRequest.returned {allocation c env slot n with scope := scope} env.locking
  ((DeployAttempt.dispatch grant c.m 27 budget bytes env.tls env.frames.length).join).getD missing

def Chain (c : Context) (env : Environment) :=
  DeployAttempt.Chain c.m (c.m env.tls) env.frames

theorem dispatched (c : Context) (env : Environment) (budget bytes : Nat)
    (chain : Chain c env) :
    reserve c env budget bytes =
      (DeployRequest.returned (allocation c env budget bytes) env.locking).getD missing := by
  unfold reserve
  dsimp only
  rw [DeployAttempt.forwarded _ _ _ _ _ _ _ _ chain (Nat.le_refl _)]
  rfl

theorem acquired (c : Context) (env : Environment) (budget n : Nat)
    (chain : Chain c env) (fits : n ≤ maxWord) (addr : owner c env budget < 2^64)
    (ok : read64 (reserve c env budget n) 0 = maxWord) :
    let a := allocation c env budget n
    (DeployRequest.run a env.locking).exit = .returned .grant ∧
    fromImage (window (reserve c env budget n) 8 16) = ⟨owner c env budget,n⟩ := by
  intro a
  have call := dispatched c env budget n chain
  change reserve c env budget n = (DeployRequest.returned a env.locking).getD missing at call
  rw [call] at ok ⊢
  cases ret : DeployRequest.returned a env.locking with
  | none =>
    rw [ret] at ok
    exact ((by decide : read64 missing 0 ≠ maxWord) ok).elim
  | some out =>
    rw [ret] at ok
    obtain ⟨iff,eq⟩ := DeployRequest.result _ _ _ ret
    have full := DeployReserve.granted a addr
    have n64 : a.bytes.toNat = n := Nat.mod_eq_of_lt (show n < 2^64 from Nat.lt_succ_of_le fits)
    rw [n64] at full
    refine ⟨iff.mp ok,?_⟩
    change fromImage (window out 8 16) = _
    rw [eq ok,DeploySplit.fromWindow,full.1,full.2]
    rfl

def pack (a : Account) : Image := fun i =>
  if i < 8 then encode a.owner i else if i < 16 then encode a.remaining (i-8) else none

theorem unpack (a : Account) (addr : a.owner < 2^64) (cap : a.remaining < 2^64) :
    fromImage (pack a) = a := by
  have ptr : read64 (pack a) 0 = a.owner := by
    apply readWritten _ _ _ _ _ addr
    intro i h
    simp [pack,h]
  have n : read64 (pack a) 8 = a.remaining := by
    apply readWritten _ _ _ _ _ cap
    intro i h
    simp [pack,show ¬8+i < 8 by omega,show 8+i < 16 by omega]
  rw [fromImage,ptr,n]

def setup (c : Context) (env : Environment) (effects leaf : Nat) (p t : Image)
    (budget : Nat) (outer : Image) : DeployMaterial.Frame :=
  ⟨fromImage outer,c.m,budget,effects,c.image leaf,p,t,env.material⟩

def quoteBytes (q : Option Nat) : Image :=
  match q with
  | none => missing
  | some n => fun i =>
    if i < 2 then some 255 else if i < 8 then none
    else if i < 16 then encode n (i-8) else none

def cost (c : Context) (env : Environment) (effects : Nat) (p t : Image) :=
  quoteBytes (DeployMaterial.quote (setup c env effects 0 p t 0 missing))

theorem quoted (c : Context) (env : Environment) (effects leaf : Nat) (p t : Image)
    (budget : Nat) (outer : Image) (ok : read (cost c env effects p t) 0 2 = 65535) :
    DeployMaterial.quote (setup c env effects leaf p t budget outer) =
      some (read64 (cost c env effects p t) 8) := by
  let x := setup c env effects leaf p t budget outer
  have src : cost c env effects p t = quoteBytes (DeployMaterial.quote x) := rfl
  rw [src] at ok ⊢
  change DeployMaterial.quote x = _
  cases h : DeployMaterial.quote x with
  | none =>
    rw [h] at ok
    exact ((by decide : read missing 0 2 ≠ 65535) ok).elim
  | some n =>
    have cap := (DeployMaterial.checked x n h).2.2.2.2
    apply congrArg some
    symm
    refine readWritten _ _ _ _ ?_ (Nat.lt_succ_of_le cap)
    intro i h
    simp [quoteBytes,show ¬8+i < 2 by omega,show ¬8+i < 8 by omega,show 8+i < 16 by omega]

def create (x : DeployMaterial.Frame) : Option (Image × Account) :=
  if DeployMaterial.enabled x then
    match DeployMaterial.inlineCost x with
    | none => none
    | some n =>
      match DeployMaterial.partition x.outer n x.calls.observed with
      | none => none
      | some (after,child) => (DeployMaterial.finish x child).map (·, after)
  else none

theorem outer (x : DeployMaterial.Frame) :
    (create x).map Prod.snd = DeployMaterial.run x := by
  unfold create DeployMaterial.run DeployMaterial.proceed
  split
  · cases DeployMaterial.inlineCost x with
    | none => rfl
    | some n =>
      dsimp only
      cases DeployMaterial.partition x.outer n x.calls.observed with
      | none => rfl
      | some pair =>
        obtain ⟨after,child⟩ := pair
        dsimp only
        cases DeployMaterial.finish x child <;> rfl
  · rfl

def materialize (x : DeployMaterial.Frame) : Image × Image :=
  match create x with
  | some (result,after) => (result,pack after)
  | none => (failed,missing)

theorem paid (x : DeployMaterial.Frame) (material verify : Nat)
    (q : DeployMaterial.quote x = some material)
    (funds : x.outer.remaining = material + verify)
    (addr : x.outer.owner < 2^64) (cap : verify < 2^64)
    (ok : read64 (materialize x).1 0 ≠ maxWord) :
    fromImage (materialize x).2 = ⟨x.outer.owner,verify⟩ := by
  unfold materialize at ok ⊢
  cases h : create x with
  | none =>
    rw [h] at ok
    exact (ok (by decide)).elim
  | some pair =>
    obtain ⟨result,after⟩ := pair
    have run : DeployMaterial.run x = some after := by rw [← outer,h]; rfl
    have eq := (DeployMaterial.settled x after material verify q funds run).1
    subst after
    exact unpack _ addr cap

/-- The four byte images used at the two quotes, the reservation, and
the partition all come from the same caller. The verifier's own quote
and the external library replies are still observations. -/
def install (c : Context) (env : Environment) : Context :=
  { c with prepare := { c.prepare with
      cost := cost c env
      reserve := reserve c env
      materialize := fun e l p t b a => materialize (setup c env e l p t b a) } }

def plan (c : Context) (env : Environment) (e : Entry) (n : Nat) :=
  setup c env e.effects e.leaf (policy (DeployBinding.limits c 19))
    (window (DeployBinding.limits c 20) 0 40) e.pool (window (reserve c env e.pool n) 8 16)

theorem tags (leaf : Image) (w : Invocation) (ok : DeployPrepare.guards leaf w = true) :
    read w.first 0 2 = 65535 ∧ read64 w.materialized 0 ≠ maxWord := by
  simp only [DeployPrepare.guards,Bool.and_eq_true,decide_eq_true_eq] at ok
  exact ⟨ok.1.1.1.1.1.1,ok.1.1.2⟩

theorem output (x : DeployMaterial.Frame) (material : Nat)
    (q : DeployMaterial.quote x = some material) (ok : read64 (materialize x).1 0 ≠ maxWord) :
    (materialize x).1 = (DeployMaterial.work x ⟨x.outer.owner,material⟩).output := by
  unfold materialize at ok ⊢
  cases h : create x with
  | none =>
    rw [h] at ok
    exact (ok (by decide)).elim
  | some pair =>
    obtain ⟨result,after⟩ := pair
    change result = _
    unfold create at h
    rw [DeployMaterial.sameCost,q] at h
    split at h
    · dsimp only at h
      cases hp : DeployMaterial.partition x.outer material x.calls.observed with
      | none => rw [hp] at h; cases h
      | some pair =>
        obtain ⟨outer',child⟩ := pair
        have childEq := ((DeployMaterial.partitioned _ _ _ _ _).mp hp).2.2.2
        rw [hp,childEq] at h
        dsimp only at h
        unfold DeployMaterial.finish at h
        dsimp only at h
        split at h <;> cases h
        rfl
    · cases h

/-- A successful cursor store fixes both the origin and the amount
of the preparation balance. The child reservation funds the object
that supplies the expected public bytes to the verifier. -/
structure Receipt (c : Context) (env : Environment) (o : Observation) (e : Entry) : Prop where
  bound : DeployBinding.Bound (install c env) o e
  grant : (DeployRequest.run (allocation c env e.pool
    (DeployDemand.total (DeployBinding.work (install c env) e))) env.locking).exit =
      .returned .grant
  balance : fromImage (window o.prepared 552 16) =
    ⟨owner c env e.pool,read64 (DeployBinding.work (install c env) e).second 8⟩
  pool : c.m (owner c env e.pool + 8) = c.m (c.m e.pool + 8)
  object : let w := DeployBinding.work (install c env) e
           let x := plan c env e (DeployDemand.total w)
           w.materialized = (DeployMaterial.work x ⟨owner c env e.pool,read64 w.first 8⟩).output

theorem collected {c env o r s slot} (run : DeployDurable.Normal (install c env) o r s slot)
    (valid : DeployBinding.Addressable (install c env) o) (store : DeployRecover.decision o = 198)
    (chain : Chain c env)
    (live : ∀ e, DeployBinding.selected (install c env) o = some e → owner c env e.pool < 2^64) :
    ∃ e, Receipt c env o e := by
  obtain ⟨e,h,rest⟩ := DeployDurable.funded run valid store
  let w := DeployBinding.work (install c env) e
  let n := DeployDemand.total w
  let x := plan c env e n
  obtain ⟨fits,_,_,tag,mat,_,bytes⟩ := rest
  have addr := live e h.entry
  obtain ⟨grant,base⟩ := acquired c env e.pool n chain fits addr tag
  have start : x.outer = ⟨owner c env e.pool,n⟩ := base
  have produced : w.materialized = (materialize x).1 := mat
  obtain ⟨first,good⟩ := tags _ w h.guards
  rw [produced] at good
  have q : DeployMaterial.quote x = some (read64 w.first 8) :=
    quoted c env e.effects e.leaf (policy (DeployBinding.limits c 19))
      (window (DeployBinding.limits c 20) 0 40) e.pool (window (reserve c env e.pool n) 8 16) first
  have pay := paid x (read64 w.first 8) (read64 w.second 8) q
    (by rw [start]; rfl) (by rw [start]; exact addr) (DeployDemand.readBound _ _ 8) good
  have src := output x _ q good
  rw [start] at pay src
  exact ⟨e,h,grant,(DeploySplit.returnedReservation o.prepared (materialize x).2 bytes).trans pay,
    (selected c env e.pool n).2,produced.trans src⟩

#print axioms tags
#print axioms output
#print axioms collected
#print axioms selected
#print axioms dispatched
#print axioms acquired
#print axioms unpack
#print axioms quoted
#print axioms outer
#print axioms paid
end Fastpq.Security.DeployCredit
