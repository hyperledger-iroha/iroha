import Sumeragi.DriverTimeoutRelease

/-! Joint execution of the fixed-height timeout reducer and one node kernel.
Owner records are constructed from the reducer state or its actual outputs.
An opaque full-record identity retains a timeout projection through serialization.
The remaining consensus fields can differ at every ordinary persistence call. -/
namespace Sumeragi.DriverCoupled
open DriverTimeoutReservation DriverTimeoutRelease DriverPersistence

abbrev Reducer := DriverTimeoutReservation.State
abbrev Kernel := DriverPipeline.State

structure Config (QC Epoch Sig : Type) where
  domain : Domain Nat Epoch
  keyAt : Nat → Nat
  slot : Nat
  index : Nat
  qcView : QC → View
  sign : Nat → SignFields Nat Epoch → Option Sig
  /-- The first argument identifies all other fields in the full record. -/
  encode : Nat → Reservation QC → Nat
  decode : Nat → Option (Reservation QC)
  roundTrip : ∀ extra r, decode (encode extra r) = some r
  /-- Opaque identity of the full timeout vote held in a broadcast. The read
  law applies to all packets that this instance and signing index can emit. -/
  packetId : Vote Nat Epoch QC Sig → Nat
  readPacket : Nat → Option (Vote Nat Epoch QC Sig)
  packetRoundTrip : ∀ r sig,
    readPacket (packetId ⟨domain, r, index, sig⟩) = some ⟨domain, r, index, sig⟩

variable {α ε σ : Type}

def Config.owner (c : Config α ε σ) := ownerOf c.domain c.keyAt c.slot

def Config.packetAction (c : Config α ε σ) (v : Vote Nat ε α σ) : DriverBarrier.Action :=
  ⟨.Broadcast, 0, c.packetId v, DriverBarrier.timeoutPayloadBytes⟩

def Config.broadcastWith (c : Config α ε σ) (answer : Nat → SignFields Nat ε → Option σ)
    (r : Reservation α) : Option DriverBarrier.Action :=
  (buildTimeout c.domain c.slot c.index c.qcView r answer).map c.packetAction

/-- The target occurrence of the origin request. The trace starts only on a
successful broadcast. A declined signature has no broadcast to select. -/
def Config.broadcast (c : Config α ε σ) (r : Reservation α) : DriverBarrier.Action :=
  (c.broadcastWith c.sign r).getD ⟨.LocalFault, 0, 0, 0⟩

theorem exactWire (c : Config α ε σ) {r : Reservation α} {sig : σ}
    (wire : buildTimeout c.domain c.slot c.index c.qcView r c.sign =
      some ⟨c.domain,r,c.index,sig⟩) :
    c.broadcast r = c.packetAction ⟨c.domain,r,c.index,sig⟩ ∧
    c.readPacket (c.broadcast r).id = some ⟨c.domain,r,c.index,sig⟩ := by
  simp [Config.broadcast, Config.broadcastWith, wire, Config.packetAction, c.packetRoundTrip]

/-- The barrier distinguishes different signatures even at identical view,
QC, instance, epoch, height and signer index. -/
theorem packetAction_injective (c : Config α ε σ) {a b : Reservation α} {x y : σ}
    (same : c.packetAction ⟨c.domain,a,c.index,x⟩ = c.packetAction ⟨c.domain,b,c.index,y⟩) :
    a = b ∧ x = y := by
  have h := congrArg (fun p : DriverBarrier.Action => c.readPacket p.id) same
  simp [Config.packetAction, c.packetRoundTrip] at h
  exact h

/-- A call-specific backend outcome permits temporary signing refusals. -/
def Config.stepWith (c : Config α ε σ) (answer : Nat → SignFields Nat ε → Option σ)
    (s : Reducer α) (i : Input α) :=
  DriverTimeoutReservation.attempt s (withSigner c.domain c.slot c.index c.qcView answer s i)

def Config.step (c : Config α ε σ) := c.stepWith c.sign

/-- Route Core's emitted actions in their original order. The signer request
is a reducer observation and has no independent driver action. -/
def routeWith (c : Config α ε σ) (answer : Nat → SignFields Nat ε → Option σ)
    (extra : Nat) (d : Kernel) : List (Output α) → Kernel
  | [] => d
  | .persist r :: rest => routeWith c answer extra (DriverPipeline.routeRecord d c.owner (c.encode extra r)) rest
  | .sign _ :: rest => routeWith c answer extra d rest
  | .broadcast r :: rest =>
    let d := match c.broadcastWith answer r with
      | none => d
      | some packet => (DriverPipeline.routeHeld d packet).1
    routeWith c answer extra d rest

