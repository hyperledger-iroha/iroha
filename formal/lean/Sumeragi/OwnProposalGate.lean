import Sumeragi.CompiledBuildState
import Sumeragi.OwnProposalWitness

/-! # Own proposals without the `gate` and `keyed` hypotheses

`CompiledOwnProposal.Sent` takes two premises that were stated from the Rust: `keyed`
(bodies are stored under their hash) on the `propose`, `try_repropose` and resend paths,
and `gate` (at `request_authoring`, `TC(view − 1)` in `Core.high_tc` carries no
PrepareQC) on the fresh path. `SentDerived` replaces them:

* `keyed` by `store : StoreReach s.hash blocks`: the `Core.blocks` the decision read is
  reachable from `Core::blank` through the compiled store edits
  (`CompiledBuildState.storeReach_keyed`);
* `gate` by the final reservation check (`authored_gate`). The ordinary fresh
  branch requires an empty high. `AcceptedDerived.fresh` carries the other
  branch with its independently checked contrary TC.

`SentDerived.sent` gives `Sent`, so every theorem over `Sent` applies. The variants
`own_rule_derived`, `own_held_derived`, `own_justified_derived`,
`prepare_justified_derived` and `justified_event_derived` (over `AcceptedDerived`) state
the old conclusions under these premises; the old theorems are unchanged.

`Witness` extends `OwnProposalWitness` with a fresh-path run at view 1: the TC of view 0
carries no PrepareQC, the leader of view 1 requests a build, authors block 40 and accepts
it, and its Prepare of `(40, 41)` is justified with `gate` derived from the run. -/
namespace Sumeragi.OwnProposalGate

open CompiledOwnProposalProgram CompiledOwnProposal OwnProposalJustified
open CompiledBuildStateProgram CompiledBuildState
open CompiledJustifyProgram CompiledJustify
open CompiledLearnProgram CompiledCertCacheProgram CompiledCertCache
open VotePool (QC)

/-- The compiled calls that reach `send_proposal(me, block, justify)`, observed as `s`, by
caller, with `keyed` and `gate` derived. The other hypotheses are `Sent`'s. -/
inductive SentDerived (P : TcHead → Prop) (s : SendIn) : Prop where
  | propose (p : ProposeIn) (b : BlockIn) (o : BlockOut)
      (decided : propose p = .block b.body b.justify) (blocked : proposeBlock b = some o)
      (body : s.body = o.body) (justify : s.justify = o.justify) (frame : s.view = p.view)
      (store : StoreReach s.hash p.blocks) (source : ∀ tc, p.highTc = some tc → P tc)
  | repropose (r : ReproposeIn) (b : BlockIn) (o : BlockOut)
      (decided : tryRepropose r = some (b.body, b.justify)) (blocked : proposeBlock b = some o)
      (body : s.body = o.body) (justify : s.justify = o.justify) (frame : s.view = r.view)
      (store : StoreReach s.hash r.blocks) (source : ∀ tc, r.highTc = some tc → P tc)
  | authored (a : AuthoringIn) (j : Option TcHead) (stored : requestAuthoring a = some j)
      (d : AuthoredIn) (taken : d.authoring = some j) (origin : d.originView = a.view)
      (b : BlockIn) (o : BlockOut) (decided : onPayloadAuthored d = some (b.body, b.justify))
      (blocked : proposeBlock b = some o)
      (body : s.body = o.body) (justify : s.justify = o.justify) (frame : s.view = d.view)
      (st : St) (reach : Reach st) (w : WitnessIn) (calls : witnessCalls w st = true)
      (view : a.view = st.view) (high : a.highTc = st.highTc)
      (source : ∀ tc, a.highTc = some tc → P tc)
  | resend (r : ResendIn) (me : Me) (decided : resendRecorded r = some (me, s.body, s.justify))
      (frame : s.view = r.view) (store : StoreReach s.hash r.blocks)
      (rule : ∀ rec, r.recorded = some rec → Rule P rec.view rec.justify rec.blockHash)

/-- `SentDerived` discharges `Sent`'s `keyed` and `gate`. -/
theorem SentDerived.sent {P : TcHead → Prop} {s : SendIn} (sent : SentDerived P s) : Sent P s := by
  cases sent with
  | propose p b o decided blocked body justify frame store source =>
    exact .propose p b o decided blocked body justify frame (storeReach_keyed store) source
  | repropose r b o decided blocked body justify frame store source =>
    exact .repropose r b o decided blocked body justify frame (storeReach_keyed store) source
  | authored a j stored d taken origin b o decided blocked body justify frame st reach w calls view high
      source =>
    exact .authored a j stored d taken origin b o decided blocked body justify frame
      (authored_gate stored taken decided) source
  | resend r me decided frame store rule =>
    exact .resend r me decided frame (storeReach_keyed store) rule

