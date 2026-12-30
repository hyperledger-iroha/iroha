import Sumeragi.DriverPrepareSigning
import Sumeragi.DriverVoteRoute
import Sumeragi.DriverTimeoutRelease

/-! Joint producer and driver histories for an original Prepare. Cache misses
emit the unsigned reservation before signing. Success adds a signed record
before any peer output. The same-key queue then coalesces the successive full
writes. Live consensus observations, admission, keys and storage have the
explicit interfaces used by the signing and driver models. -/
namespace Sumeragi.DriverPrepare
open PrepareReservation DriverPersistence DriverVoteRoute

abbrev Kernel := DriverPipeline.State
variable {α σ : Type}

def put (c : Config α σ) (d : Kernel) (extra : Nat) (v : Vote) (sig : Option σ) :=
  DriverPipeline.routeRecord d c.owner (c.encode extra ⟨v,sig⟩)

def network (c : Config α σ) (r : Routing) (v : Vote) (sig : σ) :=
  DriverVoteRoute.route r (c.packetId (c.packet v sig))

def send (c : Config α σ) (d : Kernel) (r : Routing) (v : Vote) (sig : σ) : Kernel :=
  match network c r v sig with
  | none => d
  | some delivery => (DriverPipeline.routeHeld d delivery.action).1

def prefixWrite (c : Config α σ) (d : Kernel) (x : Nat) (v : Vote) : Mode σ → Kernel
  | .fresh _ => put c d x v none
  | _ => d

def run (c : Config α σ) (d : Kernel) (r : Routing) (x : Nat) (v : Vote) : Mode σ → Kernel
  | .blocked => d
  | .refused => put c d x v none
  | .cached sig => send c (put c d x v (some sig)) r v sig
  | .fresh sig => send c (put c (put c d x v none) x v (some sig)) r v sig

private theorem routed {c : Config α σ} {d : Kernel} {r x v m sig}
    (has : Mode.signature m = some sig) :
    run c d r x v m = send c (put c (prefixWrite c d x v m) x v (some sig)) r v sig := by
  cases m <;> simp_all [Mode.signature, run, prefixWrite]

def Room (c : Config α σ) (d : Kernel) (x : Nat) (v : Vote) (m : Mode σ) :=
  (m ≠ .blocked → d.writes.last + 1 < 2^64) ∧
  (∀ sig, m = .fresh sig → (put c d x v none).writes.last + 1 < 2^64)

abbrev decideAt (c : Config α σ) (b : Service c) (s : Option (Snapshot σ)) (i : Input α) (r : Routing) :=
  prepare c b s i r.stage

