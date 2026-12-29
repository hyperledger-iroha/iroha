import Sumeragi.CompiledCycle
import Sumeragi.FourValidatorExample

/-! Shared concrete data for the vacuity witnesses of the two compiled
top-level theorems. A four-validator committee with one faulty key signs
Commit votes for one value at height two in views zero and one. The
signature backend is an ideal oracle: it accepts exactly the logged
signatures, so `Original` holds by construction and every event may count as
reached (`VoteOrigin.honestOrigin_of_original`). `VoteOrigin.Witness` is an
instance with a verifier that accepts every valid signature. The committee's
honest signing history is the one of `SafetyWitness`, restated for this value. -/
namespace Sumeragi.WitnessBase

open VoteAuthentication VotePool FourValidatorExample

def hash32 (b : UInt8) : VotePreimage.Hash32 := Vector.replicate 32 b

/-- The exact signing preimage of a Commit vote at height two. -/
def preimage (view : UInt64) : VotePreimage.Fields :=
  ⟨.commit,hash32 1,1,hash32 2,2,view,hash32 3,hash32 4⟩

def instanceNat : Nat := 908173248920127022929968509872062022378588115024631874819275168689514742274
def epochNat : Nat :=
  25129259246128353910529667131406495465914170851254738469965195386143761479772169142224386326785
def value : Value :=
  ⟨1816346497840254045859937019744124044757176230049263749638550337379029484548,
   2270433122300317557324921274680155055946470287561579687048187921723786855685⟩

/-- Projected fields with the byte identities evaluated once. -/
def fields (view : UInt64) : Fields := ⟨.commit,instanceNat,epochNat,2,view,value⟩

theorem instance_eq : byteIdentity (hash32 1).toList = instanceNat := by decide +kernel
theorem epoch_eq : byteIdentity (VotePreimage.be64 1 ++ (hash32 2).toList) = epochNat := by decide +kernel
theorem block_eq : byteIdentity (hash32 3).toList = value.blockHash := by decide +kernel
theorem result_eq : byteIdentity (hash32 4).toList = value.result := by decide +kernel

theorem project_preimage (view : UInt64) : project (preimage view) = fields view := by
  simp only [project, preimage, fields, instance_eq, epoch_eq, block_eq, result_eq]

def domain : VotePoolAgreement.Domain := ⟨instanceNat,epochNat,2⟩

/-- Honest keys 0, 1 and 2 prepare, lock and commit in view zero, time out
reporting that lock, then prepare, lock and commit the same value in view one. -/
def roundEvent : Nat → Event
  | 0 => .prepare 0 value
  | 1 => .learn 0 value
  | 2 => .commit 0 value
  | 3 => .timeout 0 (some 0)
  | 4 => .prepare 1 value
  | 5 => .learn 1 value
  | 6 => .commit 1 value
  | _ => .idle

def history : History committee where
  events p t := if p < 3 then roundEvent t else .idle

theorem quorumEvents {p : Nat} (hp : p ∈ FourValidatorExample.quorum) : history.events p = roundEvent := by
  have active : p < 3 := participating.mp hp
  funext t
  simp [history, active]

theorem certifiedAt (t : Nat) : Certified history (roundEvent t) :=
  ⟨FourValidatorExample.quorum, fun _ hp => ⟨t, congrFun (quorumEvents hp) t⟩⟩

def tc : TimeoutCert history 0 where
  signers := FourValidatorExample.quorum
  reported _ := some 0
  high := some (0, value)
  signed _ hp := ⟨3, congrFun (quorumEvents hp) 3⟩
  bounded _ _ := Nat.le_refl _
  upper _ _ := Nat.le_refl _
  attained := ⟨0, ⟨by decide, rfl⟩, rfl⟩
  checked v x eq := by
    cases eq
    exact certifiedAt 0

