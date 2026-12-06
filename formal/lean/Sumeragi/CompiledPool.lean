import Sumeragi.VoteOrigin
import Sumeragi.CompiledPoolProgram

/-! Custody and formation at a fixed receiver. A prefix stops at the first
certificate, before its consumption can change the receiver's round. -/
namespace Sumeragi.CompiledPool

open VotePool CompiledPoolProgram

theorem sameValue_eq (a b : Vote) : poolSameValue a b = (a.fields.value == b.fields.value) := by
  apply Bool.eq_iff_iff.mpr
  simp only [poolSameValue, beq_iff_eq, Prod.mk.injEq]
  cases a.fields.value
  cases b.fields.value
  simp

theorem get_eq (p : Pool) (k : Kind) (w : UInt64) (i : Nat) : poolGet p k w i = p k w i := rfl

theorem put_eq (n : Nat) (p : Pool) (x : Vote) : poolPut n p x = VotePool.put n p x := rfl

theorem matching_eq (n : Nat) (p : Pool) (x : Vote) :
    poolMatching n p x = VotePool.matching n p x := by
  apply List.filter_congr
  intro v _
  exact sameValue_eq v x

/-- Raw Pools::insert can replace an occupied cell. An authenticated replacement
preserves the slot's signer, kind and view invariant. -/
theorem putCustody {n p valid x} (prior : Custody n p valid) (accepted : valid x) :
    Custody n (poolPut n p x) valid := VotePool.putCustody prior accepted

/-- Rust counts distinct *stored signer identities*. On a coherent pool those
identities equal the slot indices counted by VotePool.signersInView. -/
theorem signersInView_eq {n p valid} (custody : Custody n p valid) (w : UInt64) (mine : Option Nat) :
    poolSignersInView n p w mine = VotePool.signersInView n p w mine := by
  have occurs (k : Kind) (i : Nat) :
      ((List.range n).filterMap (p k w)).any (fun v => v.signer == i) = (p k w i).isSome := by
    apply Bool.eq_iff_iff.mpr
    rw [List.any_eq_true, Option.isSome_iff_exists]
    constructor
    · rintro ⟨v, mem, hi⟩
      obtain ⟨j, _, atSlot⟩ := List.mem_filterMap.mp mem
      obtain ⟨_, _, signer, _, _⟩ := custody _ _ _ _ atSlot
      have eq : i = j := (beq_iff_eq.mp hi).symm.trans signer
      exact ⟨v, eq ▸ atSlot⟩
    · rintro ⟨v, slot⟩
      obtain ⟨_, _, signer, bound, _⟩ := custody _ _ _ _ slot
      exact ⟨v, List.mem_filterMap.mpr ⟨i, List.mem_range.mpr bound, slot⟩, beq_iff_eq.mpr signer⟩
  unfold poolSignersInView VotePool.signersInView
  apply List.countP_congr
  intro i _
  simp only [occurs]

end Sumeragi.CompiledPool

namespace Sumeragi.CompiledPool

open VotePool

/-- The compiled appends include the complete epoch and both commitments in the
    vote preimage. The external integer conversion is unsigned big endian. -/
theorem voteBytes_eq (fields : VotePreimage.Fields) :
    CompiledPoolProgram.voteBytes fields = VotePreimage.encode fields := by
  have tag : ([115,117,109,101,114,97,103,105,47,115,105,103] : List UInt8) =
      VotePreimage.signTag.toUTF8.data.toList := by decide +kernel
  have kind : CompiledPoolProgram.compiledKindByte fields.kind = VotePreimage.kindByte fields.kind := by
    cases fields.kind <;> rfl
  unfold CompiledPoolProgram.voteBytes
  rw [tag, kind]
  simp only [List.append_assoc] <;> rfl

theorem verifyBytes (backend : VoteAuthentication.Backend) (key : Nat)
    (fields : VotePreimage.Fields) (sig : Nat) :
    VoteAuthentication.verify backend key (VoteAuthentication.project fields) sig =
      backend key (CompiledPoolProgram.voteBytes fields) sig := by
  rw [voteBytes_eq, VoteAuthentication.verify_project]

/-- Both the committee lookup and the arguments passed to the external verifier
    agree for every packet, including wrong domains and absent indices. -/
theorem verifyVote_eq (c : ReceiveVote.Config) (x : Vote) :
    CompiledPoolProgram.verifyVote c x = ReceiveVote.verifyVote c x := by
  apply Bool.eq_iff_iff.mpr
  rw [ReceiveVote.verify_iff]
  by_cases ok : x.fields.instanceId = c.instanceId ∧ x.fields.epoch = c.epoch
  · cases h : c.committee[x.signer]? <;>
      simp [CompiledPoolProgram.verifyVote, ReceiveVote.Valid, ok, h]
    rw [← ok.1, ← ok.2]
  · simp [CompiledPoolProgram.verifyVote, ok, ReceiveVote.Valid]
    exact fun hi he => False.elim (ok ⟨hi,he⟩)

/-- The successful bitmap loop characterizes the signers retained so far, for
    arbitrary already-set indices and every possible ordered input. -/
theorem bitmapRows_iff (n : Nat) (first : Vote) (seen : List Nat) (vs : List Vote) :
    CompiledPoolProgram.bitmapRows n first seen vs = true ↔
      (vs.map Vote.signer).Nodup ∧ ∀ v ∈ vs,
        v.fields = first.fields ∧ v.signer < n ∧ v.signer ∉ seen := by
  induction vs generalizing seen with
  | nil => simp [CompiledPoolProgram.bitmapRows]
  | cons v vs ih =>
    change (if v.fields = first.fields ∧ v.signer ∉ seen ∧ v.signer < n then
      CompiledPoolProgram.bitmapRows n first (v.signer :: seen) vs else false) = true ↔ _
    simp only [List.map_cons, List.nodup_cons, List.forall_mem_cons]
    constructor
    · intro obtained
      split at obtained
      · rename_i check
        obtain ⟨nd, rest⟩ := (ih _).mp obtained
        refine ⟨⟨?_, nd⟩, ⟨check.1, check.2.2, check.2.1⟩, ?_⟩
        · rintro member
          obtain ⟨w, inRest, same⟩ := List.mem_map.mp member
          exact (rest w inRest).2.2 (List.mem_cons.mpr (.inl same))
        · intro w mem
          obtain ⟨fields,bound,away⟩ := rest w mem
          exact ⟨fields, bound, fun h => away (List.mem_cons_of_mem _ h)⟩
      · contradiction
    · rintro ⟨⟨unique, nd⟩, ⟨fields, bound, away⟩, rest⟩
      rw [if_pos ⟨fields, away, bound⟩]
      apply (ih _).mpr
      refine ⟨nd, ?_⟩
      intro w mem
      obtain ⟨wf, wb, wa⟩ := rest w mem
      refine ⟨wf, wb, ?_⟩
      intro forbidden
      rcases List.mem_cons.mp forbidden with eq | old
      · exact unique (List.mem_map.mpr ⟨w,mem,eq⟩)
      · exact wa old