/-- A concrete driver history starting from an original, actually produced
Prepare Send or Broadcast. The sequence bound refers to the signed snapshot
(including when a cached signature needs only one enqueue). -/
inductive Trace (c : Config α σ) (stored : Entry → Prop) (origin : Nat) (before : Option (Snapshot σ))
    (b0 : Service c) (i0 : Input α) (r0 : Routing) (sig : σ) (delivery : Delivery) :
    Option (Snapshot σ) → Kernel → Prop where
  | start {d} (prior : DriverPipeline.Reached stored d) (x : Nat) (valid : Bound c before)
      (has : (decideAt c b0 before i0 r0).signature = some sig)
      (sent : network c r0 i0.candidate sig = some delivery)
      (seq : origin = (prefixWrite c d x i0.candidate (decideAt c b0 before i0 r0)).writes.last + 1)
      (room : Room c d x i0.candidate (decideAt c b0 before i0 r0))
      (fresh : ∀ e ∈ (prefixWrite c d x i0.candidate (decideAt c b0 before i0 r0)).barrier.held,
        e.2 ≠ delivery.action) :
      Trace c stored origin before b0 i0 r0 sig delivery ((decideAt c b0 before i0 r0).next before i0.candidate)
        (run c d r0 x i0.candidate (decideAt c b0 before i0 r0))
  | prepare {s d} (past : Trace c stored origin before b0 i0 r0 sig delivery s d)
      (b : Service c) (i : Input α) (r : Routing) (x : Nat) (room : Room c d x i.candidate (decideAt c b s i r)) :
      Trace c stored origin before b0 i0 r0 sig delivery ((decideAt c b s i r).next s i.candidate)
        (run c d r x i.candidate (decideAt c b s i r))
  | snapshot {s d snap} (past : Trace c stored origin before b0 i0 r0 sig delivery s d)
      (cur : s = some snap) (x : Nat) (room : d.writes.last + 1 < 2^64) :
      Trace c stored origin before b0 i0 r0 sig delivery s (put c d x snap.reservation snap.signature)
  | otherKey {s d} (past : Trace c stored origin before b0 i0 r0 sig delivery s d) (k : Key) (ne : k ≠ c.owner)
      (contents : Nat) (room : d.writes.last + 1 < 2^64) :
      Trace c stored origin before b0 i0 r0 sig delivery s (DriverPipeline.routeRecord d k contents)
  | body {s d} (past : Trace c stored origin before b0 i0 r0 sig delivery s d) (h bytes : Nat)
      (room : d.writes.last + 1 < 2^64) :
      Trace c stored origin before b0 i0 r0 sig delivery s {d with writes := push d.writes (.body h bytes)}
  | prune {s d} (past : Trace c stored origin before b0 i0 r0 sig delivery s d) (h : Nat)
      (room : d.writes.last + 1 < 2^64) :
      Trace c stored origin before b0 i0 r0 sig delivery s {d with writes := push d.writes (.prune h)}
  | release {s d} (past : Trace c stored origin before b0 i0 r0 sig delivery s d) (h contents : Nat)
      (room : d.writes.last + 1 < 2^64) :
      Trace c stored origin before b0 i0 r0 sig delivery s {d with writes := push d.writes (.release h contents)}
  | offer {s d} (past : Trace c stored origin before b0 i0 r0 sig delivery s d) (a : DriverBarrier.Action)
      (gated : DriverBarrier.gated a = true) (different : a ≠ delivery.action) :
      Trace c stored origin before b0 i0 r0 sig delivery s (DriverPipeline.routeHeld d a).1
  | poll {s d} (past : Trace c stored origin before b0 i0 r0 sig delivery s d) (now : Time) :
      Trace c stored origin before b0 i0 r0 sig delivery s (DriverPipeline.poll d now).1
  | ok {s d} (past : Trace c stored origin before b0 i0 r0 sig delivery s d) (seq : Nat)
      (auth : ∀ e, accepted d.writes seq = some e → stored e) :
      Trace c stored origin before b0 i0 r0 sig delivery s (DriverPipeline.completeOk d seq).1
  | err {s d} (past : Trace c stored origin before b0 i0 r0 sig delivery s d) (seq : Nat) (w : Write) (now : Time)
      (returned : ReturnedWrite d.writes seq w) :
      Trace c stored origin before b0 i0 r0 sig delivery s (DriverPipeline.completeErr d seq w now)

private def Protected (old : Vote) (issued : σ) (snap : Snapshot σ) :=
  Compatible old snap.reservation ∧ (old.view = snap.reservation.view → snap.signature = some issued)

private def Source (c : Config α σ) (original : Vote) (issued : σ) (k : Key) (contents : Nat) :=
  k = c.owner → ∃ snap, c.decode contents = some snap ∧ Protected original issued snap

private abbrev After (c : Config α σ) (stored : Entry → Prop) (origin : Nat) (v : Vote) (issued : σ)
    (dst : Delivery) (d : Kernel) :=
  DriverRecordOrigin.After stored c.owner origin (· = dst.action) (Source c v issued) d

private structure Inv (c : Config α σ) (stored : Entry → Prop) (origin : Nat) (original : Vote)
    (issued : σ) (delivery : Delivery) (s : Option (Snapshot σ)) (d : Kernel) : Prop where
  path : After c stored origin original issued delivery d
  bound : Bound c s
  current : ∃ snap, s = some snap ∧ Protected original issued snap

private theorem putAfter {c : Config α σ} {stored origin old issued dst d} (past : After c stored origin old issued dst d)
    (x : Nat) (v : Vote) (sig : Option σ) (cmp : Protected old issued ⟨v,sig⟩) (room : d.writes.last+1 < 2^64) :
    After c stored origin old issued dst (put c d x v sig) :=
  .record past _ _ (fun _ => ⟨⟨v,sig⟩,c.roundTrip _ _,cmp⟩) room

private theorem sendAfter {c : Config α σ} {stored origin old issued dst d} (past : After c stored origin old issued dst d)
    (r : Routing) (v : Vote) (sig : σ) : After c stored origin old issued dst (send c d r v sig) := by
  unfold send
  split
  · exact past
  · exact .offer past _

private theorem vote_eq {a b : Vote} (view : a.view = b.view) (value : a.value = b.value) : a = b := by
  cases a
  cases b
  simp_all