def route (c : Config α ε σ) := routeWith c c.sign

/-- One origin timeout and all subsequent events in the same validator,
instance, height and kernel lifetime. The source of every same-key write is
fixed by the transition. An intact Core restore reads the newest matching
successful file. Starting a new kernel discards its held actions. -/
inductive Trace (c : Config α ε σ) (stored : Entry → Prop) (origin : Nat)
    (before : Reducer α) (request : Input α) : Reducer α → Kernel → Prop where
  | start {d} (prior : DriverPipeline.Reached stored d) (extra : Nat)
      (emitted : .broadcast (chosen before request) ∈ (c.step before request).2)
      (seq : origin = d.writes.last + 1) (room : d.writes.last + 1 < 2^64)
      (fresh : ∀ e ∈ d.barrier.held, e.2 ≠ c.broadcast (chosen before request)) :
      Trace c stored origin before request (c.step before request).1 (route c extra d (c.step before request).2)
  | sign {s d} (past : Trace c stored origin before request s d) (i : Input α) (extra : Nat)
      (answer : Nat → SignFields Nat ε → Option σ)
      (room : permitted s i = true → d.writes.last + 1 < 2^64) :
      Trace c stored origin before request (c.stepWith answer s i).1
        (routeWith c answer extra d (c.stepWith answer s i).2)
  | persist {s d r} (past : Trace c stored origin before request s d) (present : s.record = some r)
      (extra : Nat) (room : d.writes.last + 1 < 2^64) :
      Trace c stored origin before request s (DriverPipeline.routeRecord d c.owner (c.encode extra r))
  | otherKey {s d} (past : Trace c stored origin before request s d) (k : Key) (other : k ≠ c.owner)
      (contents : Nat) (room : d.writes.last + 1 < 2^64) :
      Trace c stored origin before request s (DriverPipeline.routeRecord d k contents)
  | body {s d} (past : Trace c stored origin before request s d) (height bytes : Nat)
      (room : d.writes.last + 1 < 2^64) :
      Trace c stored origin before request s {d with writes := push d.writes (.body height bytes)}
  | prune {s d} (past : Trace c stored origin before request s d) (height : Nat)
      (room : d.writes.last + 1 < 2^64) :
      Trace c stored origin before request s {d with writes := push d.writes (.prune height)}
  | offer {s d} (past : Trace c stored origin before request s d) (a : DriverBarrier.Action)
      (gated : DriverBarrier.gated a = true) (other : a ≠ c.broadcast (chosen before request)) :
      Trace c stored origin before request s (DriverPipeline.routeHeld d a).1
  | poll {s d} (past : Trace c stored origin before request s d) (now : Time) :
      Trace c stored origin before request s (DriverPipeline.poll d now).1
  | ok {s d} (past : Trace c stored origin before request s d) (seq : Nat)
      (auth : ∀ e, accepted d.writes seq = some e → stored e) :
      Trace c stored origin before request s (DriverPipeline.completeOk d seq).1
  | err {s d} (past : Trace c stored origin before request s d) (seq : Nat) (w : Write) (now : Time)
      (returned : ReturnedWrite d.writes seq w) :
      Trace c stored origin before request s (DriverPipeline.completeErr d seq w now)
  | restore {s d} (past : Trace c stored origin before request s d) (n contents : Nat)
      (answer : Nat → SignFields Nat ε → Option σ)
      (file : lastFile c.owner d.receipts = some ⟨n, .record c.owner contents⟩)
      (intact : c.decode contents = s.record) :
      Trace c stored origin before request (recoverTimeout c.domain c.slot c.index c.qcView answer
        (c.decode contents)).1 d

private def Source (c : Config α ε σ) (original : Reservation α) (k : Key) (contents : Nat) :=
  k = c.owner → ∃ next, c.decode contents = some next ∧ Compatible original next

private abbrev FromOrigin (c : Config α ε σ) (stored : Entry → Prop) (origin : Nat)
    (original : Reservation α) (d : Kernel) :=
  DriverRecordOrigin.After stored c.owner origin (· = c.broadcast original) (Source c original) d