/-- On normal return, including rejection, the compiled formation selects the
    same fields, signer indices in ascending order and aggregate as formQC. -/
theorem formQC_eq (n : Nat) (agg : Aggregate) (vs : List Vote) :
    CompiledPoolProgram.formQC n agg vs = VotePool.formQC n agg vs := by
  cases vs with
  | nil => rfl
  | cons first rest =>
    let votes := first :: rest
    have perm : (sorted votes).Perm votes := by
      unfold sorted
      split
      · exact List.Perm.refl _
      · exact List.mergeSort_perm _ _
    have check : CompiledPoolProgram.bitmapRows n first [] (sorted votes) = true ↔
        (votes.map Vote.signer).Nodup ∧ ∀ v ∈ votes, v.fields = first.fields ∧ v.signer < n := by
      simp only [bitmapRows_iff, List.not_mem_nil, not_false_eq_true, and_true,
        (perm.map Vote.signer).nodup_iff, perm.mem_iff]
    let certificate : Option QC := do
      let sig ← agg ((sorted votes).map Vote.sig)
      return ⟨first.fields, (sorted votes).map Vote.signer, sig⟩
    change (if votes.length < quorum n ∨ votes.length > quorum n then none
      else if CompiledPoolProgram.bitmapRows n first [] (sorted votes) then certificate else none) =
      if Fits n votes first.fields then certificate else none
    by_cases fit : Fits n votes first.fields
    · have check' := check.mpr fit.2
      have len := fit.1
      rw [if_pos fit]
      have enough : ¬ (votes.length < quorum n ∨ votes.length > quorum n) := by omega
      simp only [if_neg enough, check', if_true]
    · by_cases len : votes.length = quorum n
      · have failed : CompiledPoolProgram.bitmapRows n first [] (sorted votes) = false := by
          cases out : CompiledPoolProgram.bitmapRows n first [] (sorted votes) with
          | false => rfl
          | true => exact (fit ⟨len,check.mp out⟩).elim
        have exactSize : ¬ (votes.length < quorum n ∨ votes.length > quorum n) := by omega
        simp only [if_neg exactSize, failed, if_neg fit] <;> rfl
      · have out : votes.length < quorum n ∨ votes.length > quorum n := by omega
        simp only [if_pos out, if_neg fit]

end Sumeragi.CompiledPool

namespace Sumeragi.CompiledPool
open VotePool ReceivedQuorum

/-- Process all earlier deliveries in order. An earlier certificate ends this
fixed-round projection, so its post-consumption pool cannot be reused. -/
def priorPool (one : Pool → Vote → Pool × Option QC) (p : Pool) : List Vote → Option Pool
  | [] => some p
  | x :: xs =>
    let (next, qc) := one p x
    if qc.isSome then none else priorPool one next xs

private theorem runLast (r : Receiver) (agg : Aggregate) (raise : Raise) (peer : Vote → Nat)
    (before : List Vote) (x : Vote) (k : Nat) (p : Pool) (qc : QC)
    (formed : run r agg raise peer k p (before ++ [x]) = some (k + before.length + 1, qc)) :
    ∃ last, priorPool (fun pool v => step r agg raise pool (peer v) v) p before = some last ∧
      (step r agg raise last (peer x) x).2 = some qc := by
  induction before generalizing k p with
  | nil =>
    refine ⟨p, rfl, ?_⟩
    cases call : step r agg raise p (peer x) x with
    | mk after out =>
      cases out <;> simp_all [run]
  | cons v vs ih =>
    cases call : step r agg raise p (peer v) v with
    | mk after out =>
      cases out with
      | none =>
        obtain ⟨last, prior, cert⟩ := ih (k + 1) after (by
          simpa [List.cons_append, run, call, Nat.add_assoc, Nat.add_comm, Nat.add_left_comm] using formed)
        exact ⟨last, by simpa [priorPool, call] using prior, cert⟩
      | some early =>
        simp [run, call] at formed

private theorem priorHeld {r : Receiver} {agg : Aggregate} {raise : Raise}
    (reentry : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length (raise p s).1 r.authentic)
    (peer : Vote → Nat) (before : List Vote) (p last : Pool)
    (held : Custody r.config.committee.length p r.authentic)
    (processed : priorPool (fun pool v => step r agg raise pool (peer v) v) p before = some last) :
    Custody r.config.committee.length last r.authentic := by
  induction before generalizing p with
  | nil => cases processed; exact held
  | cons v vs ih =>
    cases call : step r agg raise p (peer v) v with
    | mk after out =>
      cases out with
      | some qc => simp [priorPool,call] at processed
      | none =>
        have custody := stepCustody (agg := agg) (peer := peer v) (x := v) held reentry
        exact ih after (by simpa [call] using custody) (by simpa [priorPool,call] using processed)

/-- `priorHeld` for a second custody predicate held by every earlier vote. -/
private theorem priorSeen {r : Receiver} {agg : Aggregate} {raise : Raise} {seen : Vote → Prop}
    (reentry : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length (raise p s).1 r.authentic)
    (seenReentry : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length p seen → Custody r.config.committee.length (raise p s).1 seen)
    (peer : Vote → Nat) (before : List Vote) (p last : Pool)
    (held : Custody r.config.committee.length p r.authentic)
    (seenHeld : Custody r.config.committee.length p seen) (arrivals : ∀ v ∈ before, seen v)
    (processed : priorPool (fun pool v => step r agg raise pool (peer v) v) p before = some last) :
    Custody r.config.committee.length last seen := by
  induction before generalizing p with
  | nil => cases processed; exact seenHeld
  | cons v vs ih =>
    have both := VoteOrigin.stepSeen (agg := agg) (peer := peer v) (x := v) held seenHeld
      (arrivals v (by simp)) reentry seenReentry
    cases call : step r agg raise p (peer v) v with
    | mk after out =>
      rw [call] at both
      cases out with
      | some qc => simp [priorPool,call] at processed
      | none =>
        exact ih after (VoteOrigin.custodyLeft both) (VoteOrigin.custodyRight both)
          (fun y m => arrivals y (by simp [m])) (by simpa [priorPool,call] using processed)

private theorem freshLast (r : Receiver) (agg : Aggregate) (raise : Raise) (peer : Vote → Nat)
    (before : List Vote) (x : Vote) (fit : Fits r.config.committee.length (before ++ [x]) x.fields)
    (valid : ∀ v ∈ before ++ [x], ReceiveVote.Valid r.config v)
    (current : r.halted = false ∧ r.tip < x.fields.height ∧ x.fields.height = r.core.height ∧
      r.awaiting = false ∧ ReceiveVote.near r.core.view x.fields.view = true)
    (stage : 2 ≤ r.stage ∨ r.core.myIndex = some (r.core.proxy r.core.view))
    (active : blocked r.site.high x = false) (available : CanAggregate agg (before ++ [x])) :
    ∃ p qc, priorPool (fun pool v => step r agg raise pool (peer v) v) empty before = some p ∧
      (step r agg raise p (peer x) x).2 = some qc ∧ qc.fields = x.fields := by
  cases e : before ++ [x] with
  | nil => simp at e
  | cons y ys =>
    have same := (fit.2.2 y (by simp [e])).1
    obtain ⟨qc, formed, fields⟩ := receivedFreshQuorum r agg raise peer y ys
      (by simpa only [← e, same] using fit) (by simpa only [← e] using valid)
      (by simpa only [same] using current) stage (by simpa only [blocked, same] using active)
      (by simpa only [← e] using available)
    have count := fit.1
    simp only [List.length_append, List.length_singleton] at count
    obtain ⟨p, prior, last⟩ := runLast r agg raise peer before x 0 empty qc
      (by simpa only [Nat.zero_add, count, e] using formed)
    exact ⟨p,qc,prior,last,fields.trans same⟩

/-- Interpret the actual drained prefix. A non-vote or an earlier returned QC
ends the projection. The peer used on each step is the serviced entry's peer. -/
def entryPool (one : Pool → Nat → Vote → Pool × Option QC) (p : Pool) :
    List (VoteIngress.Entry Vote) → Option Pool
  | [] => some p
  | e :: es =>
    match e.payload with
    | .vote v =>
      let (next, out) := one p e.peer v
      if out.isSome then none else entryPool one next es
    | _ => none

private theorem entryPool_votes (one : Pool → Nat → Vote → Pool × Option QC) (peer : Vote → Nat)
    (p : Pool) (xs : List Vote) :
    entryPool one p (xs.map (IngressQuorum.envelope peer)) = priorPool (fun p v => one p (peer v) v) p xs := by
  induction xs generalizing p with
  | nil => rfl
  | cons v vs ih =>
    cases h : one p (peer v) v with
    | mk next cert =>
      cases cert <;> simp [entryPool, IngressQuorum.envelope, VoteIngress.Envelope, priorPool, h, ih]

/-- The compiled intake calls pool_insert exactly on the model's accepted vote. -/
theorem admits_iff (c : ReceiveVote.Config) (s : ReceiveVote.Core) (x : Vote) :
    CompiledPoolProgram.admits (CompiledPoolProgram.verifyVote c) s c.committee.length x = true ↔
      (ReceiveVote.onVote c s x).decision = .pool x := by
  rw [ReceiveVote.pooled_iff]
  have near : ReceiveVote.near s.view x.fields.view =
      (decide (x.fields.view.toNat ≤ min (2^64-1) (s.view.toNat+1)) &&
       decide (s.view.toNat ≤ min (2^64-1) (x.fields.view.toNat+1))) := rfl
  cases row : s.votes x.fields.kind x.fields.view x.signer <;>
    simp [CompiledPoolProgram.admits, get_eq, verifyVote_eq, ReceiveVote.verify_iff,
      ReceiveVote.held, near, row, and_assoc, and_left_comm, and_comm]

/-- Wrong heights and views outside the saturating one-view window cannot
reach insertion. Adjacent views are eligible on the same height. -/
theorem outside (c : ReceiveVote.Config) (s : ReceiveVote.Core) (x : Vote)
    (bad : x.fields.height ≠ s.height ∨ ReceiveVote.near s.view x.fields.view = false) :
    CompiledPoolProgram.admits (CompiledPoolProgram.verifyVote c) s c.committee.length x = false := by
  cases h : CompiledPoolProgram.admits (CompiledPoolProgram.verifyVote c) s c.committee.length x with
  | false => rfl
  | true =>
    obtain ⟨_,height,window,_⟩ := (ReceiveVote.pooled_iff ..).mp ((admits_iff ..).mp h)
    rcases bad with b | b <;> simp_all

theorem tryForm_eq (n : Nat) (p : Pool) (high : Option UInt64) (agg : Aggregate) (x : Vote) :
    CompiledPoolProgram.tryForm (fun n => CompiledPoolProgram.formQC n agg) n p high x =
      VotePool.tryForm n p high agg x := by
  cases k : x.fields.kind <;>
    simp [CompiledPoolProgram.tryForm, VotePool.tryForm, blocked, k, matching_eq, formQC_eq]

/-- A successful outer attempt on an authenticated pool chooses exactly q
distinct in-range indices, in signer order, and passes their signatures to the
aggregate in that same order. This also covers pools larger than a quorum. -/
theorem tryFormExact {n p valid} (held : Custody n p valid) (x : Vote) (high : Option UInt64)
    (agg : Aggregate) (qc : QC)
    (formed : CompiledPoolProgram.tryForm (fun n => CompiledPoolProgram.formQC n agg) n p high x = some qc) :
    Exact n p valid agg x qc := by
  rw [tryForm_eq] at formed
  exact VotePool.tryFormExact held formed

/-- The early occupied-slot return applies even if the incoming signature or
value differs. The preceding raw Pools::insert primitive can replace a slot. -/
theorem occupied {form n raise s} {p : Pool} {x old : Vote}
    (present : p x.fields.kind x.fields.view x.signer = some old) :
    CompiledPoolProgram.insert form n raise s p x = (p,none) := by
  simp [CompiledPoolProgram.insert,get_eq,present]

theorem insert_eq {n p valid} (held : Custody n p valid) (x : Vote)
    (agg : Aggregate) (raise : Raise) (s : Site) :
    CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n agg) n raise s p x =
      VotePool.insert n agg raise s p x := by
  have coherent : Custody n p (fun _ => True) := by
    intro k w i v atSlot
    obtain ⟨phase,view,signer,bound,_⟩ := held k w i v atSlot
    exact ⟨phase,view,signer,bound,trivial⟩
  have count := signersInView_eq (VotePool.putCustody (x := x) coherent trivial) s.view s.mine
  simp only [CompiledPoolProgram.insert, VotePool.insert, get_eq, put_eq, count, tryForm_eq,
    VotePool.contagion, Bool.and_assoc]
  by_cases view : x.fields.view = s.view <;> simp [view]
  split <;> try rfl
  split <;> try rfl
  split <;> simp_all

