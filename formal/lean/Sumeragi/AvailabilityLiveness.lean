import Sumeragi.AvailabilityFrontier

/-!
# Progress of one retained signed-row acquisition (§12.8)

A turn projects a row admission, reconstruction or material sharing attempt for the same
prepared job. A local refusal stutters. Successful reconstruction and sharing may be two
substeps of a single Rust poll. The retained slot map after reconstruction is proof history:
the native job releases the slots and keeps the verified material.

Fair service is stated on input turns. It supplies distinct authentic, funded row attempts
in every stripe, with no bound on delays, interleaving, duplicates or refused attempts.
After reconstruction becomes possible, the worker must eventually execute each funded
phase. No schedule premise mentions body delivery. The decoder's RS16 erasure-recovery
law, hash binding, and the presence of a well-formed original codeword are explicit.
-/

namespace Sumeragi.Availability.Progress

/-- Successful handoff or retry of an original chunk, and the two stages of completion.
The funding bit includes worker scheduling and original-pool admission for that attempt. -/
inductive Turn where
  | row (chunk : Chunk) (funded : Bool)
  | reconstruct (funded : Bool)
  | share (funded : Bool)
  | idle
  deriving DecidableEq

inductive Phase where
  | collecting
  | material (bytes : Bytes)
  | delivered (bytes : Bytes)
  deriving DecidableEq

structure State where
  slots : Slots
  phase : Phase

def initial : State := ⟨emptySlots, .collecting⟩

/-- The body is extracted from the actual decoder result before its full verification. -/
noncomputable def checkedDecode (p : Primitives) (f : Frame) (h : Header) (g : Shape)
    (slots : Slots) : Option Bytes := by
  classical
  exact do
    let rows ← p.decode g slots
    let body := (dataBytes g rows).take h.payloadLen
    if Ready g.stripes g.width g.k slots ∧ ValidOutput p f h g slots body then
      return body
    else none

/-- A duplicate, rejected chunk or failed resource admission leaves all earlier slots intact. -/
noncomputable def step (p : Primitives) (src : Source) (f : Frame) (h : Header) (g : Shape)
    (st : State) (turn : Turn) : State := by
  classical
  exact match st.phase, turn with
  | .collecting, .row c true =>
    if Admits p src f g c ∧ st.slots c.stripe c.index = none then
      {st with slots := putRow st.slots c.stripe c.index c.bytes}
    else st
  | .collecting, .reconstruct true =>
    match checkedDecode p f h g st.slots with
    | some body => {st with phase := .material body}
    | none => st
  | .material body, .share true => {st with phase := .delivered body}
  | _, _ => st

/-- Prefix semantics for a fixed job that remains relevant until completion. -/
noncomputable def run (p : Primitives) (src : Source) (f : Frame) (h : Header) (g : Shape)
    (schedule : Nat → Turn) : Nat → State
  | 0 => initial
  | t+1 => step p src f h g (run p src f h g schedule t) (schedule t)

/-- The original ordered table is a complete valid encoding of this payload. All fields
are independent of the receiving schedule and its partially filled slots. -/
structure Original (p : Primitives) (f : Frame) (h : Header) (g : Shape)
    (rows : WordRows) (body : Bytes) : Prop where
  matchesRow : ∀ s < g.stripes, ∀ i < g.width, RowMatches p f g s i (rows s i)
  systematic : body = (dataBytes g rows).take h.payloadLen
  padding : ∀ byte ∈ (dataBytes g rows).drop h.payloadLen, byte = 0
  lengthEq : body.length = h.payloadLen
  hashEq : p.payloadHash body = h.payloadHash

/-- The codec interface for this honest codeword: any threshold set of consistent
evaluation points reconstructs it. Coordinates outside the shape have no meaning. -/
def Recovers (p : Primitives) (g : Shape) (rows : WordRows) : Prop :=
  ∀ slots, Ready g.stripes g.width g.k slots →
    (∀ s < g.stripes, ∀ i < g.width, ∀ bytes, slots s i = some bytes → bytes = rows s i) →
    ∃ decoded, p.decode g slots = some decoded ∧
      ∀ s < g.stripes, ∀ i < g.width, decoded s i = rows s i

/-- Hash binding is needed only for the independently signed original rows. -/
def RowBinding (p : Primitives) (g : Shape) (rows : WordRows) : Prop :=
  ∀ s < g.stripes, ∀ i < g.width, ∀ bytes,
    p.rowHash bytes = p.rowHash (rows s i) → bytes = rows s i