/-- **The rule for own proposals**, with `keyed` and `gate` derived. -/
theorem own_rule_derived {P : TcHead → Prop} {s : SendIn} (sent : SentDerived P s) {v : UInt64}
    {j : Option TcHead} {bh : Nat} (acc : (sendProposal s).accepts = some (v, j, bh)) : Rule P v j bh :=
  own_rule sent.sent acc

/-- The held own proposal, with `keyed` and `gate` derived. -/
theorem own_held_derived {P : TcHead → Prop} {s : SendIn} (sent : SentDerived P s) {v : UInt64}
    {j : Option TcHead} {bh : Nat} (acc : (sendProposal s).accepts = some (v, j, bh)) (pos : v ≠ 0) :
    ∃ tc, j = some tc ∧ tc.view.toNat + 1 = v.toNat ∧ P tc ∧
      ∀ q, tc.high = some q → (accept v j bh).bh = q.fields.value.blockHash ∧
        (accept v j bh).expected = some q.fields.value.result :=
  own_held sent.sent acc pos

variable {C : Committee} {H : History C}

/-- **Justified, own proposal**, with `keyed` and `gate` derived. -/
theorem own_justified_derived {s : SendIn} (sent : SentDerived (SoundHead H) s) {v : UInt64}
    {j : Option TcHead} {bh : Nat} (acc : (sendProposal s).accepts = some (v, j, bh)) {w : Nat}
    (view : v.toNat = w + 1) {pi : CompiledSigningProgram.PrepareInput} {me : Nat}
    {cv : PrepareReservation.Vote} (chosen : CompiledSigningProgram.preparePrefix pi = some (me, cv))
    {lock : Option QC} (held : pi.proposal = some ((accept v j bh).view, (accept v j bh).bh))
    (certified : pi.certified = certifiedResults (some (accept v j bh)) lock) :
    ∃ tc : HonestTimeoutCert H w, ∀ u y, tc.high = some (u, y) → cv.value = y :=
  own_justified sent.sent acc view chosen held certified