theorem insertCustody {n p valid} (held : Custody n p valid) (x : Vote) (accepted : valid x)
    (agg : Aggregate) (raise : Raise) (s : Site)
    (reentry : ∀ p s, Custody n p valid → Custody n (raise p s).1 valid) :
    Custody n (CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n agg) n raise s p x).1 valid := by
  rw [insert_eq held x]
  exact VotePool.insertCustody held accepted reentry

/-- The stage update's own writes frame slots. Each enabled local signing
callback must account for its recursive writes, including replacements/resets. -/
theorem raiseCustody {n valid} (prepare commit : Raise) (target : UInt8) (p : Pool) (s : Site)
    (held : Custody n p valid)
    (hp : ∀ p s, Custody n p valid → Custody n (prepare p s).1 valid)
    (hc : ∀ p s, Custody n p valid → Custody n (commit p s).1 valid) :
    Custody n (CompiledPoolProgram.raiseStage prepare commit target p s).1 valid := by
  unfold CompiledPoolProgram.raiseStage
  split
  · exact held
  · dsimp only
    split
    · exact hc _ _ (hp _ _ held)
    · exact hp _ _ held

/-- A receiver without an enabled signing identity returns immediately in
both signing callbacks. Target two is the escalation requested by pool_insert. -/
def quietRaise : Raise := CompiledPoolProgram.raiseStage
  CompiledPoolProgram.observerPrepare CompiledPoolProgram.observerCommit 2