private theorem initial {c : Config α σ} {stored origin s b i r sig dst d} (prior : DriverPipeline.Reached stored d)
    (x : Nat) (valid : Bound c s) (has : (decideAt c b s i r).signature = some sig)
    (sent : network c r i.candidate sig = some dst)
    (seq : origin = (prefixWrite c d x i.candidate (decideAt c b s i r)).writes.last + 1)
    (room : Room c d x i.candidate (decideAt c b s i r))
    (fresh : ∀ e ∈ (prefixWrite c d x i.candidate (decideAt c b s i r)).barrier.held, e.2 ≠ dst.action) :
    Inv c stored origin i.candidate sig dst ((decideAt c b s i r).next s i.candidate)
      (run c d r x i.candidate (decideAt c b s i r)) := by
  let m := decideAt c b s i r
  have same : Protected i.candidate sig ⟨i.candidate,some sig⟩ := ⟨Or.inr ⟨rfl,rfl⟩, fun _ => rfl⟩
  have reached : DriverPipeline.Reached stored (prefixWrite c d x i.candidate m) ∧
      (prefixWrite c d x i.candidate m).writes.last + 1 < 2^64 := by
    cases eq : m with
    | blocked | refused => change m.signature = some sig at has; simp [eq, Mode.signature] at has
    | cached y => exact ⟨prior, room.1 (by change m ≠ _; simp [eq])⟩
    | fresh y => exact ⟨.record prior _ _ (room.1 (by change m ≠ _; simp [eq])), room.2 y eq⟩
  rw [routed has, send, sent]
  refine ⟨.offer (.start reached.1 (c.encode x ⟨i.candidate,some sig⟩)
    (fun _ => ⟨_,c.roundTrip _ _,same⟩) seq reached.2 fresh) _, boundedNext valid, ?_⟩
  cases hm : decideAt c b s i r <;> simp_all [Mode.next, Mode.signature]

private theorem nextInv {c : Config α σ} {stored origin old issued dst s d}
    (inv : Inv c stored origin old issued dst s d) (b : Service c) (i : Input α) (r : Routing)
    (x : Nat) (room : Room c d x i.candidate (decideAt c b s i r)) :
    Inv c stored origin old issued dst ((decideAt c b s i r).next s i.candidate) (run c d r x i.candidate (decideAt c b s i r)) := by
  let m := decideAt c b s i r
  change Inv c stored origin old issued dst (m.next s i.candidate) (run c d r x i.candidate m)
  by_cases skip : m = .blocked
  · simpa [skip, Mode.next, run] using inv
  obtain ⟨previous,held,cmp⟩ := inv.current
  have permit := admits inv.bound skip
  rw [held] at permit
  have relation := (permits_iff previous.reservation i.candidate).mp permit
  have next := cmp.1.trans relation
  have cacheAtOrigin (same : old.view = i.candidate.view) : m = .cached issued := by
    have prevView : old.view = previous.reservation.view := by
      apply UInt64.toNat_inj.mp
      have eq := congrArg UInt64.toNat same
      rcases cmp.1 with lt | ⟨eqv,_⟩ <;> rcases relation with gt | ⟨eqw,_⟩ <;> omega
    have value : previous.reservation.value = i.candidate.value := by
      rcases relation with lt | ⟨_,eq⟩
      · have eq := congrArg UInt64.toNat (prevView.symm.trans same)
        omega
      · exact eq
    have exactVote : i.candidate = previous.reservation := vote_eq (same.symm.trans prevView) value.symm
    have kept := cmp.2 prevView
    change prepare c b s i r.stage = _
    rw [held]
    exact exactCacheWins b kept exactVote r.stage (by simpa [m,decideAt,held] using skip)
  have bounded : Bound c (m.next s i.candidate) := boundedNext inv.bound
  have capacity := room.1 skip
  cases eq : m with
  | blocked => exact (skip eq).elim
  | refused =>
    have protect : Protected old issued ⟨i.candidate,none⟩ := ⟨next,fun same => by
      have h := eq.symm.trans (cacheAtOrigin same); contradiction⟩
    exact ⟨putAfter inv.path x _ none protect capacity, eq ▸ bounded, ⟨_,rfl,protect⟩⟩
  | cached y =>
    have protect : Protected old issued ⟨i.candidate,some y⟩ := ⟨next,fun same => by
      have h := eq.symm.trans (cacheAtOrigin same); cases h; rfl⟩
    exact ⟨sendAfter (putAfter inv.path x _ (some y) protect capacity) r _ y, eq ▸ bounded, ⟨_,rfl,protect⟩⟩
  | fresh y =>
    have advanced : old.view ≠ i.candidate.view := fun same => by
      have h := eq.symm.trans (cacheAtOrigin same); contradiction
    have keep (a : Option σ) : Protected old issued ⟨i.candidate,a⟩ := ⟨next,fun h => (advanced h).elim⟩
    have unsigned := putAfter inv.path x _ none (keep none) capacity
    have signed := putAfter unsigned x _ (some y) (keep _) (room.2 y eq)
    exact ⟨sendAfter signed r _ y, eq ▸ bounded, ⟨_,rfl,keep _⟩⟩