theorem follows : Signer.Follows roundEvent := by
  intro t
  match t with
  | 0 | 1 | 2 | 3 | 4 | 5 | 6 | _+7 =>
    simp [roundEvent, Signer.Allowed, Signer.before, Signer.update, Signer.rank]

theorem rules : HonestRules history where
  signing p _ := by
    by_cases active : p < 3
    · simpa [history, active] using follows
    · intro t
      simp [history, active, Signer.Allowed]
  learned p _ t v x event := by
    by_cases active : p < 3
    · simp only [history, active, if_true] at event
      match t with
      | 0 | 1 | 2 | 3 | 4 | 5 | 6 | _+7 =>
        simp [roundEvent] at event
        all_goals obtain ⟨rfl, rfl⟩ := event
        all_goals first | exact certifiedAt 0 | exact certifiedAt 4
    · simp [history, active] at event
  justified p _ t w x event := by
    by_cases active : p < 3
    · simp only [history, active, if_true] at event
      match t with
      | 0 | 1 | 2 | 3 | 4 | 5 | 6 | _+7 =>
        simp [roundEvent] at event
        all_goals obtain ⟨rfl, rfl⟩ := event
        all_goals exact ⟨tc, fun u y eq => Or.inl (by cases eq; rfl)⟩
    · simp [history, active] at event

/-- Signature identity of key `key` on its view-`view` Commit. -/
def sig (key view : Nat) : Nat := 100 + 10*view + key

/-- The signing log of every honest key: the two Commit messages of the history. -/
def log : Log := fun key t =>
  if key < 3 then
    if t = 2 then some (preimage 0, sig key 0)
    else if t = 6 then some (preimage 1, sig key 1) else none
  else none

open Classical in
/-- Ideal signature oracle: exactly the logged signatures verify. -/
noncomputable def backend : Backend := fun key bytes s =>
  decide (∃ t f, log key t = some (f,s) ∧ VotePreimage.encode f = bytes)

open Classical in
theorem original : Original backend log := by
  intro key bytes s ok
  obtain ⟨t,f,found,enc⟩ := of_decide_eq_true ok
  exact ⟨t,f,found,enc⟩

theorem recorded (d : VotePoolAgreement.Domain) : Recorded history d log := by
  intro key t f s found _
  unfold log at found
  by_cases active : key < 3
  · rw [if_pos active] at found
    by_cases two : t = 2
    · subst two
      simp only [if_true, Option.some.injEq, Prod.mk.injEq] at found
      obtain ⟨rfl, rfl⟩ := found
      simp [history, active, roundEvent, project_preimage, fields, VotePoolAgreement.event]
    · by_cases six : t = 6
      · subst six
        simp only [if_false, if_true, Option.some.injEq, Prod.mk.injEq, show (6:Nat) ≠ 2 by decide] at found
        obtain ⟨rfl, rfl⟩ := found
        simp [history, active, roundEvent, project_preimage, fields, VotePoolAgreement.event]
      · simp [two, six] at found
  · simp [active] at found

/-- The receiver configuration of every node: the committee, its domain and the oracle. -/
noncomputable def config : ReceiveVote.Config := ⟨instanceNat,epochNat,[0,1,2,3],verify backend⟩

def vote (view : UInt64) (signer : Nat) : Vote := ⟨fields view,signer,sig signer view.toNat⟩

/-- When the log holds the view's Commit at time `t`, each honest share verifies. -/
theorem verified {view : UInt64} {t : Nat} (logged : ∀ key, key < 3 → log key t = some (preimage view, sig key view.toNat))
    {signer : Nat} (honest : signer < 3) : ReceiveVote.Valid config (vote view signer) := by
  refine ⟨rfl, rfl, signer, ?_, ?_⟩
  · match signer, honest with
    | 0, _ | 1, _ | 2, _ => rfl
  · classical
    change verify backend signer (fields view) (sig signer view.toNat) = true
    rw [← project_preimage, verify_project]
    exact decide_eq_true ⟨t, preimage view, logged signer honest, rfl⟩