theorem quietReentry {n valid} (p : Pool) (s : Site) (held : Custody n p valid) :
    Custody n (quietRaise p s).1 valid :=
  raiseCustody _ _ _ _ _ held (fun _ _ h => h) (fun _ _ h => h)

/-- Current-height delivery ends at the first outer QC, before dispatch to the
QC consumer. The sender is the forwarding peer and the packet carries the signer. -/
def delivery (r : Receiver) (agg : Aggregate) (raise : Raise) (p : Pool) (peer : Nat) (x : Vote) :
    Pool × Option QC :=
  if VoteIngress.atHeight r.round peer x.fields.instanceId x.fields.height = .current then
    if CompiledPoolProgram.admits (CompiledPoolProgram.verifyVote r.config)
        {r.core with votes := p} r.config.committee.length x then
      CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n agg) r.config.committee.length raise r.site p x
    else (p,none)
  else (p,none)

theorem delivery_eq (r : Receiver) (agg : Aggregate) (raise : Raise) (p : Pool) (peer : Nat) (x : Vote)
    (held : Custody r.config.committee.length p r.authentic) :
    delivery r agg raise p peer x = step r agg raise p peer x := by
  unfold delivery step
  split <;> try rfl
  simp only [ReceiveVote.receive]
  split
  · rename_i yes
    have dec := (admits_iff ..).mp yes
    rw [dec]
    exact insert_eq held x agg raise r.site
  · rename_i no
    cases dec : (ReceiveVote.onVote r.config {r.core with votes := p} x).decision <;> try rfl
    case pool y =>
      obtain ⟨rfl,_⟩ := (ReceiveVote.pooled_iff ..).mp dec
      exact (no ((admits_iff ..).mpr dec)).elim

/-- On an eligible receiver no contagion call is reached. The compiled
output on that delivery is independent of both signing callbacks. -/
theorem stableDelivery (r : Receiver) (agg : Aggregate) (a b : Raise) (p : Pool)
    (j : Nat) (x : Vote) (held : Custody r.config.committee.length p r.authentic)
    (eligible : 2 ≤ r.stage ∨ r.core.myIndex = some (r.core.proxy r.core.view)) :
    delivery r agg a p j x = delivery r agg b p j x := by
  rw [delivery_eq r agg a p j x held, delivery_eq r agg b p j x held]
  simp only [step,VotePool.insert,noContagion (s := r.site) eligible,Bool.false_eq_true,if_false]

/-- Any serviced fixed-receiver prefix returning a pool preserves custody.
Invalid, duplicate, stale and equivocating votes may occur anywhere. An earlier
QC or a non-vote stops this interpreter. -/
theorem prefixCustody (r : Receiver) (agg : Aggregate) (raise : Raise)
    (reentry : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length (raise p s).1 r.authentic)
    (es : List (VoteIngress.Entry Vote)) (p last : Pool)
    (held : Custody r.config.committee.length p r.authentic)
    (processed : entryPool (delivery r agg raise) p es = some last) :
    Custody r.config.committee.length last r.authentic := by
  induction es generalizing p with
  | nil => cases processed; exact held
  | cons e es ih =>
    cases tag : e.payload with
    | status id => simp [entryPool,tag] at processed
    | other id => simp [entryPool,tag] at processed
    | vote v =>
      cases call : delivery r agg raise p e.peer v with
      | mk next out =>
        cases out with
        | some qc => simp [entryPool,tag,call] at processed
        | none =>
          have model := (delivery_eq r agg raise p e.peer v held).symm.trans call
          have kept := stepCustody (agg := agg) (peer := e.peer) (x := v) held reentry
          exact ih next (by simpa [model] using kept) (by simpa [entryPool,tag,call] using processed)

