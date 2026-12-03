import Sumeragi.VoteIngress
import Sumeragi.ReceiveVote

/-! Compose transport delivery, local intake, verification and the outer call
to form a certificate. The cryptographic backend, bounded frame decoder and
authenticated transport peer are interfaces. Subsequent consumption of the QC
can move the round and is outside this fixed-height projection. -/
namespace Sumeragi.ReceivedQuorum
open VotePool

def preparePacket (v : DriverPrepare.Packet Nat) : Vote :=
  ⟨⟨.prepare,v.domain.instanceId,v.domain.epoch,v.domain.height,v.reservation.view,v.reservation.value⟩,
    v.signer,v.signature⟩

def commitPacket (v : DriverVoteRoute.SignedCommit) : Vote :=
  ⟨⟨.commit,v.fields.instanceId,v.fields.epoch,UInt64.ofNat v.fields.height.val,
    UInt64.ofNat v.fields.view.val,v.fields.value⟩,v.signer,v.signature⟩

/-- Reuse the receiver's authenticated configuration and current pool for both
entry points. Forwarding peers may differ from the vote's signing validator. -/
structure Receiver where
  config : ReceiveVote.Config
  core : ReceiveVote.Core
  stage : UInt8
  tip : UInt64
  halted : Bool
  awaiting : Bool

def Receiver.round (r : Receiver) : VoteIngress.Round :=
  ⟨r.halted,r.config.instanceId,r.tip,r.core.height,r.awaiting,r.config.committee⟩

def Receiver.site (r : Receiver) : Site :=
  ⟨r.core.height,r.core.view,r.stage,r.core.myIndex,r.core.proxy r.core.view,
    r.core.high.map ReceiveVote.PrepareQC.view,r.awaiting,r.halted⟩

abbrev Raise := Pool → Site → Pool × Site

def step (r : Receiver) (agg : Aggregate) (raise : Raise) (p : Pool) (peer : Nat) (x : Vote) :
    Pool × Option QC :=
  let s := {r.core with votes := p}
  if VoteIngress.atHeight r.round peer x.fields.instanceId x.fields.height = .current then
    match (ReceiveVote.receive r.config s peer x).decision with
    | .pool y => insert r.config.committee.length agg raise r.site p y
    | _ => (p,none)
  else (p,none)

def Receiver.authentic (r : Receiver) (x : Vote) := x.fields.height = r.core.height ∧ ReceiveVote.Valid r.config x

theorem stepCustody {r : Receiver} {agg raise p peer x}
    (held : Custody r.config.committee.length p r.authentic)
    (raised : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length (raise p s).1 r.authentic) :
    Custody r.config.committee.length (step r agg raise p peer x).1 r.authentic := by
  unfold step
  split
  · cases decision : (ReceiveVote.receive r.config {r.core with votes := p} peer x).decision <;>
      simp only [decision] <;> try exact held
    obtain ⟨rfl,height,_,_,_,auth⟩ := (ReceiveVote.pooled_iff ..).mp decision
    exact insertCustody held ⟨height,auth⟩ raised
  · exact held

theorem formed {r : Receiver} {agg raise p peer x qc}
    (held : Custody r.config.committee.length p r.authentic)
    (raised : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length (raise p s).1 r.authentic)
    (yes : (step r agg raise p peer x).2 = some qc) :
    r.halted = false ∧ r.tip < x.fields.height ∧ x.fields.height = r.core.height ∧ r.awaiting = false ∧
    ReceiveVote.Valid r.config x ∧
    qc.fields = x.fields ∧ Exact r.config.committee.length (step r agg raise p peer x).1 r.authentic agg x qc := by
  unfold step at yes ⊢
  split at yes
  · rename_i current
    have height := (VoteIngress.current_iff ..).mp current
    rw [if_pos current]
    cases decision : (ReceiveVote.receive r.config { r.core with votes := p } peer x).decision <;>
      simp only [decision] at yes ⊢ <;> try contradiction
    case pool y =>
      obtain ⟨rfl,_,_,bound,_,auth⟩ := (ReceiveVote.pooled_iff ..).mp decision
      have exactQC := insertExact held (show r.authentic _ from ⟨height.2.2.2.1,auth⟩) raised yes
      have positive := Nat.zero_lt_of_lt bound
      have fields := exactQC.triggerFields positive (fun v hv =>
        ⟨hv.2.1.trans auth.1.symm,hv.2.2.1.trans auth.2.1.symm,hv.1.trans height.2.2.2.1.symm⟩)
      exact ⟨height.1,height.2.2.1,height.2.2.2.1,height.2.2.2.2,auth,fields,exactQC⟩
  · contradiction