private theorem systematic_eq {g : Shape} {decoded rows : WordRows}
    (within : ∀ s < g.stripes, ∀ i < g.width, decoded s i = rows s i)
    (bound : g.k ≤ g.width) : dataBytes g decoded = dataBytes g rows := by
  simp only [dataBytes, List.flatMap_def]
  apply congrArg List.flatten
  apply List.map_congr_left
  intro s hs
  apply congrArg List.flatten
  apply List.map_congr_left
  intro i hi
  exact within s (List.mem_range.mp hs) i (Nat.lt_of_lt_of_le (List.mem_range.mp hi) bound)

/-- Actual row provenance plus binding supplies the codec's precondition. Its output
then passes all protocol checks, including the padding and every unreceived parity row. -/
theorem decodeOriginal {p src f h g hist slots rows body}
    (acq : Acquired p src f h g hist slots) (ready : Ready g.stripes g.width g.k slots)
    (original : Original p f h g rows body) (binding : RowBinding p g rows)
    (mds : Recovers p g rows) : checkedDecode p f h g slots = some body := by
  classical
  have consistent : ∀ s < g.stripes, ∀ i < g.width, ∀ bytes,
      slots s i = some bytes → bytes = rows s i := by
    intro s hs i hi bytes held
    obtain ⟨c, _, rfl, rfl, rfl, auth⟩ := acq.provenance held
    apply binding _ hs _ hi
    exact Option.some.inj (auth.matchesRow.2.symm.trans (original.matchesRow _ hs _ hi).2)
  obtain ⟨decoded, codec, agrees⟩ := mds slots ready consistent
  have dataEq := systematic_eq agrees acq.manifest.nonempty.2.2
  have bodyEq : (dataBytes g decoded).take h.payloadLen = body := by
    rw [dataEq, ← original.systematic]
  have valid : ValidOutput p f h g slots body := by
    refine ⟨decoded, codec, ?_, bodyEq.symm, ?_, original.lengthEq, original.hashEq⟩
    · intro s hs i hi
      rw [agrees s hs i hi]
      exact ⟨original.matchesRow s hs i hi, consistent s hs i hi⟩
    · simpa [dataEq] using original.padding
  simp [checkedDecode, codec, bodyEq, ready, valid, Option.bind_some]

/-- Primitive service observations: every stripe has enough distinct, in-range
coordinates eventually presented to the row admission check with funding. -/
def RowService (p : Primitives) (src : Source) (f : Frame) (g : Shape)
    (schedule : Nat → Turn) : Prop :=
  ∀ s < g.stripes, ∃ indices : List Nat, indices.Nodup ∧ g.k ≤ indices.length ∧
    ∀ i ∈ indices, i < g.width ∧ ∃ t c, schedule t = .row c true ∧
      Admits p src f g c ∧ c.stripe = s ∧ c.index = i

/-- The two retained completion phases each get a funded turn after any finite prefix. -/
structure WorkerService (schedule : Nat → Turn) : Prop where
  reconstruct : ∀ t, ∃ u, t ≤ u ∧ schedule u = .reconstruct true
  share : ∀ t, ∃ u, t ≤ u ∧ schedule u = .share true

theorem checkedSound {p f h g slots body}
    (ok : checkedDecode p f h g slots = some body) :
    Ready g.stripes g.width g.k slots ∧ ValidOutput p f h g slots body := by
  classical
  unfold checkedDecode at ok
  cases dec : p.decode g slots with
  | none => simp [dec] at ok
  | some rows =>
    simp [dec] at ok
    exact ok.2 ▸ ok.1

private def Sound (p : Primitives) (src : Source) (f : Frame) (h : Header)
    (g : Shape) (st : State) : Prop :=
  (∃ hist, Acquired p src f h g hist st.slots) ∧
    match st.phase with
    | .collecting => True
    | .material body | .delivered body => Delivered p src f h g st.slots body

private theorem soundStep {p src f h g st} (ok : Sound p src f h g st) (turn : Turn) :
    Sound p src f h g (step p src f h g st turn) := by
  classical
  obtain ⟨hist, acq⟩ := ok.1
  unfold step
  split
  · split
    · rename_i guard
      exact ⟨⟨_, acq.push guard.1 guard.2⟩, by simp_all⟩
    · exact ok
  · split
    · rename_i body decoded
      obtain ⟨ready, valid⟩ := checkedSound decoded
      exact ⟨⟨_, acq⟩, ⟨⟨_, acq⟩, ready, valid⟩⟩
    · exact ok
  · rename_i body phase
    exact ⟨⟨_, acq⟩, by simpa [Sound, phase] using ok.2⟩
  · exact ok