/-- On any successful observed outer call, use the compiled pool produced by
the complete serviced prefix to discharge the model's certificateAt equation. -/
theorem observedCertificate (r : Receiver) (agg : Aggregate) (es : List (VoteIngress.Entry Vote))
    (i peer : Nat) (x : Vote) (p : Pool) (qc : QC)
    (prior : entryPool (delivery r agg quietRaise) empty (es.take i) = some p)
    (serviced : es[i]? = some (VoteIngress.Envelope peer x))
    (observed : (delivery r agg quietRaise p peer x).2 = some qc) :
    Custody r.config.committee.length p r.authentic ∧
      VoteExchange.certificateAt r agg quietRaise p es i = some qc ∧
      qc.fields = x.fields ∧ Exact r.config.committee.length (delivery r agg quietRaise p peer x).1 r.authentic agg x qc := by
  have kept := prefixCustody r agg quietRaise quietReentry _ _ _ (emptyCustody _ _) prior
  have eq := delivery_eq r agg quietRaise p peer x kept
  rw [eq] at observed ⊢
  obtain ⟨_,_,_,_,_,fields,ex⟩ := ReceivedQuorum.formed kept quietReentry observed
  exact ⟨kept,by simpa [VoteExchange.certificateAt,serviced,VoteIngress.Envelope] using observed,fields,ex⟩

private theorem prior_eq {r : Receiver} {agg : Aggregate} {raise : Raise}
    (reentry : ∀ p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length (raise p s).1 r.authentic)
    (one : Pool → Nat → Vote → Pool × Option QC)
    (eqStep : ∀ p j v, Custody r.config.committee.length p r.authentic →
      one p j v = step r agg raise p j v)
    (peer : Vote → Nat) (p : Pool) (held : Custody r.config.committee.length p r.authentic)
    (xs : List Vote) :
    priorPool (fun p v => one p (peer v) v) p xs =
      priorPool (fun p v => step r agg raise p (peer v) v) p xs := by
  induction xs generalizing p with
  | nil => rfl
  | cons v vs ih =>
    have eq := eqStep p (peer v) v held
    cases call : step r agg raise p (peer v) v with
    | mk next out =>
      cases out with
      | some qc => simp [priorPool, eq, call]
      | none =>
        have h := stepCustody (agg := agg) (peer := peer v) (x := v) held reentry
        simpa [priorPool, eq, call] using ih next (by simpa [call] using h)

open VoteAuthentication VoteExchange VoteIngress

/-- The remote service order on which Formation.formed looks up its final vote. -/
def served (ep : Endpoint) (sender : Nat) (x : Vote) :=
  let q := queued ep sender x
  drain ep.every q q.rows.length

/-- A certificate produced on the selected passage. The certificate's input pool
is exactly the result of processing all earlier entries of this drain. -/
def BurstFormation (one : Receiver → Aggregate → Raise → Pool → Nat → Vote → Pool × Option QC)
    (raise : Raise) : Prop :=
  ∀ {c : Committee} (h : History c) (d : VotePoolAgreement.Domain)
    (tx : Dispatch) (link : Link) (nodes : Nat → Endpoint) (dest sender : Nat)
    (x : Vote) (bytes : List UInt8) (turn : Nat) (_path : Passage tx link nodes dest sender x bytes turn)
    (_members : (nodes dest).core.config.committee = c.members) (_installed : domain (nodes dest).core = d)
    (backend : Backend) (log : Log) (_usesBackend : (nodes dest).core.config.verify = verify backend)
    (reached : VoteOrigin.Reached) (_origin : VoteOrigin.HonestOrigin c d backend log reached)
    (_recorded : Recorded h d log) (agg : Aggregate)
    (peer : Vote → Nat) (before : List Vote)
    (_sender : peer x = sender)
    (_entries : (served (nodes dest) sender x).take turn = before.map (IngressQuorum.envelope peer))
    (_fit : Fits (nodes dest).core.config.committee.length (before ++ [x]) x.fields)
    (_valid : ∀ v ∈ before ++ [x], ReceiveVote.Valid (nodes dest).core.config v)
    (_arrivals : ∀ v ∈ before ++ [x], VoteOrigin.Seen reached (nodes dest).core v)
    (_current : (nodes dest).core.halted = false ∧ (nodes dest).core.tip < x.fields.height ∧
      x.fields.height = (nodes dest).core.core.height ∧ (nodes dest).core.awaiting = false ∧
      ReceiveVote.near (nodes dest).core.core.view x.fields.view = true)
    (_stage : 2 ≤ (nodes dest).core.stage ∨
      (nodes dest).core.core.myIndex = some ((nodes dest).core.core.proxy (nodes dest).core.core.view))
    (_active : blocked (nodes dest).core.site.high x = false)
    (_available : CanAggregate agg (before ++ [x])),
    ∃ f : VoteOrigin.Formation h d, f.tx = tx ∧ f.link = link ∧ f.nodes = nodes ∧ f.dest = dest ∧
      f.sender = sender ∧ f.vote = x ∧ f.bytes = bytes ∧ f.turn = turn ∧
      f.backend = backend ∧ f.log = log ∧ f.reached = reached ∧ f.agg = agg ∧ f.raiseStage = raise ∧
      entryPool (one (nodes dest).core agg raise) empty ((served (nodes dest) sender x).take turn) = some f.pool ∧
      (one (nodes dest).core agg raise f.pool sender x).2 = some f.qc ∧ f.qc.fields = x.fields ∧
      Exact c.members.length (one (nodes dest).core agg raise f.pool sender x).1 (nodes dest).core.authentic agg x f.qc