theorem logged0 : ∀ key, key < 3 → log key 2 = some (preimage 0, sig key (0:UInt64).toNat) := by
  intro key k
  simp [log, k]

theorem logged1 : ∀ key, key < 3 → log key 6 = some (preimage 1, sig key (1:UInt64).toNat) := by
  intro key k
  simp [log, k]


open VoteExchange DriverOutbox DriverTransport VoteIngress ReceivedQuorum

/-- A receiver at height two above tip one, in view `view`, at stage two. -/
noncomputable def receiver (view : UInt64) (me : Nat) : Receiver :=
  ⟨config,⟨2,view,empty,some me,fun _ => me,none,fun _ _ => false,fun _ => false⟩,2,1,false,false⟩

def wireBytes (view : UInt64) : List UInt8 := [0x56, UInt8.ofNat view.toNat]

def decodeVote (view : UInt64) (bytes : List UInt8) : Option Vote :=
  if bytes = wireBytes view then some (vote view 1) else none

def admission (me : Nat) : Admission := ⟨true,true,true,true,true,[me],instanceNat,4⟩

noncomputable def endpoint (view : UInt64) (me : Nat) : Endpoint :=
  ⟨decodeVote view,true,admission me,{},4,receiver view me⟩

def wire (view : UInt64) : Wire := ⟨fun _ => some (wireBytes view),fun _ => instanceNat,fun _ => DriverVoteFrame.Class.control.id⟩

def steps : Steps := fun _ _ => ⟨0,.admitted⟩

/-- The sender's outbox holds one Send of packet zero to `me`; the worker
runs the modeled transport dispatch on it. -/
def dispatch (view : UInt64) (me : Nat) : Dispatch :=
  ⟨[.send [me] 0],[[]],fun _ op => (dispatchOp 64 0 (wire view) steps op).getD {},0,0⟩

def link (view : UInt64) (me : Nat) : Link := fun op peer d f =>
  if op = 0 ∧ peer = 0 ∧ d = me ∧ f = wireFrame (vote view 1) (wireBytes view) then some (1,wireBytes view) else none

def pool (view : UInt64) : Pool := put 4 (put 4 empty (vote view 0)) (vote view 2)
def agg : Aggregate := fun sigs => some (sigs.foldl (· + ·) 0)
def raise : Raise := fun p s => (p,s)
def qc (view : UInt64) : QC := ⟨fields view,[0,1,2],0 + sig 0 view.toNat + sig 1 view.toNat + sig 2 view.toNat⟩

theorem called0 : (dispatch 0 0).call = some (0,wireFrame (vote 0 1) (wireBytes 0)) := by decide +kernel
theorem called1 : (dispatch 1 2).call = some (2,wireFrame (vote 1 1) (wireBytes 1)) := by decide +kernel

theorem arrived (view : UInt64) (me : Nat) :
    link view me 0 0 me (wireFrame (vote view 1) (wireBytes view)) = some (1,wireBytes view) := by
  simp [link]

theorem accepted (view : UInt64) (me : Nat) (lone : me ≠ 1)
    (call : (dispatch view me).call = some (me,wireFrame (vote view 1) (wireBytes view))) :
    receiveCall (dispatch view me) (link view me) (fun _ => endpoint view me) =
      some (me,1,queued (endpoint view me) 1 (vote view 1)) := by
  have arrive := arrived view me
  simp only [receiveCall, call]
  change (link view me 0 0 me (wireFrame (vote view 1) (wireBytes view))).bind _ = _
  rw [arrive]
  simp [endpoint, admitFrame, decodeVote, admission, queued, vote, fields, guard, Ne.symm lone]

theorem served0 :
    let q := queued (endpoint 0 0) 1 (vote 0 1)
    drain 4 q q.rows.length = [Envelope 1 (vote 0 1)] := by decide +kernel