private def HasSignature (c : Config α ε σ) (r : Reservation α) :=
  ∃ sig, c.sign c.slot ⟨c.domain, r.view, r.carried.map c.qcView, r.load⟩ = some sig ∧
    buildTimeout c.domain c.slot c.index c.qcView r c.sign = some ⟨c.domain, r, c.index, sig⟩

private structure Invariant (c : Config α ε σ) (stored : Entry → Prop) (origin : Nat)
    (original : Reservation α) (s : Reducer α) (d : Kernel) : Prop where
  path : FromOrigin c stored origin original d
  aligned : Aligned s
  current : ∃ r, s.record = some r ∧ Compatible original r
  signed : HasSignature c original

private theorem emittedForm (r : Reservation α) (signed recipients : Bool) :
    emissions r signed recipients = [.persist r, .sign r] ++
      (if signed && recipients then [.broadcast r] else []) := by
  cases signed <;> cases recipients <;> rfl

private theorem startInv {c : Config α ε σ} {stored origin before request d}
    (prior : DriverPipeline.Reached stored d) (extra : Nat)
    (emitted : .broadcast (chosen before request) ∈ (c.step before request).2)
    (seq : origin = d.writes.last + 1) (room : d.writes.last + 1 < 2^64)
    (fresh : ∀ e ∈ d.barrier.held, e.2 ≠ c.broadcast (chosen before request)) :
    Invariant c stored origin (chosen before request) (c.step before request).1
      (route c extra d (c.step before request).2) := by
  let r := chosen before request
  obtain ⟨recorded, order, _, _⟩ := broadcast_reserved emitted
  obtain ⟨sig, _, signed, wire⟩ := instantiatedBroadcast emitted
  let input := withSigner c.domain c.slot c.index c.qcView c.sign before request
  have allowed : permitted before input = true := by
    by_cases h : permitted before input = true
    · exact h
    · change .broadcast (chosen before request) ∈ (DriverTimeoutReservation.attempt before input).2 at emitted
      simp [DriverTimeoutReservation.attempt, h] at emitted
  have aligned : Aligned (c.step before request).1 := by
    change Aligned (DriverTimeoutReservation.attempt before input).1
    simp [DriverTimeoutReservation.attempt, allowed, Aligned, chosen]
  have source : Source c r c.owner (c.encode extra r) := fun _ =>
    ⟨r, c.roundTrip extra r, Or.inr rfl⟩
  have initial : FromOrigin c stored origin r (DriverPipeline.routeRecord d c.owner (c.encode extra r)) :=
    .start prior (c.encode extra r) source seq room fresh
  have ordered : (c.step before request).2 = [.persist r, .sign r, .broadcast r] := order
  rw [ordered]
  change buildTimeout c.domain c.slot c.index c.qcView r c.sign = some ⟨c.domain,r,c.index,sig⟩ at wire
  simp only [route, routeWith, Config.broadcastWith, wire, Option.map_some]
  exact ⟨.offer initial _, aligned, ⟨r, recorded, Or.inr rfl⟩, sig, signed, wire⟩

private theorem signInv {c : Config α ε σ} {stored origin original s d}
    (prev : Invariant c stored origin original s d) (i : Input α) (extra : Nat)
    (answer : Nat → SignFields Nat ε → Option σ) (room : permitted s i = true → d.writes.last + 1 < 2^64) :
    Invariant c stored origin original (c.stepWith answer s i).1 (routeWith c answer extra d (c.stepWith answer s i).2) := by
  let input := withSigner c.domain c.slot c.index c.qcView answer s i
  change Invariant c stored origin original (DriverTimeoutReservation.attempt s input).1
    (routeWith c answer extra d (DriverTimeoutReservation.attempt s input).2)
  by_cases ok : permitted s input = true
  · let next := chosen s input
    obtain ⟨r, held, earlier⟩ := prev.current
    have later := earlier.trans (allowedAdvance prev.aligned ok held)
    have source : Source c original c.owner (c.encode extra next) := fun _ =>
      ⟨next, c.roundTrip extra next, later⟩
    have p := DriverRecordOrigin.After.record prev.path c.owner (c.encode extra next) source (room ok)
    simp only [DriverTimeoutReservation.attempt, ok, if_true, emittedForm, List.cons_append,
      List.nil_append, routeWith]
    constructor
    · split
      · simp only [routeWith]
        split
        · exact p
        · exact .offer p _
      · exact p
    · rfl
    · exact ⟨next, rfl, later⟩
    · exact prev.signed
  · simpa [DriverTimeoutReservation.attempt, ok, routeWith] using prev