private theorem assemble (one : Receiver → Aggregate → Raise → Pool → Nat → Vote → Pool × Option QC)
    (raise : Raise)
    (eqStep : ∀ (r : Receiver) agg, (2 ≤ r.stage ∨ r.core.myIndex = some (r.core.proxy r.core.view)) →
      ∀ p j v, Custody r.config.committee.length p r.authentic → one r agg raise p j v = step r agg raise p j v)
    (reentry : ∀ (r : Receiver) p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length (raise p s).1 r.authentic)
    (seenReentry : ∀ (r : Receiver) (seen : Vote → Prop) p s, Custody r.config.committee.length p r.authentic →
      Custody r.config.committee.length p seen → Custody r.config.committee.length (raise p s).1 seen) :
    BurstFormation one raise := by
  intro c h d tx link nodes dest sender x bytes turn path members installed backend log uses reached origin recorded
    agg peer before senderEq entries fit valid arrivals current stage active available
  let r := (nodes dest).core
  obtain ⟨p,qc,processed,final,same⟩ := freshLast r agg raise peer before x fit valid current stage active available
  rw [senderEq] at final
  have kept := priorHeld (reentry r) peer before _ _ (emptyCustody _ _) processed
  have iter := prior_eq (reentry r) (one r agg raise) (eqStep r agg stage) peer empty (emptyCustody _ _) before
  have selected : (served (nodes dest) sender x)[turn]? = some (Envelope sender x) := path.serviced
  have cert : certificateAt r agg raise p (served (nodes dest) sender x) turn = some qc := by
    simpa [certificateAt, selected, Envelope] using final
  have heldC : Custody c.members.length p r.authentic := by rw [← members]; exact kept
  have reentryC : ∀ p s, Custody c.members.length p r.authentic → Custody c.members.length (raise p s).1 r.authentic := by
    rw [← members]; exact reentry r
  have seenKept := priorSeen (reentry r) (seenReentry r _) peer before _ _ (emptyCustody _ _)
    (emptyCustody _ _) (fun v m => arrivals v (List.mem_append_left _ m)) processed
  have seenC : Custody c.members.length p (VoteOrigin.Seen reached r) := by rw [← members]; exact seenKept
  have seenReentryC : ∀ p s, Custody c.members.length p r.authentic →
      Custody c.members.length p (VoteOrigin.Seen reached r) →
      Custody c.members.length (raise p s).1 (VoteOrigin.Seen reached r) := by
    rw [← members]; exact seenReentry r _
  let f : VoteOrigin.Formation h d :=
    ⟨tx,link,nodes,dest,sender,x,bytes,turn,path,members,installed,backend,log,uses,reached,origin,recorded,
      p,agg,raise,heldC,reentryC,seenC,seenReentryC,arrivals x (by simp),qc,cert⟩
  refine ⟨f,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,?_,?_,same,?_⟩
  · rw [entries,entryPool_votes]
    exact iter.trans processed
  · rw [eqStep _ _ stage _ _ _ kept]
    exact final
  · have exactQC := (ReceivedQuorum.formed kept (reentry r) final).2.2.2.2.2.2
    rw [eqStep _ _ stage _ _ _ kept, ← members]
    exact exactQC

/-- An exact fresh serviced quorum derives custody, reentry, and the selected
certificate for the local-signing-quiescent projection. -/
theorem formation : BurstFormation delivery quietRaise :=
  assemble delivery quietRaise (fun r agg _ p j v => delivery_eq r agg _ p j v)
    (fun _ p s => quietReentry p s) (fun _ _ p s _ kept => quietReentry p s kept)

/-- The same prefix and QC are observed with arbitrary actual callbacks on
a proxy or stage-two receiver. Formation uses its custody-preserving quiet
representative for the unused reentry field. -/
theorem stableFormation (actual : Raise) :
    BurstFormation (fun r agg _ => delivery r agg actual) quietRaise :=
  assemble (fun r agg _ => delivery r agg actual) quietRaise (fun r agg stage p j v held =>
    (stableDelivery r agg actual quietRaise p j v held stage).trans (delivery_eq r agg quietRaise p j v held))
    (fun _ p s => quietReentry p s) (fun _ _ p s _ kept => quietReentry p s kept)

namespace Witness
open VoteAuthentication VoteExchange VoteIngress

private def concreteFields : VotePreimage.Fields :=
  ⟨.commit, Vector.replicate 32 1, 2, Vector.replicate 32 3, 9, 4,
    Vector.replicate 32 5, Vector.replicate 32 6⟩
private def fields := project concreteFields
private def v (i : Nat) : Vote := ⟨fields, i, i⟩
private def members : Committee := ⟨[0,1,2,3], by decide, by decide, fun _ => false, by decide⟩
private def history : History members := ⟨fun _ _ => VotePoolAgreement.event fields⟩
private def backend : Backend := fun key bytes sig => key == sig && bytes == VotePreimage.encode concreteFields
private def log : Log := fun key _ => some (concreteFields,key)
private def agg : Aggregate := fun xs => if xs == [0,2,3] then some 42 else none

private noncomputable def receiver : Receiver where
  config := ⟨fields.instanceId, fields.epoch, members.members, verify backend⟩
  core := ⟨9, 4, empty, none, fun _ => 1, none, fun _ _ => false, fun _ => false⟩
  stage := 2
  tip := 8
  halted := false
  awaiting := false

private def bytes : List UInt8 := [7]
private def relay (_ : Vote) := 10
private noncomputable def nodes (_ : Nat) : Endpoint where
  decode := fun b => if b == bytes then some (v 0) else none
  openWire := true
  admission := ⟨true,true,true,true,true,[],fields.instanceId,4⟩
  queue := {rows := [Envelope 10 (v 3), Envelope 10 (v 2)]}
  every := 1
  core := receiver

private def tx : Dispatch :=
  ⟨[.send [100] 0], [[]], fun _ _ => {sends := {physical := [(100, wireFrame (v 0) bytes)]}}, 0, 0⟩
private def link : Link := fun _ _ _ _ => some (10, bytes)

private theorem passage : Passage tx link nodes 100 10 (v 0) bytes 2 := by
  constructor <;> rfl

/-- This backend is an ideal oracle: it accepts exactly the logged signatures.
`VoteOrigin.Witness` is an instance with a verifier that accepts every valid
signature. -/
private theorem originals : Original backend log := by
  intro key wire sig ok
  simp only [backend, Bool.and_eq_true, beq_iff_eq] at ok
  exact ⟨0,concreteFields,by simp [log,ok.1],ok.2.symm⟩

private theorem records : Recorded history (domain receiver) log := by
  intro key t f sig h _
  cases h
  rfl

private theorem valid (i : Nat) (index : members.members[i]? = some i) : ReceiveVote.Valid receiver.config (v i) := by
  refine ⟨rfl,rfl,i,index,?_⟩
  change verify backend i (project concreteFields) i = true
  simp [verify_project, backend]

/-- A full four-validator Formation with one forwarding peer and the last
of three votes taken from an actual drain in shuffled signer order. -/
theorem fourValidators :
    ∃ f : VoteOrigin.Formation history (domain receiver), f.vote = v 0 ∧ f.turn = 2 ∧
      (delivery receiver agg quietRaise f.pool 10 (v 0)).2 = some f.qc ∧ f.qc.fields = fields := by
  have votes : ∀ y ∈ [v 3, v 2] ++ [v 0], ReceiveVote.Valid receiver.config y := by
    intro y h
    simp only [List.cons_append,List.nil_append,List.mem_cons,List.not_mem_nil,or_false] at h
    rcases h with rfl | rfl | rfl <;> apply valid <;> rfl
  have perm : ([v 3,v 2] ++ [v 0]).Perm [v 0,v 2,v 3] := List.reverse_perm [v 0,v 2,v 3]
  have ordered : sorted [v 0,v 2,v 3] = [v 0,v 2,v 3] := by
    unfold sorted
    exact if_pos (by decide)
  have aggregate : CanAggregate agg ([v 3,v 2] ++ [v 0]) := by
    refine ⟨42, ?_⟩
    rw [sortedPerm perm (by decide), ordered]
    rfl
  obtain ⟨f,_,_,_,_,_,hv,_,ht,_,_,_,_,_,_,output,fs,_⟩ :=
    formation history (domain receiver) tx link nodes 100 10 (v 0) bytes 2 passage rfl rfl
      backend log rfl (fun _ _ _ => True) (VoteOrigin.honestOrigin_of_original _ originals) records agg relay
      [v 3,v 2] rfl rfl (by decide +kernel) votes (fun _ _ _ _ _ _ => trivial) (by decide +kernel)
      (.inl (by decide)) rfl aggregate
  exact ⟨f,hv,ht,output,fs⟩