theorem served1 :
    let q := queued (endpoint 1 2) 1 (vote 1 1)
    drain 4 q q.rows.length = [Envelope 1 (vote 1 1)] := by decide +kernel

theorem held (view : UInt64) (t : Nat) (logged : ∀ key, key < 3 → log key t = some (preimage view, sig key view.toNat)) (me : Nat) :
    Custody 4 (pool view) (receiver view me).authentic :=
  putCustody (putCustody (emptyCustody _ _) ⟨rfl, verified logged (by decide)⟩) ⟨rfl, verified logged (by decide)⟩

theorem stepInsert (view : UInt64) (t : Nat) (logged : ∀ key, key < 3 → log key t = some (preimage view, sig key view.toNat))
    (me : Nat) (empty1 : pool view .commit view 1 = none) :
    step (receiver view me) agg raise (pool view) 1 (vote view 1) =
      VotePool.insert 4 agg raise (receiver view me).site (pool view) (vote view 1) := by
  have cur : atHeight (receiver view me).round 1 (vote view 1).fields.instanceId (vote view 1).fields.height = .current :=
    (current_iff ..).mpr ⟨rfl, rfl, show (1 : UInt64) < 2 by decide, rfl, rfl⟩
  have near : ReceiveVote.near view view = true := (ReceiveVote.near_iff _ _).mpr ⟨by omega, by omega⟩
  have dec : (ReceiveVote.receive config {(receiver view me).core with votes := pool view} 1 (vote view 1)).decision =
      .pool (vote view 1) :=
    (ReceiveVote.pooled_iff ..).mpr ⟨rfl, rfl, near, show 1 < 4 by decide, empty1, verified logged (by decide)⟩
  unfold step
  rw [if_pos cur]
  simp only [receiver] at dec ⊢
  rw [dec]
  rfl

theorem insert0 : (VotePool.insert 4 agg raise (receiver 0 0).site (pool 0) (vote 0 1)).2 = some (qc 0) := by
  decide +kernel
theorem insert1 : (VotePool.insert 4 agg raise (receiver 1 2).site (pool 1) (vote 1 1)).2 = some (qc 1) := by
  decide +kernel

theorem formedAt (view : UInt64) (me t : Nat) (logged : ∀ key, key < 3 → log key t = some (preimage view, sig key view.toNat))
    (empty1 : pool view .commit view 1 = none)
    (serve : let q := queued (endpoint view me) 1 (vote view 1)
      drain 4 q q.rows.length = [Envelope 1 (vote view 1)])
    (forms : (VotePool.insert 4 agg raise (receiver view me).site (pool view) (vote view 1)).2 = some (qc view)) :
    let q := queued (endpoint view me) 1 (vote view 1)
    certificateAt (endpoint view me).core agg raise (pool view) (drain (endpoint view me).every q q.rows.length) 0 =
      some (qc view) := by
  show certificateAt (receiver view me) agg raise (pool view)
    (drain 4 (queued (endpoint view me) 1 (vote view 1)) (queued (endpoint view me) 1 (vote view 1)).rows.length) 0 = _
  rw [serve]
  change (step (receiver view me) agg raise (pool view) 1 (vote view 1)).2 = _
  rw [stepInsert view t logged me empty1]
  exact forms

/-- View-zero CommitQC formed at node 0 on the share of signer 1, relayed by peer 1. -/
noncomputable def formation0 : VoteOrigin.Formation history domain where
  tx := dispatch 0 0
  link := link 0 0
  nodes := fun _ => endpoint 0 0
  dest := 0
  sender := 1
  vote := vote 0 1
  bytes := wireBytes 0
  turn := 0
  path := ⟨called0, arrived 0 0, accepted 0 0 (by decide) called0, by decide +kernel, by decide +kernel⟩
  members := rfl
  installed := rfl
  backend := backend
  log := log
  usesBackend := rfl
  reached := fun _ _ _ => True
  origin := VoteOrigin.honestOrigin_of_original _ original
  recorded := recorded domain
  pool := pool 0
  agg := agg
  raiseStage := raise
  held := held 0 2 logged0 0
  reentry := fun _ _ h => h
  seenHeld := VoteOrigin.seenAll _ (held 0 2 logged0 0)
  seenReentry := fun _ _ _ kept => kept
  arrival := fun _ _ _ _ => trivial
  qc := qc 0
  formed := formedAt 0 0 2 logged0 (by decide +kernel) served0 insert0