/-- `Accepted` with the own case over `SentDerived`. -/
inductive AcceptedDerived (D : Digests H) (Q : QcContract C H) (T : TcContract C H Q) : Held → Prop where
  /-- A received proposal: the hypotheses of `CompiledJustify.justified_general`. -/
  | received {p : ProposalIn} {h : Held} (acc : onProposalAccepts p = some h) (t : Tc)
      (head : p.justify = some t.head) (c : Cache) (covered : Covered (Good D) c) (i : TcCall)
      (digest : i.digest = D.digest (.tc t))
      (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
      (full : i.full = true → T.ok t = true) (withHigh : i.withHigh = true → T.okHigh t = true)
      (observed : (verifyTcCached i c).1 = p.verified) (core : p.height = D.height)
      (witness : WitnessCall D T p (verifyTcCached i c).2) : AcceptedDerived D Q T h
  /-- An own proposal: `SentDerived` with sound sources. -/
  | own {s : SendIn} (sent : SentDerived (SoundHead H) s) {v : UInt64} {j : Option TcHead} {bh : Nat}
      (acc : (sendProposal s).accepts = some (v, j, bh)) : AcceptedDerived D Q T (accept v j bh)

  /-- A fresh override, authenticated for both original and repeat sends. -/
  | fresh {s : SendIn} {v : UInt64} {tc : TcHead} {a : Exclusion} {bh : Nat}
      (sent : OverrideSent H v tc a)
      (acc : (sendProposal s).accepts = some (v, some tc, bh)) :
      AcceptedDerived D Q T (accept v (required (some tc) (some a)) bh)

theorem AcceptedDerived.accepted {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {h : Held}
    (a : AcceptedDerived D Q T h) : Accepted D Q T h := by
  cases a with
  | received acc t head c covered i digest high full withHigh observed core witness =>
    exact .received acc t head c covered i digest high full withHigh observed core witness
  | own sent acc => exact .own sent.sent acc
  | fresh sent acc => exact .fresh sent acc

/-- **Justified, received or own**, with `keyed` and `gate` derived. -/
theorem prepare_justified_derived {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {h : Held}
    (a : AcceptedDerived D Q T h) {w : Nat} (view : h.view.toNat = w + 1)
    {pi : CompiledSigningProgram.PrepareInput} {me : Nat} {cv : PrepareReservation.Vote}
    (chosen : CompiledSigningProgram.preparePrefix pi = some (me, cv)) {lock : Option QC}
    (held : pi.proposal = some (h.view, h.bh)) (certified : pi.certified = certifiedResults (some h) lock) :
    ∃ tc : HonestTimeoutCert H w, ∀ u y, tc.high = some (u, y) → cv.value = y ∨ HonestOverride H w u y.blockHash :=
  prepare_justified a.accepted view chosen held certified

/-- **`HonestMemberRules.justified` for one Prepare event**, with `keyed` and `gate` derived. -/
theorem justified_event_derived {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {h : Held}
    (a : AcceptedDerived D Q T h) {w : Nat} {x : Value} (view : h.view.toNat = w + 1)
    {pi : CompiledSigningProgram.PrepareInput} {me : Nat} {cv : PrepareReservation.Vote}
    (chosen : CompiledSigningProgram.preparePrefix pi = some (me, cv)) {lock : Option QC}
    (held : pi.proposal = some (h.view, h.bh)) (certified : pi.certified = certifiedResults (some h) lock)
    (value : cv.value = x) {p t : Nat} (ev : H.events p t = .prepare (w + 1) x) :
    ∃ tc : HonestTimeoutCert H w, ∀ u y, tc.high = some (u, y) → x = y ∨ HonestOverride H w u y.blockHash :=
  justified_event a.accepted view chosen held certified value ev

/-! ## Four validators: a fresh build at view 1 -/

namespace Witness

open CompiledJustify.Example (C4)
open CompiledBuildState.Example (s0 s1 s2 s3 s4 p r bi w a reach4 calls4)

/-- Time out of view 0 without a lock, then prepare `(40, 41)` at view 1. -/
def H2 : History C4 :=
  ⟨fun _ t => if t = 0 then .timeout 0 none else .prepare 1 ⟨40, 41⟩⟩

/-- The TC of view 0 from keys 0, 1, 2, none reporting a PrepareQC
(`CompiledBuildState.Example.tcNoLock`). -/
def tN : Tc := ⟨CompiledBuildState.Example.tcNoLock, fun p => decide (p < 3), fun _ => none⟩

def tNCert : HonestTimeoutCert H2 0 where
  signers := ⟨fun p => decide (p < 3), by decide⟩
  reported := fun _ => none
  high := none
  signed := fun _ _ _ => ⟨0, rfl⟩
  bounded := fun _ _ _ => by decide
  upper := fun _ _ _ => Nat.le_refl _
  attained := ⟨0, ⟨by decide, rfl⟩, rfl, by decide⟩
  checked := fun _ _ hh => by cases hh

theorem tN_sound : TcSound H2 tN := ⟨tNCert, rfl⟩

/-- A QC contract whose verifier accepts nothing. -/
def Q2 : QcContract C4 H2 where
  dom := fun _ => ⟨0, 0, 0⟩
  agg := fun _ _ _ => false
  log := fun _ _ => none
  reached := fun _ _ _ => False
  origin := fun _ => by intro _ _ _ _ seen; exact seen.elim
  recorded := fun _ => by intro _ _ _ _ logged; simp at logged
  packet := fun _ => RouteOrigin.Witness.packetA
  ok := fun _ => false
  packet_qc := fun _ ok => by simp at ok
  verify := fun _ ok => by simp at ok
  seen := fun _ ok => by simp at ok

/-- A TC contract whose verifiers accept nothing (`tN` is formed locally). -/
def T2 : TcContract C4 H2 Q2 where
  ok := fun _ => false
  okHigh := fun _ => false
  quorum := fun _ any => by simp at any
  bounded := fun _ any => by simp at any
  upper := fun _ any => by simp at any
  attained := fun _ any => by simp at any
  highKind := fun _ _ any => by simp at any
  highHeight := fun _ _ any => by simp at any
  highOk := fun _ _ ok => by simp at ok
  tlog := fun _ _ => none
  timeoutOrigin := fun _ any => by simp at any
  timeoutRecorded := fun _ _ _ _ logged => by simp at logged

/-- Digests of height 5 that never bind a sound and an unsound certificate together and
commit to the height. -/
noncomputable def D2 : Digests H2 := classicalDigests H2 5

/-- `enter_height`'s reset, then `try_form_tc` → `on_verified_tc(tN)`. -/
theorem tN_writes : Writes D2 Q2 T2 none (some tN) :=
  .step (.step (.refl none) (.reset none)) (.verified none tN (.formTc tN_sound))

theorem highTc_tN : HighTcSound H2 (some tN) := highTc_sound tN_writes

/-- The build-state run reads the same `Core.high_tc`. -/
theorem s4_highTc : s4.highTc = (some tN).map Tc.head := rfl

/-- `on_payload_authored(0, body 40)` for the template `request_authoring` stored at view 1. -/
def d2 : AuthoredIn := ⟨false, some OwnProposalWitness.me, true, false, false, some 0, 0,
  some (some tN.head), false, 5, 5, 1, 1, false, false, false, true, false, 0, 40, none⟩

def b2 : BlockIn := ⟨some OwnProposalWitness.me, 40, some tN.head, fun x => x, 1, true⟩

def o2 : BlockOut := ⟨OwnProposalWitness.me, 40, some tN.head, some ⟨1, 40, some tN.head⟩⟩

/-- `send_proposal(me, body 40, Some(tN))` signs freshly; nothing is held at view 1 yet. -/
def send2 : SendIn := ⟨40, some tN.head, fun x => x, none, some 9, 1, none⟩

theorem send2_accepts : (sendProposal send2).accepts = some (1, some tN.head, 40) := rfl

/-- **`gate` derived.** The fresh path's `Sent` from the run `reach4`: no `gate` premise. -/
theorem send2_sent : SentDerived (SoundHead H2) send2 :=
  .authored a (some tN.head) rfl d2 rfl rfl b2 o2 rfl rfl rfl rfl rfl s4 reach4 w calls4 rfl rfl
    (soundHead_of highTc_tN)

theorem held2 : accept 1 (some tN.head) 40 = ⟨1, 40, none⟩ := rfl

/-- `try_prepare` at view 1 after timing out of view 0 without a Prepare there. -/
def pi2 : CompiledSigningProgram.PrepareInput :=
  ⟨1, some 0, none, none, some 0, true, false, some (1, 40), fun _ => true, fun _ => some 41,
   certifiedResults (some (accept 1 (some tN.head) 40)) none, fun _ => true, 1, none, 0⟩

theorem pi2_prepares : CompiledSigningProgram.preparePrefix pi2 = some (0, ⟨1, ⟨40, 41⟩⟩) := rfl

/-- **The instance.** Key 1's Prepare of `(40, 41)` at view 1 (`H2.events 1 1`) for its own
fresh block is justified, with `keyed` not needed and `gate` derived from the build run. -/
theorem fresh_justified :
    ∃ tc : HonestTimeoutCert H2 0, ∀ u y, tc.high = some (u, y) → (⟨40, 41⟩ : Value) = y :=
  own_justified_derived send2_sent send2_accepts (w := 0) rfl pi2_prepares (lock := none) rfl rfl

/-- The re-proposal path of `OwnProposalWitness` with `keyed` derived: block 7's body `70` is
put by `on_body` under `70 / 10`. -/
def store1 : CompiledBuildStateProgram.Store :=
  onBody ⟨true, false, true, false, false⟩ OwnProposalWitness.hash 70 emptyStore

theorem store1_reach : StoreReach OwnProposalWitness.hash store1 := .step .blank (.body _ _ _)

theorem store1_eq : store1 = OwnProposalWitness.blocks := by
  funext k
  by_cases hk : k = 7
  · subst hk
    rfl
  · simp [store1, onBody, wantedBodyHash, putBody, emptyStore, OwnProposalWitness.hash,
      OwnProposalWitness.blocks, hk]

theorem s1_sent_derived : SentDerived (SoundHead OwnProposalWitness.H1) OwnProposalWitness.s1 :=
  .propose OwnProposalWitness.p1 OwnProposalWitness.b1 OwnProposalWitness.o1 OwnProposalWitness.p1_decides
    OwnProposalWitness.b1_blocks rfl rfl rfl
    (show StoreReach OwnProposalWitness.hash OwnProposalWitness.blocks from store1_eq ▸ store1_reach)
    (soundHead_of OwnProposalWitness.highTc_t0)

theorem leader_justified_derived :
    ∃ tc : HonestTimeoutCert OwnProposalWitness.H1 0, ∀ u y, tc.high = some (u, y) → (⟨7, 8⟩ : Value) = y :=
  own_justified_derived s1_sent_derived OwnProposalWitness.s1_accepts (w := 0) rfl
    OwnProposalWitness.pi1_prepares (lock := none) rfl rfl

end Witness

end Sumeragi.OwnProposalGate