private theorem safe {c : Config α ε σ} {stored origin before request s d}
    (path : Trace c stored origin before request s d) :
    Invariant c stored origin (chosen before request) s d := by
  induction path with
  | start prior extra emitted seq room fresh => exact startInv prior extra emitted seq room fresh
  | sign _ i extra answer room ih => exact signInv ih i extra answer room
  | @persist s d r _ present extra room ih =>
    obtain ⟨x, eq, compat⟩ := ih.current
    have xr : x = r := Option.some.inj (eq.symm.trans present)
    subst x
    exact {ih with path := .record ih.path _ _ (fun _ => ⟨r, c.roundTrip extra r, compat⟩) room}
  | otherKey _ k other v room ih =>
    exact {ih with path := .record ih.path k v (fun eq => (other eq).elim) room}
  | body _ h v room ih => exact {ih with path := .body ih.path h v room}
  | prune _ h room ih => exact {ih with path := .prune ih.path h room}
  | offer _ a _ _ ih => exact {ih with path := .offer ih.path a}
  | poll _ now ih => exact {ih with path := .poll ih.path now}
  | ok _ seq auth ih => exact {ih with path := .ok ih.path seq auth}
  | err _ seq w now ret ih => exact {ih with path := .err ih.path seq w now ret}
  | restore _ _ _ _ _ intact ih =>
    exact ⟨ih.path, rfl, by simpa [recoverTimeout, restored, intact] using ih.current, ih.signed⟩

/-- A published timeout is signed by this slot for the original reservation.
At its release the newest acknowledged record for the owner fences Prepare and
Commit through that view. Full QC equality at an equal view includes no QC.
No premise classifies enqueued records by compatibility or history membership. -/
theorem published {c : Config α ε σ} {stored origin before request s d receipts}
    (path : Trace c stored origin before request s d)
    (sent : ToEffect stored d (c.broadcast (chosen before request)) receipts) :
    let r := chosen before request
    ∃ sig n contents next,
      c.sign c.slot ⟨c.domain, r.view, r.carried.map c.qcView, r.load⟩ = some sig ∧
      buildTimeout c.domain c.slot c.index c.qcView r c.sign = some ⟨c.domain,r,c.index,sig⟩ ∧
      origin ≤ n ∧ lastFile c.owner receipts = some ⟨n, .record c.owner contents⟩ ∧
      stored ⟨n, .record c.owner contents⟩ ∧ c.decode contents = some next ∧ RestartFence r next := by
  have inv := safe path
  obtain ⟨sig, signed, wire⟩ := inv.signed
  obtain ⟨n, contents, lo, file, disk, source⟩ := receiptSource inv.path rfl sent
  obtain ⟨next, decoded, compat⟩ := source rfl
  exact ⟨sig, n, contents, next, signed, wire, lo, file, disk, decoded, restartFence compat⟩

/-- The selected occurrence is in the kernel's actual completion output,
including when the worker wrote a superseding record. -/
theorem released {c : Config α ε σ} {stored origin before request s d}
    (path : Trace c stored origin before request s d) (seq : Nat)
    (auth : ∀ e, accepted d.writes seq = some e → stored e)
    (out : c.broadcast (chosen before request) ∈ (DriverPipeline.completeOk d seq).2) :
    ∃ n contents next, origin ≤ n ∧
      lastFile c.owner (DriverPipeline.completeOk d seq).1.receipts = some ⟨n,.record c.owner contents⟩ ∧
      stored ⟨n,.record c.owner contents⟩ ∧ c.decode contents = some next ∧
      RestartFence (chosen before request) next := by
  obtain ⟨_,n,contents,next,_,_,facts⟩ := published path (.released seq auth out)
  exact ⟨n,contents,next,facts⟩

/-- Bijective base-257 digits of a load attestation (each byte shifted by one, so the
empty load is `0`): the demo's record and packet identities keep the signed load. -/
private def encodeLoad : List UInt8 → Nat
  | [] => 0
  | b :: bs => b.toNat + 1 + 257 * encodeLoad bs