/-- Without a same-domain callback contract an initially empty pool can acquire
a successor-height share on prepare reentry. The same-height guard then skips
commit, but the returned pool still contains that share. -/
theorem successorCounterexample :
    let next : Vote := {v 0 with fields := {fields with height := 10}}
    let prep : Raise := fun p s => (CompiledPoolProgram.poolPut 4 p next, {s with height := 10})
    let start := {receiver.site with stage := 0}
    ¬ Custody 4 (CompiledPoolProgram.raiseStage prep (fun p s => (p,s)) 2 empty start).1
        receiver.authentic := by
  intro next prep start held
  have slot := held next.fields.kind next.fields.view next.signer next (by rfl)
  have wrong : (10 : UInt64) = 9 := slot.2.2.2.2.1
  exact (by decide : ¬ (10 : UInt64) = 9) wrong

end Witness

end Sumeragi.CompiledPool

namespace Sumeragi.CompiledPool
open CompiledPoolProgram VotePool

private theorem peek (bs : List UInt8) (i : Nat) : bitmapGet bs i =
    bs[i/8]?.any (fun b => b.toNat.testBit (i%8)) := by
  cases h : bs[i/8]? <;>
    simp [bitmapGet,h,Nat.and_one_is_mod,Nat.testBit_eq_decide_div_mod_eq,Nat.shiftRight_eq_div_pow,
      Bool.beq_eq_decide_eq]