/-- Every successfully delivered vote in a finite ingress burst occurs in the
receiver's service order. This result preserves the original forwarding peer. -/
theorem delivered (decode : List UInt8 → Option Vote) (v : Vote) {bytes : List UInt8}
    (decoded : decode bytes = some v)
    (a : VoteIngress.Admission) (peer : Nat) (q : VoteIngress.Queue Vote) (every : Nat)
    (openGates : a.gateOpen = true ∧ a.alive = true ∧ a.lockAcquired = true ∧
      a.stillOpen = true ∧ a.stillAlive = true)
    (instanceId : v.fields.instanceId = a.instanceId) (remote : peer ∉ a.own)
    (room : q.sinceBulk + (VoteIngress.pushVote q a.cap peer v).rows.length < 2^32) :
    let queued := VoteIngress.pushVote q a.cap peer v
    VoteIngress.admitFrame decode (fun v => v.fields.instanceId) true a peer bytes q = some queued ∧
      VoteIngress.Envelope peer v ∈ VoteIngress.drain every queued queued.rows.length := by
  have ok := (VoteIngress.admission_iff (instanceOf := fun v : Vote => v.fields.instanceId)
    (wireGateOpen := true) (q := q)).mpr ⟨rfl,v,decoded,openGates.1,
    openGates.2.1,instanceId,remote,openGates.2.2.1,openGates.2.2.2.1,openGates.2.2.2.2,rfl⟩
  exact ⟨ok,(VoteIngress.drain_perm _ every _ rfl room).mem_iff.mpr (by simp [VoteIngress.pushVote])⟩

/-- A stable serviced sequence of network votes. Proxy replies and reports are
observations of on_vote. Neither inserts a share in the certificate pool. -/
def run (r : Receiver) (agg : Aggregate) (raise : Raise) (peer : Vote → Nat) :
    Nat → Pool → List Vote → Option (Nat × QC)
  | _, _, [] => none
  | handled, p, x :: xs =>
    let (after,qc) := step r agg raise p (peer x) x
    match qc with
    | some c => some (handled+1,c)
    | none => run r agg raise peer (handled+1) after xs

/-- The current proxy and stage-two receivers never invoke stage escalation
while pooling. Their result is independent of the reentry implementation. -/
theorem stableRun {r : Receiver} (eligible : 2 ≤ r.stage ∨ r.core.myIndex = some (r.core.proxy r.core.view))
    (agg : Aggregate) (a b : Raise) (peer : Vote → Nat) (xs : List Vote) (p : Pool) (handled : Nat) :
    run r agg a peer handled p xs = run r agg b peer handled p xs := by
  have same (pool : Pool) (x : Vote) : step r agg a pool (peer x) x = step r agg b pool (peer x) x := by
    simp only [step,VotePool.insert,noContagion (s := r.site) eligible,Bool.false_eq_true,if_false]
  induction xs generalizing p handled with
  | nil => rfl
  | cons x xs ih =>
    simp only [run,same]
    split <;> first | rfl | exact ih _ _

/-- Any first QC in a serviced sequence has a specific triggering vote.
The earlier sequence may contain invalid, duplicate or conflicting votes. -/
theorem runForms {r : Receiver} {agg raise peer handled p k qc} (xs : List Vote)
    (held : Custody r.config.committee.length p r.authentic)
    (raised : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length (raise p s).1 r.authentic)
    (result : run r agg raise peer handled p xs = some (k,qc)) :
    ∃ i x after, xs[i]? = some x ∧ k = handled+i+1 ∧ qc.fields = x.fields ∧
      Exact r.config.committee.length after r.authentic agg x qc := by
  induction xs generalizing p handled with
  | nil => contradiction
  | cons x rest ih =>
    cases one : step r agg raise p (peer x) x with
    | mk after certificate =>
      cases certificate with
      | none =>
        have kept := stepCustody (agg := agg) (peer := peer x) (x := x) held raised
        rw [one] at kept
        obtain ⟨i,v,last,atVote,count,same,exactQC⟩ :=
          ih kept (by simpa [run,one] using result)
        exact ⟨i+1,v,last,atVote,by omega,same,exactQC⟩
      | some out =>
        simp only [run,one,Option.some.injEq,Prod.mk.injEq] at result
        obtain ⟨rfl,rfl⟩ := result
        obtain ⟨_,_,_,_,_,same,exactQC⟩ := formed held raised (show (step r agg raise p (peer x) x).2 = some out by simp [one])
        exact ⟨0,x,_,rfl,rfl,same,exactQC⟩