private def decodeLoadAux : Nat → Nat → List UInt8
  | 0, _ => []
  | fuel + 1, n => if n = 0 then [] else UInt8.ofNat ((n - 1) % 257) :: decodeLoadAux fuel ((n - 1) / 257)

private def decodeLoad (n : Nat) : List UInt8 := decodeLoadAux n n

private theorem decodeLoadAux_encode (l : List UInt8) :
    ∀ fuel, encodeLoad l ≤ fuel → decodeLoadAux fuel (encodeLoad l) = l := by
  induction l with
  | nil => intro fuel _; cases fuel <;> simp [encodeLoad, decodeLoadAux]
  | cons b bs ih =>
    intro fuel le
    have hb : b.toNat < 256 := b.toNat_lt
    cases fuel with
    | zero => simp [encodeLoad] at le
    | succ f =>
      have h1 : (b.toNat + 1 + 257 * encodeLoad bs - 1) % 257 = b.toNat := by omega
      have h2 : (b.toNat + 1 + 257 * encodeLoad bs - 1) / 257 = encodeLoad bs := by omega
      have h3 : encodeLoad bs ≤ f := by simp only [encodeLoad] at le; omega
      simp only [encodeLoad, decodeLoadAux]
      rw [if_neg (by omega), h1, h2, ih f h3, UInt8.ofNat_toNat]

private theorem decodeLoad_encodeLoad (l : List UInt8) : decodeLoad (encodeLoad l) = l :=
  decodeLoadAux_encode l _ (Nat.le_refl _)

private theorem splitView (v : View) (e : Nat) :
    Fin.ofNat (2^64) (v.val + 2^64 * e) = v ∧ (v.val + 2^64 * e) / 2^64 = e := by
  refine ⟨Fin.ext ?_, by omega⟩
  simp [Fin.ofNat]

private def demo : Config Empty Nat (Fin (2^64)) where
  domain := ⟨7,9,1⟩
  keyAt := fun slot => 20 + slot
  slot := 1
  index := 2
  qcView := Empty.elim
  sign := fun _ _ => some 47
  encode := fun _ r => r.view.val + 2^64 * encodeLoad r.load
  decode := fun n => some ⟨Fin.ofNat (2^64) n, none, decodeLoad (n / 2^64)⟩
  roundTrip := by
    intro _ r
    obtain ⟨v, q, l⟩ := r
    cases q with
    | none =>
      obtain ⟨hv, hl⟩ := splitView v (encodeLoad l)
      simp only [hv, hl, decodeLoad_encodeLoad]
    | some x => exact x.elim
  packetId := fun vote =>
    vote.reservation.view.val + 2^64 * (vote.signature.val + 2^64 * encodeLoad vote.reservation.load)
  readPacket := fun n => some ⟨⟨7,9,1⟩, ⟨Fin.ofNat (2^64) n, none, decodeLoad (n / 2^64 / 2^64)⟩, 2,
    Fin.ofNat (2^64) (n / 2^64)⟩
  packetRoundTrip := by
    intro r sig
    obtain ⟨v, q, l⟩ := r
    cases q with
    | some x => exact x.elim
    | none =>
      obtain ⟨hv, hd⟩ := splitView v (sig.val + 2^64 * encodeLoad l)
      obtain ⟨hs, hl⟩ := splitView sig (encodeLoad l)
      simp only [hv, hd, hs, hl, decodeLoad_encodeLoad]

private def req (w : View) : Input Empty := ⟨w, w, none, [], true, true, true⟩
private def boot := DriverPipeline.initial ⟨10,1000⟩ 8 1000
private def fresh : Reducer Empty := restored none none
private def first := demo.step fresh (req 3)
private def held := route demo 8 boot first.2
private def second := demo.step first.1 (req 4)
private def replaced := route demo 11 held second.2
private def running := (DriverPipeline.poll replaced 100).1
private def written (e : Entry) := e = ⟨2,.record demo.owner 4⟩ ∨ e = ⟨3,.record demo.owner 4⟩

private theorem demoAck (e : Entry) (hit : accepted running.writes 2 = some e) : written e := by
  have actual : accepted running.writes 2 = some ⟨2,.record demo.owner 4⟩ := by decide +kernel
  exact Or.inl (Option.some.inj (hit.symm.trans actual))

