import Sumeragi.DriverPrepare

/-! Concrete first Prepare, refusal, exact retry and same-view signature
reuse in the source-matched reducer and driver. -/
namespace Sumeragi.DriverPrepareWitness
open DriverPrepare PrepareReservation DriverPersistence DriverVoteRoute

-- The test codec pairs arbitrary digest and signature identities. This keeps
-- the fixture total without external serialization or cryptography axioms.
private def pair : Nat → Nat → Nat
  | 0,b => 2*b
  | a+1,b => 2*pair a b + 1

private def unpair (n : Nat) : Nat × Nat :=
  if n % 2 = 0 then (0,n/2)
  else let (a,b) := unpair (n/2); (a+1,b)
termination_by n
decreasing_by omega

private theorem unpack (a b : Nat) : unpair (pair a b) = (a,b) := by
  induction a with
  | zero => rw [pair,unpair]; simp
  | succ a ih =>
    rw [pair,unpair]
    have half : (2*pair a b+1)/2 = pair a b := by omega
    simp [half,ih]

private def encode (r : Snapshot Nat) : Nat :=
  pair r.reservation.view.toNat (pair r.reservation.value.blockHash
    (pair r.reservation.value.result (r.signature.elim 0 Nat.succ)))

private def read (n : Nat) : Snapshot Nat :=
  let (v,fields) := unpair n
  let (h,tail) := unpair fields
  let (result,sig) := unpair tail
  ⟨⟨UInt64.ofNat v,⟨h,result⟩⟩,match sig with | 0 => none | k+1 => some k⟩

private theorem read_encode (r : Snapshot Nat) : read (encode r) = r := by
  obtain ⟨⟨v,⟨h,result⟩⟩,sig⟩ := r
  cases sig <;> simp [read,encode,unpack]

private def domain : Domain := ⟨5,9,1⟩
private def config : Config Nat Nat where
  domain := domain
  slot := 1
  keyAt := (10+·)
  index := 0
  result := id
  verify := fun key p => key == 11 && p.domain == domain && p.signer == 0 && (p.signature == 41 || p.signature == 59)
  encode := fun _ => encode
  decode := fun n => some (read n)
  roundTrip := fun _ _ => congrArg some (read_encode _)
  packetId := fun p => encode ⟨p.reservation,some p.signature⟩
  readPacket := fun n => let s := read n; s.signature.map fun sig => ⟨domain,0,s.reservation,sig⟩
  packetRoundTrip := by intro _ _; simp [read_encode]

private def service (alternate : Bool) : Service config where
  check := fun a req => a == req.reservation.value.result
  sign := fun _ _ _ => some (if alternate then 59 else 41)
  authentic := by
    intro v sig h
    cases alternate <;> simp_all [Authentic,config,Config.packet]

private def refused : Service config where
  check := fun _ _ => false
  sign := (service false).sign
  authentic := (service false).authentic

private def r0 : Routing := ⟨0,1,some 0,[10,11,12,13],[10]⟩
private def r2 : Routing := {r0 with stage := 2}
private def v : Vote := ⟨3,⟨7,11⟩⟩
private def i : Input Nat := ⟨v,true,false,none,some (3,7),true,some 11,[],true⟩
private def blank := DriverPipeline.initial ⟨10,1000⟩ 8 1000
private def pending : Snapshot Nat := ⟨v, none⟩
private def signed : Snapshot Nat := ⟨v,some 41⟩
private def pre := run config blank r0 0 v (decideAt config refused none i r0)
private def first := run config pre r0 1 v (decideAt config (service false) (some pending) i r0)
private def retried := run config first r2 2 v (decideAt config (service true) (some signed) i r2)
private def running := (DriverPipeline.poll retried 100).1
private def stored (e : Entry) := e = ⟨4,.record config.owner (encode signed)⟩

private def early : Delivery := ⟨sendAction 11 (config.packetId (config.packet v 41)),[11]⟩
private def late : Delivery := ⟨broadcastAction (config.packetId (config.packet v 41)),[11,12,13]⟩

/-- An execution-owner refusal never dispatches the hypothetical signature.
The first success emits a proxy Send. With the original signed record, the
later eligible stage-two call reuses 41 even though its backend would sign
59. Queue coalescing leaves exactly one signed record to release both. -/
theorem cacheWinsAtRelease :
    decideAt config refused none i r0 = .refused ∧
    (service true).sign config.slot config.domain v = some 59 ∧
    decideAt config (service true) (some signed) i r2 = .cached 41 ∧
    Trace config stored 3 (some pending) (service false) i r0 41 early (some signed) running ∧
    (DriverPipeline.completeOk running 4).2 = [early.action,late.action] ∧
    DriverTimeoutRelease.lastFile config.owner (DriverPipeline.completeOk running 4).1.receipts =
      some ⟨4,.record config.owner (encode signed)⟩ ∧ config.decode (encode signed) = some signed := by
  have reached : DriverPipeline.Reached stored pre := .record (.init _ _ _) config.owner _ (by decide)
  have origin : Trace config stored 3 (some pending) (service false) i r0 41 early (some signed) first :=
    .start reached 1 (by simp [Bound,pending]) (by decide +kernel) (by decide +kernel) (by decide +kernel)
      ⟨fun _ => by decide +kernel,fun _ _ => by decide +kernel⟩ (by
        intro e mem
        have empty : (prefixWrite config pre 1 v (decideAt config (service false) (some pending) i r0)).barrier.held = [] :=
          by decide +kernel
        change e ∈ (prefixWrite config pre 1 v (decideAt config (service false) (some pending) i r0)).barrier.held at mem
        rw [empty] at mem
        cases mem)
  have path : Trace config stored 3 (some pending) (service false) i r0 41 early (some signed) running :=
    .poll (.prepare origin (service true) i r2 2 ⟨fun _ => by decide +kernel,fun _ _ => by decide +kernel⟩) 100
  exact ⟨by decide +kernel,by decide +kernel,by decide +kernel,path,
    by decide +kernel,by decide +kernel,congrArg some (read_encode _)⟩

end Sumeragi.DriverPrepareWitness