private theorem safe {c : Config α σ} {stored origin before b i r sig dst s d}
    (path : Trace c stored origin before b i r sig dst s d) :
    Inv c stored origin i.candidate sig dst s d ∧ (decideAt c b before i r).signature = some sig ∧
      Bound c before ∧ network c r i.candidate sig = some dst := by
  induction path with
  | start prior x valid has sent eq room fresh =>
    exact ⟨initial prior x valid has sent eq room fresh, has, valid, sent⟩
  | prepare _ bk ik rt x room ih => exact ⟨nextInv ih.1 bk ik rt x room,ih.2⟩
  | snapshot _ cur x room ih =>
    obtain ⟨snap,h,cmp⟩ := ih.1.current
    obtain rfl := Option.some.inj (cur.symm.trans h)
    exact ⟨{ih.1 with path := putAfter ih.1.path x _ _ cmp room},ih.2⟩
  | otherKey _ k ne contents room ih =>
    exact ⟨{ih.1 with path := .record ih.1.path k contents (fun eq => (ne eq).elim) room},ih.2⟩
  | body _ h bytes room ih => exact ⟨{ih.1 with path := .body ih.1.path h bytes room},ih.2⟩
  | prune _ h room ih => exact ⟨{ih.1 with path := .prune ih.1.path h room},ih.2⟩
  | release _ h v room ih => exact ⟨{ih.1 with path := .release ih.1.path h v room},ih.2⟩
  | offer _ a _ _ ih => exact ⟨{ih.1 with path := .offer ih.1.path a},ih.2⟩
  | poll _ now ih => exact ⟨{ih.1 with path := .poll ih.1.path now},ih.2⟩
  | ok _ seq auth ih => exact ⟨{ih.1 with path := .ok ih.1.path seq auth},ih.2⟩
  | err _ seq w now ret ih => exact ⟨{ih.1 with path := .err ih.1.path seq w now ret},ih.2⟩

theorem Trace.selected {c : Config α σ} {stored origin before b i r sig dst s d}
    (path : Trace c stored origin before b i r sig dst s d) : network c r i.candidate sig = some dst :=
  (safe path).2.2.2

/-- Both Send and Broadcast carry precisely this authorized signed Prepare.
The newest acknowledged full record may have advanced to a later view. If
its view is unchanged, the block digest and execution digest both agree. -/
theorem published {c : Config α σ} {stored origin before b i r sig dst s d rs}
    (history : Trace c stored origin before b i r sig dst s d)
    (sent : DriverTimeoutRelease.ToEffect stored d dst.action rs) :
    c.readPacket dst.action.id = some (c.packet i.candidate sig) ∧ Authentic c i.candidate sig ∧
    (cache before i.candidate = some sig ∨ ∃ a, i.admission = some a ∧
      candidateAllowed c before i r.stage a = true ∧ b.check a (request c i) = true ∧
      b.sign c.slot c.domain i.candidate = some sig) ∧
    ∃ n bytes snap, origin ≤ n ∧ DriverTimeoutRelease.lastFile c.owner rs = some ⟨n,.record c.owner bytes⟩ ∧
      stored ⟨n,.record c.owner bytes⟩ ∧ c.decode bytes = some snap ∧ Compatible i.candidate snap.reservation ∧
      (i.candidate.view = snap.reservation.view →
        i.candidate.value = snap.reservation.value ∧ snap.signature = some sig) := by
  obtain ⟨inv,has,bound,net⟩ := safe history
  have details := cause c b bound i r.stage
  have id := (deliveryShape net).1
  rw [id]
  refine ⟨c.packetRoundTrip _ _, ?_⟩
  have due : Authentic c i.candidate sig ∧ (cache before i.candidate = some sig ∨ ∃ a,
      i.admission = some a ∧ candidateAllowed c before i r.stage a = true ∧
      b.check a (request c i) = true ∧ b.sign c.slot c.domain i.candidate = some sig) := by
    change (prepare c b before i r.stage).signature = some sig at has
    cases hm : prepare c b before i r.stage <;> rw [hm] at details <;> simp [hm,Mode.signature] at has
    case cached => subst sig; exact ⟨details.2.2, .inl details.2.1⟩
    case fresh =>
      subst sig
      obtain ⟨_,a,src,admitted,checked,signed,auth⟩ := details
      exact ⟨auth,.inr ⟨a,src,admitted,checked,signed⟩⟩
  obtain ⟨n,k,lo,file,disk,src⟩ := DriverTimeoutRelease.receiptSource inv.path rfl sent
  obtain ⟨snap,read,cmp⟩ := src rfl
  refine ⟨due.1,due.2,n,k,snap,lo,file,disk,read,cmp.1,?_⟩
  intro same
  refine ⟨?_,cmp.2 same⟩
  rcases cmp.1 with lt | eq
  · simp [same] at lt
  · exact eq.2

end Sumeragi.DriverPrepare