private theorem run_eq {r : Receiver} {agg raise peer p handled} (xs : List Vote)
    (stage : 2 ≤ r.stage ∨ r.core.myIndex = some (r.core.proxy r.core.view)) (unique : (xs.map Vote.signer).Nodup)
    (eligible : ∀ x ∈ xs, VoteIngress.atHeight r.round (peer x) x.fields.instanceId x.fields.height = .current ∧
      ReceiveVote.near r.core.view x.fields.view = true ∧ ReceiveVote.Valid r.config x ∧
      x.signer < r.config.committee.length)
    (emptySlots : ∀ x ∈ xs, p x.fields.kind x.fields.view x.signer = none) :
    run r agg raise peer handled p xs = serviceAt r.config.committee.length agg raise r.site handled p xs := by
  induction xs generalizing p handled with
  | nil => rfl
  | cons x xs ih =>
    have ⟨cur,near,auth,bound⟩ := eligible x (by simp)
    have height := (VoteIngress.current_iff ..).mp cur
    have fresh := emptySlots x (by simp)
    have forward : (ReceiveVote.receive r.config {r.core with votes := p} (peer x) x).decision = .pool x :=
      (ReceiveVote.pooled_iff ..).mpr ⟨rfl,height.2.2.2.1,near,bound,fresh,auth⟩
    have noRaise := noContagion (s := r.site) stage r.config.committee.length (put r.config.committee.length p x) x
    have call : step r agg raise p (peer x) x = insert r.config.committee.length agg raise r.site p x := by
      simp [step,cur,forward]
    have u := List.nodup_cons.mp unique
    simp only [run,serviceAt,call,VotePool.insert,fresh,Option.isSome_none,Bool.false_eq_true,if_false,noRaise]
    cases hf : tryForm r.config.committee.length (put r.config.committee.length p x) r.site.high agg x with
    | some qc => rfl
    | none =>
      apply ih u.2 (fun y m => eligible y (by simp [m]))
      intro y m
      have diff : y.signer ≠ x.signer := fun eq => u.1 (List.mem_map.mpr ⟨y,m,eq⟩)
      simp [put,diff,emptySlots y (by simp [m])]

/-- Starting with an empty pool, a stable proxy or a receiver at stage two or higher forms
a certificate from a serviced exact quorum of distinct authentic shares.
The sender identity for each delivery is independent of the signing index. -/
theorem receivedFreshQuorum (r : Receiver) (agg : Aggregate) (raise : Raise) (peer : Vote → Nat)
    (x : Vote) (xs : List Vote) (fit : Fits r.config.committee.length (x::xs) x.fields)
    (votes : ∀ y ∈ x::xs, ReceiveVote.Valid r.config y)
    (current : r.halted = false ∧ r.tip < x.fields.height ∧ x.fields.height = r.core.height ∧
      r.awaiting = false ∧ ReceiveVote.near r.core.view x.fields.view = true)
    (stage : 2 ≤ r.stage ∨ r.core.myIndex = some (r.core.proxy r.core.view)) (active : blocked r.site.high x = false)
    (available : CanAggregate agg (x::xs)) :
    ∃ qc, run r agg raise peer 0 empty (x::xs) = some (quorum r.config.committee.length,qc) ∧ qc.fields = x.fields := by
  have eligible y (m : y ∈ x::xs) := fit.2.2 y m
  rw [run_eq (x::xs) stage fit.2.1 (by
    intro y m
    have same := (eligible y m).1
    have auth := votes y m
    exact ⟨(VoteIngress.current_iff ..).mpr ⟨current.1,auth.1,same ▸ current.2.1,
      same ▸ current.2.2.1,current.2.2.2.1⟩,same ▸ current.2.2.2.2,auth,(eligible y m).2⟩) (by simp [empty])]
  exact freshQuorumAt x xs fit stage active available

end Sumeragi.ReceivedQuorum