/-- View-one CommitQC formed independently at node 2. -/
noncomputable def formation1 : VoteOrigin.Formation history domain where
  tx := dispatch 1 2
  link := link 1 2
  nodes := fun _ => endpoint 1 2
  dest := 2
  sender := 1
  vote := vote 1 1
  bytes := wireBytes 1
  turn := 0
  path := ⟨called1, arrived 1 2, accepted 1 2 (by decide) called1, by decide +kernel, by decide +kernel⟩
  members := rfl
  installed := rfl
  backend := backend
  log := log
  usesBackend := rfl
  reached := fun _ _ _ => True
  origin := VoteOrigin.honestOrigin_of_original _ original
  recorded := recorded domain
  pool := pool 1
  agg := agg
  raiseStage := raise
  held := held 1 6 logged1 2
  reentry := fun _ _ h => h
  seenHeld := VoteOrigin.seenAll _ (held 1 6 logged1 2)
  seenReentry := fun _ _ _ kept => kept
  arrival := fun _ _ _ _ => trivial
  qc := qc 1
  formed := formedAt 1 2 6 logged1 (by decide +kernel) served1 insert1

example : formation0.qc.fields.view ≠ formation1.qc.fields.view := by decide
example : formation0.qc.fields.value = formation1.qc.fields.value := rfl

open CertifiedApply CommitInstall

/-- Install site: the receiver's pre-install tip at height one, an empty
FIFO and a store holding exactly the certified body. -/
def installEnv : Env := ⟨fun _ => some (.valid value.result),fun _ => some [0,1,2,3],fun _ _ => true⟩
def parentValue : Value := ⟨77,88⟩
def tip1 : Tip := ⟨1,parentValue,none,true,none,none,none⟩
def block : Body := ⟨value.blockHash,501,601,2,parentValue⟩
def blocks : Store := fun k => if k = value.blockHash then some block else none
def installState : State := ⟨tip1,[],blocks⟩

def site0 : Site formation0 := ⟨installEnv,installState,rfl,rfl⟩
def site1 : Site formation1 := ⟨installEnv,installState,rfl,rfl⟩

theorem custody : Stored (· = block) blocks := by
  intro k b found
  unfold blocks at found
  split at found
  · rename_i eq
    cases found
    exact ⟨eq.symm, rfl⟩
  · cases found

theorem readyAt (q : VotePool.QC) (height : q.fields.height = 2) (hash : q.fields.value.blockHash = value.blockHash) :
    Ready blocks ([] ++ [(Entry.forQC tip1 q,block)]) := by
  refine ⟨by simp, ?_⟩
  intro e b mem
  simp only [List.nil_append, List.mem_singleton, Prod.mk.injEq] at mem
  obtain ⟨rfl,rfl⟩ := mem
  refine ⟨by simp [Entry.forQC, blocks, hash], ?_⟩
  exact matchesHeader_iff.mpr ⟨by simp [Entry.forQC, block, height], rfl⟩

/-- The body is authenticated by identity; only it is in the store. -/
def avail0 : Available site0 :=
  ⟨block,[],rfl,readyAt (qc 0) rfl rfl,(· = block),custody⟩
def avail1 : Available site1 :=
  ⟨block,[],rfl,readyAt (qc 1) rfl rfl,(· = block),custody⟩


end Sumeragi.WitnessBase