private theorem runSound {p src f h g} (prepared : Verified p src f h g)
    (schedule : Nat → Turn) (t : Nat) : Sound p src f h g (run p src f h g schedule t) := by
  induction t with
  | zero => exact ⟨⟨_, Acquired.start prepared⟩, trivial⟩
  | succ t ih => exact soundStep ih _

/-- Once acquisition has reconstructed, the ghost slots need no further network input. -/
private def covered (st : State) (s i : Nat) : Prop :=
  st.phase = .collecting → (st.slots s i).isSome = true

private theorem coveredStep {p src f h g st s i} (old : covered st s i) (turn : Turn) :
    covered (step p src f h g st turn) s i := by
  classical
  unfold step
  split
  · split
    · intro collecting
      simp only [putRow]
      split
      · rfl
      · exact old collecting
    · exact old
  · split
    · intro impossible; cases impossible
    · exact old
  · intro impossible; cases impossible
  · exact old

private theorem coveredOfOffer {p src f h g st c} (auth : Admits p src f g c) :
    covered (step p src f h g st (.row c true)) c.stripe c.index := by
  classical
  intro collecting
  cases phase : st.phase with
  | collecting =>
    cases occupied : st.slots c.stripe c.index with
    | none => simp [step, phase, occupied, auth, putRow]
    | some bytes => simp [step, phase, occupied]
  | material _ | delivered _ => simp [step, phase] at collecting

/-- Each monotone fact about a finite family, once reached individually, holds at one cut. -/
private theorem finiteCut {α : Type} (xs : List α) (P : α → Nat → Prop)
    (mono : ∀ x t u, t ≤ u → P x t → P x u)
    (each : ∀ x ∈ xs, ∃ t, P x t) : ∃ u, ∀ x ∈ xs, P x u := by
  induction xs with
  | nil => exact ⟨0, by simp⟩
  | cons x xs ih =>
    obtain ⟨a, start⟩ := each x (.head _)
    obtain ⟨b, tail⟩ := ih (fun y hy => each y (.tail _ hy))
    refine ⟨max a b, ?_⟩
    intro y hy
    rcases List.mem_cons.mp hy with rfl | rest
    · exact mono _ _ _ (Nat.le_max_left _ _) start
    · exact mono _ _ _ (Nat.le_max_right _ _) (tail _ rest)

/-- Fair authentic row service eventually covers every stripe still collecting. -/
theorem cutReady {p src f h g schedule}
    (serve : RowService p src f g schedule) :
    ∃ t, ∀ u, t ≤ u → (run p src f h g schedule u).phase = .collecting →
      Ready g.stripes g.width g.k (run p src f h g schedule u).slots := by
  let atTime := run p src f h g schedule
  have mono (s i t u : Nat) (le : t ≤ u) :
      covered (atTime t) s i → covered (atTime u) s i := by
    induction le with
    | refl => exact id
    | step _ ih => exact fun orig => coveredStep (ih orig) _
  let stripe := fun s t => ∃ indices : List Nat, indices.Nodup ∧ g.k ≤ indices.length ∧
    ∀ i ∈ indices, i < g.width ∧ covered (atTime t) s i
  have stripeMono s t u (tu : t ≤ u) : stripe s t → stripe s u := by
    rintro ⟨ix, nd, enough, cs⟩
    exact ⟨ix, nd, enough, fun i hi => ⟨(cs i hi).1, mono s i t u tu (cs i hi).2⟩⟩
  have perStripe (s : Nat) (hs : s ∈ List.range g.stripes) : ∃ t, stripe s t := by
    obtain ⟨ix, nd, enough, offered⟩ := serve s (List.mem_range.mp hs)
    obtain ⟨u, all⟩ := finiteCut ix (fun i t => covered (atTime t) s i) (mono s) (by
      intro i hi
      obtain ⟨_, t, c, ev, auth, rfl, rfl⟩ := offered i hi
      refine ⟨t+1, ?_⟩
      change covered (step _ _ _ _ _ (atTime t) (schedule t)) _ _
      rw [ev]
      exact coveredOfOffer auth)
    exact ⟨u, ix, nd, enough, fun i hi => ⟨(offered i hi).1, all i hi⟩⟩
  obtain ⟨t, all⟩ := finiteCut _ stripe stripeMono perStripe
  refine ⟨t, ?_⟩
  intro u tu collecting s hs
  obtain ⟨ix, nd, enough, present⟩ := stripeMono s t u tu (all s (List.mem_range.mpr hs))
  exact ⟨ix, nd, enough, fun i hi => ⟨(present i hi).1, (present i hi).2 collecting⟩⟩

