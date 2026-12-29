import FastpqDeployRequest
import FastpqDeployCredit
import FastpqTransitionAcquire

/-! Join the deploy allocation path to the credit accounting model.
A successful pool exchange linearizes at the actual winning observation.
The earlier load, the returned state and the retained snapshot can all
differ. A fully prepaid attempt bypasses the pool exchange altogether.

The default refund route starts closed and has no attempt control charge.
Only an active attempt uses TransitionRefund.Valid with a positive control.
TODO: derive the observation order and lifetime of these owners from
the linked executable. The state describes one selected route at a
linearization point. The machine loads may observe different instants. -/

-- Rust: crates/iroha_allocation/src/lib.rs::pub fn new(limit_bytes: usize)
-- Rust: crates/iroha_allocation/src/lib.rs::fn reserve_bytes(
namespace Fastpq.Security.DeployBalance

open DeployReserve
open DeployRequest (Calls Event run)
open TransitionAcquire (Demand Attempt Reply grant request)
open TransitionRefund (State Valid closed)
set_option maxHeartbeats 800000
set_option maxRecDepth 4096

def sample (a : Sample) : Attempt := ⟨a.current,a.spurious⟩

def stop : Reply → Stop
  | .capacity old visible => .short old visible
  | .granted old value => .won old value

/-- The machine addition wraps. A successful capacity check excludes
wraparound, even on a zero-byte update after a limit reduction. -/
theorem attemptLoop (d : Demand) (seen : UInt64) (history : List Sample) :
    attempt d.limit.toNat d.retained (TransitionAcquire.needed d) seen history =
      (TransitionAcquire.loop d seen (history.map sample)).map stop := by
  induction history generalizing seen with
  | nil =>
    by_cases fits : TransitionAcquire.needed d ≤ d.limit.toNat - seen.toNat
    · simp [attempt,TransitionAcquire.loop,TransitionAcquire.room,fits,Nat.not_lt.mpr fits]
    · simp [attempt,TransitionAcquire.loop,TransitionAcquire.room,fits,Nat.lt_of_not_ge fits,stop]
  | cons a more ih =>
    by_cases fits : TransitionAcquire.needed d ≤ d.limit.toNat - seen.toNat
    · have small : seen.toNat + TransitionAcquire.needed d < 2^64 := by
        have upper := d.limit.toNat_lt
        have bound := seen.toNat_lt
        omega
      by_cases won : a.current = seen ∧ a.spurious = false
      · simp [attempt,TransitionAcquire.loop,TransitionAcquire.room,fits,Nat.not_lt.mpr fits,
          sample,won,stop,Nat.mod_eq_of_lt small]
      · simp [attempt,TransitionAcquire.loop,TransitionAcquire.room,fits,Nat.not_lt.mpr fits,
          sample,won,ih]
    · simp [attempt,TransitionAcquire.loop,TransitionAcquire.room,fits,Nat.lt_of_not_ge fits,stop]

def ceiling (x : Inputs) := UInt64.ofNat (x.m (DeployLimit.guard x.m x.budget 8))
def offer (x : Inputs) := if x.scope = 0 then none else some (snapshot x)
def demand (x : Inputs) : Demand :=
  ⟨ceiling x, x.bytes.toNat, DeployReserve.retained x, decide (¬ prepaid x)⟩

theorem requested (x : Inputs) (bound : x.bytes.toNat ≤ limit x) :
    request (ceiling x) x.bytes (offer x) = some (demand x) := by
  have ok : ¬ x.bytes > ceiling x := fun h => (Nat.not_lt.mpr bound) (UInt64.lt_iff_toNat_lt.mp h)
  unfold request
  simp only [ok,↓reduceIte]
  by_cases unscoped : x.scope = 0
  · simp [demand,offer,prepaid,DeployReserve.retained,unscoped]
  · by_cases enough : x.bytes.toNat ≤ (snapshot x).toNat
    · simp [demand,offer,prepaid,DeployReserve.retained,unscoped,enough,Nat.min_eq_right enough,
        Nat.min_eq_left enough]
    · have lt := Nat.lt_of_not_ge enough
      simp [demand,offer,prepaid,DeployReserve.retained,unscoped,enough,Nat.min_eq_left (Nat.le_of_lt lt),
        Nat.min_eq_right (Nat.le_of_lt lt),Nat.ne_of_lt lt]

def competition (x : Inputs) :=
  TransitionAcquire.loop (demand x) x.initial (x.history.map sample)

theorem raceLoop (x : Inputs) : race x = (competition x).map stop :=
  attemptLoop (demand x) x.initial x.history

theorem won (x : Inputs) (old value : Nat) :
    race x = some (.won old value) ↔ competition x = some (.granted old value) := by
  rw [raceLoop]
  cases competition x with
  | none => simp
  | some a => cases a <;> simp [stop]

theorem refused (x : Inputs) (old visible : Nat) :
    race x = some (.short old visible) ↔ competition x = some (.capacity old visible) := by
  rw [raceLoop]
  cases competition x with
  | none => simp
  | some a => cases a <;> simp [stop]

/-- Align a supplied state with the successful exchange. Failed
exchanges impose no equality with the original counter read. -/
def Aligned (x : Inputs) (s : State) : Prop :=
  ¬ prepaid x → ∀ old value, race x = some (.won old value) → s.reserved = old

def installed (x : Inputs) (s : State) := s.reserved + needed x
def next (x : Inputs) (s : State) :=
  TransitionAcquire.acquire s (demand x) (installed x s)

def events (x : Inputs) (s : State) : List Event :=
  if prepaid x then
    [.spend (route x + 16) (DeployReserve.retained x), .clone (route x) x.strong.toNat,
      .store .grant, .unlock (root x + 48)]
  else
    [.observe (root x + 16), .reserve (root x + 72) s.reserved (installed x s)] ++
    DeployRequest.debits x ++
    [.peak (root x + 80) (installed x s), .clone (route x) x.strong.toNat,
      .store .grant, .dropToken (DeployContext.read64 x.token 0) (DeployContext.read64 x.token 24),
      .unlock (root x + 48)]

theorem success (x : Inputs) (c : Calls) (s : State)
    (done : (run x c).exit = .returned .grant) (atWin : Aligned x s) :
    request (ceiling x) x.bytes (offer x) = some (demand x) ∧
    grant (demand x) x.initial (x.history.map sample) s (installed x s) ∧
    (run x c).events = events x s := by
  obtain ⟨⟨enter,clean⟩,⟨normal,leave⟩,bound,count,way⟩ := (DeployRequest.success x c).mp done
  have clear : DeployLimit.guard x.m x.budget 0 = 0 :=
    (DeployLimit.fields x.m x.budget).1.mpr clean
  refine ⟨requested x bound,?_⟩
  rcases way with fast | ⟨slow,observed,dropped,old,value,win⟩
  · have covered := ((balance x).2.mp fast).2
    constructor
    · simp [grant,demand,fast,installed,covered]
    · simp [events,run,enter,clear,Nat.not_lt.mpr bound,fast,DeployRequest.prepend,
        DeployRequest.clone,Nat.not_lt.mpr count,DeployRequest.direct,
        DeployRequest.finish,normal,leave]
  · have prior := atWin slow old value win
    have update : installed x s = value := by
      rw [installed,prior,((peakBound x old value win).1).symm]
    constructor
    · have use : (demand x).usePool = true := by simp [demand,slow]
      rw [grant,use,update,prior]
      exact (won x old value).mp win
    · simp [events,run,enter,clear,Nat.not_lt.mpr bound,slow,DeployRequest.slow,
        observed,win,DeployRequest.prepend,DeployRequest.clone,Nat.not_lt.mpr count,
        dropped,DeployRequest.finish,normal,leave,prior,update,List.append_assoc]

/-- On the pool route the winning old value is determined by an actual
retry prefix. The suffix is unconsumed. No extra CAS is invented for a
fully prepaid reservation. -/
theorem location (x : Inputs) (c : Calls) (done : (run x c).exit = .returned .grant) :
    (prepaid x ∧ ∀ s, Aligned x s) ∨
    (¬ prepaid x ∧ ∃ pre a post, x.history.map sample = pre ++ a :: post ∧
      TransitionAcquire.Retries (demand x) x.initial pre a.current ∧
      TransitionAcquire.room (demand x) a.current ∧ a.spurious = false ∧
      race x = some (.won a.current.toNat (a.current.toNat + needed x)) ∧
      ∀ s, Aligned x s ↔ s.reserved = a.current.toNat) := by
  have enough := ((DeployRequest.success x c).mp done).2.2.2.2
  rcases enough with fast | ⟨slow,_,_,old,value,win⟩
  · exact .inl ⟨fast,fun _ no => (no fast).elim⟩
  · obtain ⟨pre,a,post,hist,retries,room,hit,rfl,rfl⟩ :=
      TransitionAcquire.success.mp ((won x old value).mp win)
    refine .inr ⟨slow,pre,a,post,hist,retries,room,hit,win,?_⟩
    intro s
    constructor
    · intro align
      exact align slow _ _ win
    · intro eq _ old new other
      rw [win] at other
      cases other
      exact eq

/-- Likewise a refused call reports the last observation before a
failed room check, excluding any retained portion. -/
theorem capacity (x : Inputs) (c : Calls) (visible : Nat)
    (done : (run x c).exit = .returned (.capacity visible)) :
    ∃ pre post last, x.history.map sample = pre ++ post ∧
      TransitionAcquire.Retries (demand x) x.initial pre last ∧
      ¬ TransitionAcquire.room (demand x) last ∧
      visible = last.toNat - DeployReserve.retained x ∧
      (run x c).events =
        [.observe (root x + 16),.store (.capacity visible),.unlock (root x + 48)] := by
  obtain ⟨_,_,_,_,_,old,shortage⟩ := (DeployRequest.capacity x c visible).mp done
  obtain ⟨pre,post,last,hist,retries,lack,rfl,amount⟩ :=
    TransitionAcquire.refusal.mp ((refused x old visible).mp shortage)
  obtain ⟨_,_,_,trace⟩ := DeployRequest.capacityFields x c visible done
  exact ⟨pre,post,last,hist,retries,lack,amount,trace⟩

/-- Default routes have a closed credit word from construction and no
positive attempt-control charge. Pending pool returns are counted until
their release. -/
def DefaultBalance (s : State) :=
  s.word = closed ∧ s.reserved ≤ closed ∧ s.reserved = s.other + s.live + s.pending

theorem unscoped (x : Inputs) (c : Calls) (s : State)
    (done : (run x c).exit = .returned .grant) (atWin : Aligned x s)
    (ordinary : x.scope = 0) (before : DefaultBalance s) :
    DefaultBalance (next x s) ∧
    next x s = {s with live := s.live + x.bytes.toNat, reserved := s.reserved + x.bytes.toNat} ∧
    ((next x s).reserved ≤ limit x ∨ (x.bytes.toNat = 0 ∧ (next x s).reserved = s.reserved)) ∧
    (run x c).events =
      [.observe (root x + 16),
       .reserve (root x + 72) s.reserved (s.reserved + x.bytes.toNat),
       .peak (root x + 80) (s.reserved + x.bytes.toNat),
       .clone (x.m x.budget) x.strong.toNat, .store .grant,
       .dropToken (DeployContext.read64 x.token 0) (DeployContext.read64 x.token 24),
       .unlock (root x + 48)] := by
  obtain ⟨_,step,trace⟩ := success x c s done atWin
  have zero : DeployReserve.retained x = 0 := by simp [DeployReserve.retained,ordinary]
  have all : needed x = x.bytes.toNat := by simp [needed,zero]
  have slow : ¬ prepaid x := by simp [prepaid,ordinary]
  have use : (demand x).usePool = true := by simp [demand,slow]
  simp only [grant,use,↓reduceIte] at step
  obtain ⟨_,size,policy⟩ := TransitionAcquire.installed step
  change installed x s ≤ limit x ∨ (needed x = 0 ∧ installed x s = s.reserved) at policy
  have state : next x s =
      {s with live := s.live + x.bytes.toNat, reserved := s.reserved + x.bytes.toNat} := by
    simp [next,TransitionAcquire.acquire,TransitionAcquire.finish,TransitionAcquire.needed,
      demand,zero,installed,all]
  refine ⟨?_,state,?_,?_⟩
  · rw [state]
    rw [installed,all] at size
    simp only [DefaultBalance,closed] at before ⊢
    omega
  · rw [state]
    simpa only [installed,all] using policy
  · simpa [events,slow,DeployRequest.debits,zero,installed,all,route,ordinary] using trace

/-- In an active attempt a reservation acquires the full requested
amount. The pool grows only by the shortfall, and the amount debited
comes from the observed retained word, even if newer credits exist. -/
theorem activeAttempt (x : Inputs) (c : Calls) (s : State) (control : Nat)
    (done : (run x c).exit = .returned .grant) (atWin : Aligned x s)
    (frame : x.scope ≠ 0) (valid : Valid control s) (active : s.word ≠ closed)
    (loaded : (snapshot x).toNat ≤ s.word) :
    Valid control (next x s) ∧ (next x s).word ≠ closed ∧
    (next x s).live = s.live + x.bytes.toNat ∧
    (next x s).word + min (snapshot x).toNat x.bytes.toNat = s.word ∧
    (next x s).reserved = s.reserved + needed x ∧
    ((next x s).reserved ≤ limit x ∨
      ((next x s).reserved = s.reserved ∧ DeployReserve.retained x = x.bytes.toNat)) ∧
    (run x c).events = events x s := by
  obtain ⟨req,step,trace⟩ := success x c s done atWin
  simp only [offer,frame,↓reduceIte] at req
  obtain ⟨after,open_,live,word,change,cap⟩ :=
    TransitionAcquire.reservation req step valid active loaded
  exact ⟨after,open_,live,word,change,cap,trace⟩

/-- A refund of older charges to this route before the retained debit
commutes with accounting for the new reservation. When the request
needs pool credit, that exchange has already succeeded. -/
theorem interleaved (x : Inputs) (c : Calls) (s : State) (control amount : Nat)
    (done : (run x c).exit = .returned .grant) (atWin : Aligned x s)
    (frame : x.scope ≠ 0) (valid : Valid control s) (active : s.word ≠ closed)
    (loaded : (snapshot x).toNat ≤ s.word) (old : amount ≤ s.live) :
    let funded := {s with reserved := installed x s, live := s.live + needed x}
    let final := TransitionAcquire.finish (TransitionRefund.refund funded amount) (demand x)
    final = TransitionRefund.refund (next x s) amount ∧
    Valid control final ∧
    final.word = s.word - min (snapshot x).toNat x.bytes.toNat + amount := by
  obtain ⟨req,step,_⟩ := success x c s done atWin
  simp only [offer,frame,↓reduceIte] at req
  obtain ⟨eq,validAfter⟩ := TransitionAcquire.between req step valid active loaded old
  obtain ⟨_,stillOpen,_,debit,_⟩ := activeAttempt x c s control done atWin frame valid active loaded
  have word : (TransitionRefund.refund (next x s) amount).word =
      s.word - min (snapshot x).toNat x.bytes.toNat + amount := by
    by_cases zero : amount = 0
    · simp [TransitionRefund.refund,zero]
      omega
    · simp [TransitionRefund.refund,zero,stillOpen]
      omega
  exact ⟨eq, Eq.mpr (congrArg (Valid control) eq) validAfter,
    (congrArg State.word eq).trans word⟩

def Accounting (x : Inputs) (control : Nat) (s : State) : Prop :=
  if x.scope = 0 then DefaultBalance s else Valid control s ∧ s.word ≠ closed

/-- The selected route carries the full live charge. The increase in
the reserved counter and the reduction in credits add to that charge. -/
def Conserved (x : Inputs) (c : Calls) (control : Nat) (s : State) (total : Nat) : Prop :=
  let t := next x s
  Accounting x control t ∧ t.live = s.live + total ∧
    t.word + DeployReserve.retained x = s.word ∧
    t.reserved + DeployReserve.retained x = s.reserved + total ∧
    (t.reserved ≤ limit x ∨ (t.reserved = s.reserved ∧ DeployReserve.retained x = total)) ∧
    (run x c).events = events x s

theorem conserved (x : Inputs) (c : Calls) (control : Nat) (s : State)
    (done : (run x c).exit = .returned .grant) (atWin : Aligned x s)
    (valid : Accounting x control s) (loaded : x.scope ≠ 0 → (snapshot x).toNat ≤ s.word) :
    Conserved x c control s x.bytes.toNat := by
  have total : (next x s).reserved + DeployReserve.retained x = s.reserved + x.bytes.toNat := by
    change (s.reserved + needed x) + DeployReserve.retained x = _
    rw [Nat.add_assoc,(balance x).1]
  by_cases ordinary : x.scope = 0
  · simp only [Accounting,ordinary,↓reduceIte] at valid
    obtain ⟨good,state,policy,_⟩ := unscoped x c s done atWin ordinary valid
    have zero : DeployReserve.retained x = 0 := by simp [DeployReserve.retained,ordinary]
    refine ⟨by simpa [Accounting,ordinary] using good,?_,?_,total,?_,(success x c s done atWin).2.2⟩
    · rw [state]
    · rw [zero,Nat.add_zero,state]
    · rcases policy with fits | ⟨none,unchanged⟩
      · exact Or.inl fits
      · exact Or.inr ⟨unchanged,zero.trans none.symm⟩
  · simp only [Accounting,ordinary,↓reduceIte] at valid
    obtain ⟨good,active,live,debit,_,policy,trace⟩ :=
      activeAttempt x c s control done atWin ordinary valid.1 valid.2 (loaded ordinary)
    refine ⟨by simpa [Accounting,ordinary] using And.intro good active,
      live,?_,total,policy,trace⟩
    simpa [DeployReserve.retained,ordinary,Nat.min_comm] using debit

/-- At the successful recovery cursor store, the same selected source
supplies both the expected statement comparison and the allocation
request. The total here is the full sum of the materialization and
verification quotes, before the materializer splits off its child. -/
theorem cursor {c env o r s slot}
    (trace : DeployDurable.Normal (DeployCredit.install c env) o r s slot)
    (valid : DeployBinding.Addressable (DeployCredit.install c env) o)
    (store : DeployRecover.decision o = 198) (chain : DeployCredit.Chain c env)
    (live : ∀ e, DeployBinding.selected (DeployCredit.install c env) o = some e →
      DeployCredit.owner c env e.pool < 2^64) :
    ∃ e, DeployCredit.Receipt c env o e ∧
      let total := DeployDemand.total (DeployBinding.work (DeployCredit.install c env) e)
      let x := DeployCredit.allocation c env e.pool total
      x.bytes.toNat = total ∧
      ∀ control state, Aligned x state → Accounting x control state →
        (x.scope ≠ 0 → (snapshot x).toNat ≤ state.word) →
        Conserved x env.locking control state total := by
  obtain ⟨e,receipt⟩ := DeployCredit.collected trace valid store chain live
  obtain ⟨f,bound,details⟩ := DeployDurable.funded trace valid store
  have same := Option.some.inj (receipt.bound.entry.symm.trans bound.entry)
  subst f
  let total := DeployDemand.total (DeployBinding.work (DeployCredit.install c env) e)
  let x := DeployCredit.allocation c env e.pool total
  have fits : total ≤ DeployPrepare.maxWord := details.1
  have exactWidth : x.bytes.toNat = total :=
    Nat.mod_eq_of_lt (show total < 2^64 from Nat.lt_succ_of_le fits)
  refine ⟨e,receipt,exactWidth,?_⟩
  intro control state atWin account loaded
  exact (congrArg (Conserved x env.locking control state) exactWidth).mp
    (conserved x env.locking control state receipt.grant atWin account loaded)

#print axioms attemptLoop
#print axioms requested
#print axioms raceLoop
#print axioms won
#print axioms refused
#print axioms success
#print axioms location
#print axioms capacity
#print axioms unscoped
#print axioms activeAttempt
#print axioms interleaved
#print axioms conserved
#print axioms cursor
end Fastpq.Security.DeployBalance