/-- The real projected reducers sign views 3 and 4. The queue coalesces their
records before its first poll, then its one successful write releases both
votes. The origin vote is covered by the view-4 file. -/
theorem supersededExample :
    Trace demo written 1 fresh (req 3) second.1 running ∧
    (DriverPipeline.completeOk running 2).2 =
      [demo.broadcast (chosen fresh (req 3)), demo.broadcast (chosen first.1 (req 4))] ∧
    ∃ n contents next, 1 ≤ n ∧
      lastFile demo.owner (DriverPipeline.completeOk running 2).1.receipts = some ⟨n,.record demo.owner contents⟩ ∧
      written ⟨n,.record demo.owner contents⟩ ∧ demo.decode contents = some next ∧
      RestartFence (chosen fresh (req 3)) next := by
  have start : Trace demo written 1 fresh (req 3) first.1 held :=
    .start (.init _ _ _) 8 (by decide +kernel) rfl (by decide) (by simp [DriverPipeline.initial])
  have path : Trace demo written 1 fresh (req 3) second.1 running :=
    .poll (.sign start (req 4) 11 demo.sign (fun _ => by decide +kernel)) 100
  exact ⟨path, by decide +kernel, released path 2 demoAck (by decide +kernel)⟩

private def completed := (DriverPipeline.completeOk running 2).1
private def resumed := (recoverTimeout demo.domain demo.slot demo.index demo.qcView
  (fun _ _ => (none : Option (Fin (2^64)))) (demo.decode 4)).1

/-- The reopened view-four record fences the reducer even if the backend
declines to rebuild its cached vote. A later successful service call can
resign that same view and issue its persist/broadcast in order. -/
theorem restoredRetryExample :
    Trace demo written 1 fresh (req 3) resumed completed ∧
    resumed.mine = none ∧ resumed.fence = some 4 ∧
    (demo.step resumed (req 4)).2 =
      [.persist ⟨4,none,[]⟩, .sign ⟨4,none,[]⟩, .broadcast ⟨4,none,[]⟩] := by
  have past := Trace.ok supersededExample.1 2 demoAck
  exact ⟨.restore past 2 4 (fun _ _ => none) (by decide +kernel) (by decide +kernel),
    by decide +kernel, by decide +kernel, by decide +kernel⟩

private def alternate : Nat → SignFields Nat Nat → Option (Fin (2^64)) := fun _ _ => some 48
private def retryCall := demo.stepWith alternate resumed (req 4)
private def retryWork := (DriverPipeline.poll (routeWith demo alternate 16 completed retryCall.2) 200).1

/-- The first view-four vote has signature 47. An intact restart followed
by a successful exact-view retry yields signature 48 from that call. The two
completions release their respective signed votes, both carrying the same
reservation and zero retained bulk payload bytes. -/
theorem distinctRetrySignature :
    let r := chosen resumed (req 4)
    let wire : Vote Nat Nat Empty (Fin (2^64)) := ⟨demo.domain,r,demo.index,48⟩
    Trace demo written 1 fresh (req 3) retryCall.1 (DriverPipeline.completeOk retryWork 3).1 ∧
    demo.broadcast r ∈ (DriverPipeline.completeOk running 2).2 ∧
    demo.readPacket (demo.broadcast r).id = some ⟨demo.domain,r,demo.index,47⟩ ∧
    (DriverPipeline.completeOk retryWork 3).2 = [demo.packetAction wire] ∧
    demo.readPacket (demo.packetAction wire).id = some wire ∧ (demo.packetAction wire).bytes = 0 ∧
    demo.broadcast r ∉ (DriverPipeline.completeOk retryWork 3).2 := by
  have pending : Trace demo written 1 fresh (req 3) retryCall.1 retryWork :=
    .poll (.sign restoredRetryExample.1 (req 4) 16 alternate (fun _ => by decide +kernel)) 200
  have auth (e : Entry) (hit : accepted retryWork.writes 3 = some e) : written e := by
    have actual : accepted retryWork.writes 3 = some ⟨3,.record demo.owner 4⟩ := by decide +kernel
    exact Or.inr (Option.some.inj (hit.symm.trans actual))
  exact ⟨.ok pending 3 auth, by decide +kernel, by decide +kernel, by decide +kernel,
    by decide +kernel, by decide +kernel, by decide +kernel⟩

end Sumeragi.DriverCoupled