private theorem originalIdentity {p src f h g slots rows body actual}
    (delivery : Delivered p src f h g slots actual) (original : Original p f h g rows body)
    (binding : RowBinding p g rows) (mds : Recovers p g rows) : actual = body := by
  classical
  obtain ⟨_, acq⟩ := delivery.acquired
  have real := decodeOriginal acq delivery.ready original binding mds
  obtain ⟨decoded, got, _, bodyEq, _⟩ := delivery.verified
  have observed : checkedDecode p f h g slots = some actual := by
    simp [checkedDecode, got, ← bodyEq, delivery.ready, delivery.verified]
  exact Option.some.inj (observed.symm.trans real)

private def hasMaterial (st : State) (body : Bytes) : Prop :=
  st.phase = .material body ∨ st.phase = .delivered body

private theorem materialPersists {p src f h g schedule body t u} (le : t ≤ u)
    (held : hasMaterial (run p src f h g schedule t) body) :
    hasMaterial (run p src f h g schedule u) body := by
  induction le with
  | refl => exact held
  | @step m _ ih =>
    unfold hasMaterial at *
    rcases ih with old | old
    · cases ev : schedule m with
      | share funded => cases funded <;> simp [run, step, ev, old]
      | _ => simp [run, step, ev, old]
    · simp [run, step, old]

private theorem deliveryPersists {p src f h g schedule body t u} (le : t ≤ u)
    (done : (run p src f h g schedule t).phase = .delivered body) :
    (run p src f h g schedule u).phase = .delivered body := by
  induction le with
  | refl => exact done
  | step _ ih => simp [run, step, ih]

/-- Native-style weak fairness: only an enabled job needs service. A collecting receiver
with too few rows and a receiver whose result has already been consumed create no
obligation. Reconstruction and sharing may be funded on different retries. -/
structure RunnableService (p : Primitives) (src : Source) (f : Frame) (h : Header)
    (g : Shape) (schedule : Nat → Turn) : Prop where
  reconstruct : ∀ t, (run p src f h g schedule t).phase = .collecting →
    Ready g.stripes g.width g.k (run p src f h g schedule t).slots →
    ∃ u, t ≤ u ∧ schedule u = .reconstruct true
  share : ∀ t bytes, (run p src f h g schedule t).phase = .material bytes →
    ∃ u, t ≤ u ∧ schedule u = .share true

private theorem canonicalMaterial {p src f h g schedule rows body t}
    (prepared : Verified p src f h g) (original : Original p f h g rows body)
    (binding : RowBinding p g rows) (mds : Recovers p g rows)
    (passed : (run p src f h g schedule t).phase ≠ .collecting) :
    hasMaterial (run p src f h g schedule t) body := by
  have sound := runSound prepared schedule t
  cases phase : (run p src f h g schedule t).phase with
  | collecting => contradiction
  | material b =>
    have proof : Delivered p src f h g (run p src f h g schedule t).slots b := by
      simpa only [phase] using sound.2
    exact Or.inl (originalIdentity proof original binding mds ▸ phase)
  | delivered b =>
    have proof : Delivered p src f h g (run p src f h g schedule t).slots b := by
      simpa only [phase] using sound.2
    exact Or.inr (originalIdentity proof original binding mds ▸ phase)