/-- A successful set changes precisely the requested bit of the existing byte array.
This includes physical padding positions in its last byte. -/
theorem set_bits {bs out : List UInt8} {i : Nat} (write : bitmapSet bs i = some out) :
    out.length = bs.length ∧ ∀ j, bitmapGet out j = (bitmapGet bs j || decide (i = j)) := by
  cases slot : bs[i/8]? with
  | none => simp [bitmapSet,slot] at write
  | some b =>
    simp [bitmapSet,slot] at write
    subst out
    refine ⟨List.length_set .., ?_⟩
    intro j
    rw [peek,peek]
    by_cases same : i/8 = j/8
    · have bound := (List.getElem?_eq_some_iff.mp slot).1
      have bits : (i%8 = j%8) ↔ i = j := by omega
      have mask : 2^(i%8) < 256 :=
        Nat.pow_lt_pow_right (by decide : 1 < 2) (Nat.mod_lt i (by decide : 0 < 8))
      rw [← same, List.getElem?_set_self bound, slot]
      simp [UInt8.toNat_ofNat', Nat.shiftLeft_eq, Nat.mod_eq_of_lt mask, Nat.testBit_two_pow, bits]
    · have diff : i ≠ j := by omega
      simp [List.getElem?_set_ne same, diff]

/-- On a bitmap of the expected width, the native terminal-byte shift accepts
exactly when every bit at or above the committee size is clear. -/
theorem well_iff {n : Nat} {bs : List UInt8} (width : bs.length = (n+7)/8) :
    bitmapWell n bs = true ↔ ∀ j, n ≤ j → bitmapGet bs j = false := by
  constructor
  · intro well j outside
    rw [peek]
    cases atByte : bs[j/8]? with
    | none => rfl
    | some b =>
      have inside := (List.getElem?_eq_some_iff.mp atByte).1
      have rem : n%8 ≠ 0 := by omega
      have index : bs.length - 1 = j/8 := by omega
      have last : bs.getLast? = some b := by rw [List.getLast?_eq_getElem?,index,atByte]
      have high : b.toNat >>> (n%8) = 0 := by simpa [bitmapWell,width,last,rem] using well
      have eq := congrArg (fun x : Nat => x.testBit (j%8 - n%8)) high
      have offset : n%8 + (j%8 - n%8) = j%8 := by omega
      simpa [Nat.testBit_shiftRight,offset] using eq
  · intro zeros
    cases last : bs.getLast? with
    | none => simp [bitmapWell,width,last]
    | some b =>
      by_cases rem : n%8 = 0
      · simp [bitmapWell,width,last,rem]
      · have high : b.toNat >>> (n%8) = 0 := by
          apply Nat.eq_of_testBit_eq
          intro k
          rw [Nat.testBit_shiftRight, Nat.zero_testBit]
          by_cases small : n%8 + k < 8
          · let j := (bs.length - 1) * 8 + (n%8 + k)
            have pos : 0 < bs.length := by omega
            have which : j/8 = bs.length - 1 := by dsimp [j]; omega
            have bit : j%8 = n%8 + k := by dsimp [j]; omega
            have obs := zeros j (by dsimp [j]; omega)
            rw [peek,which,← List.getLast?_eq_getElem?,last,bit] at obs
            exact obs
          · apply Nat.testBit_lt_two_pow
            have pow := Nat.pow_le_pow_right (by decide : 0 < 2) (by omega : 8 ≤ n%8 + k)
            have bound := b.toNat_lt
            omega
        simp [bitmapWell,width,last,rem,high]

private def Tracks (n : Nat) (bs : List UInt8) (seen : List Nat) :=
  bs.length = (n+7)/8 ∧ (∀ j, bitmapGet bs j = seen.contains j) ∧ ∀ j ∈ seen, j < n

private theorem freshTracks (n : Nat) : Tracks n (bitmapNew n) [] := by
  refine ⟨by simp [bitmapNew], ?_, by simp⟩
  intro j
  rw [peek, bitmapNew,List.getElem?_replicate]
  split <;> simp

/-- A physical bit update on a previously well-formed array can hit padding.
Its post-write shape check succeeds precisely for a real committee position. -/
private theorem checkedSet {n bs seen} (tracked : Tracks n bs seen) (i : Nat) :
    let write := (bitmapSet bs i).filter (bitmapWell n)
    (write.isSome = decide (i < n)) ∧ ∀ out, write = some out → Tracks n out (i :: seen) := by
  obtain ⟨width,read,bounds⟩ := tracked
  cases raw : bitmapSet bs i with
  | none =>
    have above : ¬ i < n := by
      intro hi
      have byte : i/8 < bs.length := by omega
      simp [bitmapSet,byte] at raw
    simp [above]
  | some out =>
    have ⟨len,updated⟩ := set_bits raw
    have outWidth := len.trans width
    have shape : bitmapWell n out = decide (i < n) := by
      apply Bool.eq_iff_iff.mpr
      rw [well_iff outWidth,decide_eq_true_eq]
      constructor
      · intro zero
        by_cases inside : i < n
        · exact inside
        · have neq := zero i (by omega)
          simp [updated] at neq
      · intro inside j above
        have no : j ∉ seen := fun m => (by have := bounds j m; omega)
        have different : i ≠ j := by omega
        simp [updated,read,no,different]
    by_cases hi : i < n
    · simp [shape,hi]
      refine ⟨outWidth,?_,?_⟩
      · intro j
        rw [updated,read,List.contains_cons]
        by_cases eq : i = j <;> simp [eq,Ne.symm, Bool.or_comm]
      · intro j hj
        rcases List.mem_cons.mp hj with rfl | m
        · exact hi
        · exact bounds j m
    · simp [shape,hi]

/-- Execute the formation loop at the raw byte representation. The selected
signed fields, iteration order, duplicate, set and shape checks are those of
the compiled bitmapRows. Return the actual mutable bitmap on success. -/
def byteRows (n : Nat) (first : Vote) (bs : List UInt8) : List Vote → Option (List UInt8)
  | [] => some bs
  | v :: vs => do
    if v.fields != first.fields || bitmapGet bs v.signer then none
    else
      let out ← (bitmapSet bs v.signer).filter (bitmapWell n)
      byteRows n first out vs

private theorem byteRowsRun {n bs seen} (tracked : Tracks n bs seen) (first : Vote) (vs : List Vote) :
    (byteRows n first bs vs).isSome = bitmapRows n first seen vs ∧
    ∀ out, byteRows n first bs vs = some out →
      (out.length = (n+7)/8 ∧ ∀ j, bitmapGet out j = true ↔ j ∈ seen ∨ j ∈ vs.map Vote.signer) := by
  induction vs generalizing bs seen with
  | nil =>
    simp only [byteRows,Option.isSome_some,bitmapRows,true_and,Option.some.injEq,List.map_nil,
      List.not_mem_nil,or_false]
    intro out eq
    subst out
    exact ⟨tracked.1,fun j => by rw [tracked.2.1,List.contains_iff_mem]⟩
  | cons v vs ih =>
    change (byteRows n first bs (v :: vs)).isSome =
      (if v.fields = first.fields ∧ v.signer ∉ seen ∧ v.signer < n then
        bitmapRows n first (v.signer :: seen) vs else false) ∧ _
    by_cases diff : v.fields = first.fields <;> by_cases dup : v.signer ∈ seen
    all_goals try (simp [byteRows,diff,dup,tracked.2.1]; done)
    have ⟨status,tracks⟩ := checkedSet tracked v.signer
    cases write : (bitmapSet bs v.signer).filter (bitmapWell n) with
    | none =>
      have hi : ¬ v.signer < n := by simpa [write] using status.symm
      simp [byteRows,diff,dup,tracked.2.1,write,hi]
    | some bs' =>
      have hi : v.signer < n := by simpa [write] using status.symm
      obtain ⟨eq,out⟩ := ih (tracks bs' write)
      simp [byteRows,diff,dup,hi,tracked.2.1,write,eq]
      intro final h
      obtain ⟨length,bits⟩ := out final h
      exact ⟨length,fun j => by simpa [List.mem_cons,or_assoc,or_comm,or_left_comm] using bits j⟩

/-- For every ordered vote sequence the compiled physical bitmap primitives
realize the projected loop. A successful byte array contains exactly the
signer indices of that sequence and has exactly ceil(n/8) bytes. -/
theorem rawBitmap (n : Nat) (first : Vote) (vs : List Vote) :
    (byteRows n first (bitmapNew n) vs).isSome = bitmapRows n first [] vs ∧
    ∀ bs, byteRows n first (bitmapNew n) vs = some bs →
      bs.length = (n+7)/8 ∧ ∀ j, bitmapGet bs j = true ↔ j ∈ vs.map Vote.signer := by
  simpa using byteRowsRun (freshTracks n) first vs

/-- Every returned nonempty-input certificate has a physically encoded byte
array from the sorted input loop. The array has the required width, clears
its spare bits and contains precisely the signers of that certificate. -/
theorem formedBytes {n agg first rest qc}
    (formed : CompiledPoolProgram.formQC n agg (first :: rest) = some qc) :
    ∃ bs, byteRows n first (bitmapNew n) (sorted (first :: rest)) = some bs ∧
      bs.length = (n+7)/8 ∧ bitmapWell n bs = true ∧
      ∀ j, bitmapGet bs j = true ↔ j ∈ qc.signers := by
  let ordered := sorted (first :: rest)
  have checked : bitmapRows n first [] ordered = true := by
    cases test : bitmapRows n first [] ordered with
    | true => rfl
    | false =>
      change bitmapRows n first [] (sorted (first :: rest)) = false at test
      simp [CompiledPoolProgram.formQC,test] at formed
  have ⟨same,rep⟩ := rawBitmap n first ordered
  obtain ⟨bs, written⟩ := Option.isSome_iff_exists.mp (same.trans checked)
  obtain ⟨width,bits⟩ := rep bs written
  have model : VotePool.formQC n agg (first :: rest) = some qc := by
    simpa only [formQC_eq] using formed
  have signers := (VotePool.formExact model).2.1
  refine ⟨bs,written,width,(well_iff width).mpr ?_,fun j => by rw [signers]; exact bits j⟩
  intro j above
  cases read : bitmapGet bs j with
  | false => rfl
  | true =>
    obtain ⟨v,mem,rfl⟩ := List.mem_map.mp ((bits j).mp read)
    have bound := ((bitmapRows_iff n first [] ordered).mp checked).2 v mem
    omega

end Sumeragi.CompiledPool