/-- A receiver obtains the original payload in finite time. Completion includes the
same authenticated custody evidence used in the safety theorem. Worker turns,
distinct row arrivals and codec recovery are independent premises. -/
theorem eventuallyDeliveredWhileRunnable {p src f h g rows body schedule}
    (prepared : Verified p src f h g) (original : Original p f h g rows body)
    (binding : RowBinding p g rows) (mds : Recovers p g rows)
    (network : RowService p src f g schedule) (worker : RunnableService p src f h g schedule) :
    ∃ t, ∀ u, t ≤ u →
      (run p src f h g schedule u).phase = .delivered body ∧
      Delivered p src f h g (run p src f h g schedule u).slots body := by
  let atTime := run p src f h g schedule
  obtain ⟨cut, readyAt⟩ := cutReady (h := h) network
  obtain ⟨t, held⟩ : ∃ t, hasMaterial (atTime t) body := by
    by_cases waiting : (atTime cut).phase = .collecting
    · obtain ⟨poll, later, ev⟩ := worker.reconstruct cut waiting (readyAt cut (Nat.le_refl _) waiting)
      by_cases active : (atTime poll).phase = .collecting
      · obtain ⟨_, acq⟩ := (runSound prepared schedule poll).1
        have ok := decodeOriginal acq (readyAt poll later active) original binding mds
        refine ⟨poll+1, Or.inl ?_⟩
        change (step _ _ _ _ _ (atTime poll) (schedule poll)).phase = _
        rw [ev]
        simp [step, active, ok, atTime]
      · exact ⟨poll, canonicalMaterial prepared original binding mds active⟩
    · exact ⟨cut, canonicalMaterial prepared original binding mds waiting⟩
  obtain ⟨v, done⟩ : ∃ v, (atTime v).phase = .delivered body := by
    rcases held with waiting | done
    · obtain ⟨share, later, release⟩ := worker.share t body waiting
      have before := materialPersists later (Or.inl waiting : hasMaterial (atTime t) body)
      refine ⟨share+1, ?_⟩
      change (step _ _ _ _ _ (atTime share) (schedule share)).phase = _
      rw [release]
      rcases before with phase | phase <;> simp [step, phase, atTime] at *
    · exact ⟨t, done⟩
  refine ⟨v, ?_⟩
  intro u after
  have still := deliveryPersists after done
  exact ⟨still, by simpa [still] using (runSound prepared schedule u).2⟩

/-- A schedule of recurring funded opportunities in particular serves each enabled job. -/
theorem eventuallyDelivered {p src f h g rows body schedule}
    (prepared : Verified p src f h g) (original : Original p f h g rows body)
    (binding : RowBinding p g rows) (mds : Recovers p g rows)
    (network : RowService p src f g schedule) (worker : WorkerService schedule) :
    ∃ t, ∀ u, t ≤ u →
      (run p src f h g schedule u).phase = .delivered body ∧
      Delivered p src f h g (run p src f h g schedule u).slots body :=
  eventuallyDeliveredWhileRunnable prepared original binding mds network
    ⟨fun t _ _ => worker.reconstruct t, fun t _ _ => worker.share t⟩

/-- A BodyAvailable notification is the transition into the delivered state. Further
observations of held custody do not issue that notification again. -/
def Issued (p : Primitives) (src : Source) (f : Frame) (h : Header) (g : Shape)
    (schedule : Nat → Turn) (t : Nat) (body : Bytes) : Prop :=
  (run p src f h g schedule t).phase ≠ .delivered body ∧
  (run p src f h g schedule (t+1)).phase = .delivered body

/-- A delivered prefix contains the transition issuing those bytes. The
initial state is collecting, including when the common delivery cut is zero. -/
theorem issuedBefore {p src f h g schedule cut body}
    (done : (run p src f h g schedule cut).phase = .delivered body) :
    ∃ t < cut, Issued p src f h g schedule t body := by
  induction cut with
  | zero => cases done
  | succ t ih =>
    by_cases prior : (run p src f h g schedule t).phase = .delivered body
    · obtain ⟨u, before, issued⟩ := ih prior
      exact ⟨u, Nat.lt_succ_of_lt before, issued⟩
    · exact ⟨t, Nat.lt_succ_self _, prior, done⟩

/-- Any issuance by a prepared job has the signed-frame and full codeword evidence. -/
theorem issuedIntegrity {p src f h g schedule t body}
    (prepared : Verified p src f h g) (issued : Issued p src f h g schedule t body) :
    Delivered p src f h g (run p src f h g schedule (t+1)).slots body := by
  simpa [issued.2] using (runSound prepared schedule (t+1)).2

/-- Even schedules without fair service can issue at most once for this retained job. -/
theorem issuanceUnique {p src f h g schedule t u a b}
    (left : Issued p src f h g schedule t a) (right : Issued p src f h g schedule u b) :
    t = u ∧ a = b := by
  have atLeft := deliveryPersists (Nat.le_max_left (t+1) (u+1)) left.2
  have atRight := deliveryPersists (Nat.le_max_right (t+1) (u+1)) right.2
  have eq := Phase.delivered.inj (atLeft.symm.trans atRight)
  subst b
  refine ⟨?_, rfl⟩
  rcases Nat.lt_trichotomy t u with before | same | after
  · exact False.elim (right.1 (deliveryPersists before left.2))
  · exact same
  · exact False.elim (left.1 (deliveryPersists after right.2))

/-- A finite group of online receivers can use different subsets, different relays
and different service times. They share a finite cut at which all hold the same body. -/
theorem allEventuallyDeliveredWhileRunnable {Peer : Type} (online : List Peer)
    {p src f h g rows body} (schedules : Peer → Nat → Turn)
    (prepared : Verified p src f h g) (original : Original p f h g rows body)
    (binding : RowBinding p g rows) (mds : Recovers p g rows)
    (network : ∀ peer ∈ online, RowService p src f g (schedules peer))
    (worker : ∀ peer ∈ online, RunnableService p src f h g (schedules peer)) :
    ∃ cut, ∀ peer ∈ online, ∀ u, cut ≤ u →
      (run p src f h g (schedules peer) u).phase = .delivered body := by
  apply finiteCut online (fun peer cut => ∀ u, cut ≤ u →
    (run p src f h g (schedules peer) u).phase = .delivered body)
  · intro _ t v le fromNow u vu
    exact fromNow u (Nat.le_trans le vu)
  · intro peer member
    obtain ⟨t, after⟩ := eventuallyDeliveredWhileRunnable prepared original binding mds
      (network peer member) (worker peer member)
    exact ⟨t, fun u tu => (after u tu).1⟩

/-- If every authentic funded offer on one stripe lies in fewer than `k`
coordinates, the receiver never has enough distinct rows to reconstruct. -/
theorem withheldNotReady {p src f h g schedule s}
    (inside : s < g.stripes) (allowed : List Nat) (short : allowed.length < g.k)
    (withheld : ∀ t c, schedule t = .row c true → Admits p src f g c →
      c.stripe = s → c.index ∈ allowed) (t : Nat) :
    ¬ Ready g.stripes g.width g.k (run p src f h g schedule t).slots := by
  have only : ∀ i, ((run p src f h g schedule t).slots s i).isSome = true → i ∈ allowed := by
    induction t with
    | zero => simp [run, initial, emptySlots]
    | succ t ih =>
      classical
      intro i present
      simp only [run, step] at present
      split at present
      · rename_i c phase turn
        split at present
        · rename_i valid
          simp only [putRow] at present
          split at present
          · rename_i same
            exact same.2 ▸ withheld t c turn valid.1 same.1
          · exact ih i present
        · exact ih i present
      · split at present <;> exact ih i present
      · exact ih i present
      · exact ih i present
  exact Frontier.insufficientCoordinates inside short only

/-- Withholding enough coordinates of just one stripe prevents issuance forever,
even if all other stripes arrive. The input restriction permits arbitrary duplicates,
invalid rows, refused admissions and worker polls. -/
theorem withheldStripe {p src f h g schedule s} (prepared : Verified p src f h g)
    (inside : s < g.stripes) (allowed : List Nat) (short : allowed.length < g.k)
    (withheld : ∀ t c, schedule t = .row c true → Admits p src f g c →
      c.stripe = s → c.index ∈ allowed) (t : Nat) (body : Bytes) :
    (run p src f h g schedule t).phase ≠ .delivered body := by
  intro phase
  have proof : Delivered p src f h g (run p src f h g schedule t).slots body := by
    simpa only [phase] using (runSound prepared schedule t).2
  exact withheldNotReady inside allowed short withheld t proof.ready

/-- A concrete schedule with infinitely many funded reconstruction and sharing turns.
A partition (or withholding all rows) can still keep a prepared receiver waiting forever. -/
def pollsOnly (t : Nat) : Turn :=
  if t % 2 = 0 then .reconstruct true else .share true

theorem pollsOnlyFair : WorkerService pollsOnly where
  reconstruct t := ⟨2*t, by omega, by simp [pollsOnly]⟩
  share t := ⟨2*t+1, by omega, by simp [pollsOnly, Nat.add_mod]⟩

theorem withheldForever {p src f h g} (prepared : Verified p src f h g) (t : Nat) :
    run p src f h g pollsOnly t = initial := by
  induction t with
  | zero => rfl
  | succ t ih =>
    have noDecode : checkedDecode p f h g emptySlots = none := by
      cases answer : checkedDecode p f h g emptySlots with
      | none => rfl
      | some b =>
        obtain ⟨enough, valid⟩ := checkedSound answer
        exact False.elim (metadataAlone (Delivered.mk ⟨[], Acquired.start prepared⟩ enough valid))
    simp only [run, ih, pollsOnly]
    split <;> simp [step, initial, noDecode]

end Sumeragi.Availability.Progress
