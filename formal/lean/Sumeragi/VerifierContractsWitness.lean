import Sumeragi.VerifierContracts

/-! # A non-degenerate instance of the compiled verifier contracts

Four validators (`CompiledJustify.Example.C4`, keys 0–3, `f = 1`, `q = 3`), a verifier at
instance and epoch context `hash0`, epoch 0, and the backend `RouteOrigin.Witness.backend`
that accepts every valid aggregate signature (`sig == aggSign ks bytes`).

* `rawQc`: a Prepare aggregate of keys 0, 1, 2 at height 5, view 3; the compiled
  `verify_qc` accepts it (`qc_ok`) and the QC contract `ok`s it (`qc_accepted`).
* `rawTc`: a TC at height 5, view 3 from keys 0, 1, 2, each reporting `hq = 3`, carrying
  `rawQc`; the compiled `verify_tc` accepts it (`tc_ok`) and the TC contract `ok`s its
  denotation (`tc_accepted`).
* `learned_witness`: `CompiledJustify.learned` on the compiled contracts, for `on_qc(rawQc,
  PqcVia::Tc)` with the lock at view 2.
* `justified_witness`: `CompiledJustify.justified` on the compiled contracts, for a
  re-proposal of `rawQc`'s block at view 4 justified by `rawTc`, verified by
  `verify_tc_cached` on an empty cache through the full `verify_tc`.

Every premise of `QcSetting` and `TcSetting` is proved for this history. -/
namespace Sumeragi.VerifierContractsWitness

open CompiledVerifierProgram CompiledTcVerifierProgram CompiledVerifier CompiledTcVerifier VerifierContracts
open CompiledJustify (Tc TcSound QcSound Digests Sound)
open CompiledJustify.Example (C4)
open RouteOrigin.Witness (aggSign backend)
open VoteAuthentication (project)

def hash0 : VotePreimage.Hash32 := Vector.replicate 32 0
def blockHash : VotePreimage.Hash32 := Vector.replicate 32 7
def result : VotePreimage.Hash32 := Vector.replicate 32 8

/-- The signed fields of the Prepare aggregate. -/
def fx : VotePreimage.Fields := ⟨.prepare, hash0, 0, hash0, 5, 3, blockHash, result⟩

/-- The value it certifies. -/
def value : Value := (project fx).value

/-- Every key timed out of view 3 reporting a PrepareQC at view 3, then prepared `value` at
view 3. -/
def H : History C4 := ⟨fun _ t => if t = 0 then .timeout 3 (some 3) else .prepare 3 value⟩

/-- The verifier of every height. -/
def v0 : Verifier := ⟨hash0, 0, hash0, [0, 1, 2, 3]⟩

/-- Keys 0, 1, 2 signed `fx`; the bitmap `0b0000_0111`. -/
def rawQc : Qc := ⟨fx, [7], aggSign [0, 1, 2] (VotePreimage.encode fx)⟩

/-- Each key's signing of `fx`. -/
def log : VoteAuthentication.Log := fun key t => if key < 4 ∧ t = 1 then some (fx, 0) else none

/-- The receiver reached aggregate verifications over `fx` only. -/
def reached : RouteOrigin.Reached := fun ks bytes sig =>
  sig = aggSign ks bytes ∧ bytes = VotePreimage.encode fx

theorem origin (h : UInt64) : RouteOrigin.HonestOrigin C4 (domain v0 h) backend log reached := by
  intro ks f sig _ seen _ key _ member _
  obtain ⟨_, same⟩ := seen
  obtain rfl := VotePreimage.encode_eq_iff.mp same
  have small : key < 4 := by
    simp only [C4, List.mem_cons, List.mem_nil_iff, or_false] at member
    omega
  exact ⟨1, 0, by simp [log, small]⟩

theorem recorded (h : UInt64) : VoteAuthentication.Recorded H (domain v0 h) log := by
  intro key t f sig logged _
  by_cases ht : key < 4 ∧ t = 1
  · simp only [log, ht, and_self, if_true, Option.some.injEq, Prod.mk.injEq] at logged
    obtain ⟨rfl, _⟩ := logged
    obtain ⟨_, rfl⟩ := ht
    rfl
  · simp [log, ht] at logged

/-- The QC setting. -/
def S : QcSetting C4 H where
  ctx := fun _ => v0
  members := fun _ => rfl
  bound := by decide
  agg := backend
  log := log
  reached := reached
  origin := origin
  recorded := recorded

theorem ones_rawQc : (CertificateBitmap.ones rawQc.signers).mapM (fun i => v0.members[i]?) = some [0, 1, 2] := by
  decide

/-- **The compiled `verify_qc` accepts the Prepare aggregate.** -/
theorem qc_ok : verifyQc v0 backend rawQc = .ok () := by
  refine (verifyQc_ok_iff v0 backend rawQc).mpr ⟨rfl, rfl, rfl, by decide, [0, 1, 2], ones_rawQc, rfl, ?_⟩
  show (aggSign [0, 1, 2] (VotePreimage.encode fx) == aggSign [0, 1, 2] (VotePreimage.encode fx)) = true
  exact beq_self_eq_true _

theorem keysOf_rawQc : CompiledSignerKeys.keysOf v0.members rawQc.signers = some [0, 1, 2] := by
  rw [keysOf_eq, if_pos (by decide), ones_rawQc]

theorem seen_rawQc : Seen reached v0 rawQc := by
  intro ks look
  rw [keysOf_rawQc] at look
  cases look
  rw [qcPreimage_eq]
  simp only [rawQc]
  exact ⟨rfl, rfl⟩

/-- **The QC contract accepts it.** -/
theorem qc_accepted : (qcContract S).ok (toQC rawQc) = true :=
  (qcContract_ok S _).mpr ⟨rawQc, rfl, qc_ok, seen_rawQc⟩

/-- The TC: keys 0, 1, 2 at view 3, each reporting `hq = 3` and the empty load of four members
(one zero byte), carrying `rawQc`. -/
def entries : List TcEntry := [⟨0, some 3, [0]⟩, ⟨1, some 3, [0]⟩, ⟨2, some 3, [0]⟩]

/-- `tmo_preimage`'s bytes, as far as this witness distinguishes them. -/
def tmo (a : TmoArgs) : List UInt8 := if (a.view, a.hq) = ((3 : UInt64), some (3 : UInt64)) then [1] else [0]

/-- The canonical multi-aggregate of a group list. -/
def multiSign (groups : List (List Nat × List UInt8)) : Nat :=
  (groups.map fun g => aggSign g.1 g.2).foldl (· + ·) 0

/-- Accepts every valid multi-aggregate. -/
def multi : MultiAggregate := fun groups sig => sig == multiSign groups

/-- The groups `verify_tc_inner` passes to `verify_aggregate_multi`. -/
def groups0 : List (List Nat × List UInt8) := [([0, 1, 2], [1])]

def rawTc : CompiledTcVerifierProgram.TimeoutCert :=
  ⟨hash0, 0, hash0, 5, 3, entries, multiSign groups0, some rawQc⟩

theorem scan_rawTc : scan v0.members rawTc.view none [] rawTc.entries = .ok [((some 3, [0]), [0, 1, 2])] := by
  rfl

theorem groups_rawTc : tmoGroups tmo rawTc [((some 3, [0]), [0, 1, 2])] = groups0 := by
  rfl

theorem highCheck_rawTc : highCheck v0 backend rawTc true = .ok () := by
  unfold highCheck
  have hm : maxHq rawTc.entries = some 3 := by rfl
  rw [hm]
  simp only [rawTc]
  rw [if_neg (by simp [rawQc, fx, epochEq]), if_neg (by simp [qc_ok, isOk])]

/-- **The compiled `verify_tc` accepts the TC.** -/
theorem tc_ok : verifyTcInner v0 backend multi tmo rawTc true = .ok () := by
  unfold verifyTcInner
  rw [if_neg (by simp [rawTc, v0]), if_neg (by simp [rawTc, v0, epochEq]),
    if_neg (by decide), if_neg (by decide), scan_rawTc]
  simp only [highCheck_rawTc, groups_rawTc]
  simp [multi, rawTc]

/-- The canonical denotation of the TC. -/
noncomputable def t : Tc := denote C4.members rawTc true

theorem den : Denotes C4.members rawTc t := denote_denotes C4.unique (by decide) true

/-- The multi-aggregate verification the receiver ran. -/
def treached : List (List Nat × List UInt8) → Nat → Prop := fun groups sig =>
  groups = groups0 ∧ sig = multiSign groups0

/-- Each key's timeout signing of view 3 with `hq = 3`. -/
def tlog : Nat → Nat → Option (Nat × Option Nat) := fun _ s => if s = 0 then some (3, some 3) else none

theorem timeoutOrigin : TimeoutOrigin C4 v0 5 tmo multi treached tlog := by
  intro groups sig seen _ ks a mem _ _ _ _ key _ _ _
  obtain ⟨rfl, _⟩ := seen
  simp only [groups0, List.mem_cons, List.mem_nil_iff, or_false, Prod.mk.injEq] at mem
  obtain ⟨_, bytes⟩ := mem
  by_cases hit : (a.view, a.hq) = ((3 : UInt64), some (3 : UInt64))
  · simp only [Prod.mk.injEq] at hit
    obtain ⟨hv, hh⟩ := hit
    refine ⟨0, ?_⟩
    simp [tlog, hv, hh]
  · simp [tmo, hit] at bytes

theorem timeoutRecorded : ∀ p s w r, tlog p s = some (w, r) → C4.Honest p → ∃ s', H.events p s' = .timeout w r := by
  intro p s w r logged _
  by_cases hs : s = 0
  · subst hs
    simp only [tlog, ite_true, Option.some.injEq, Prod.mk.injEq] at logged
    obtain ⟨rfl, rfl⟩ := logged
    exact ⟨0, rfl⟩
  · simp [tlog, hs] at logged

/-- The TC setting. -/
def T : TcSetting C4 H S where
  height := 5
  multi := multi
  tmo := tmo
  treached := treached
  tlog := tlog
  timeoutOrigin := timeoutOrigin
  timeoutRecorded := timeoutRecorded

theorem seenTc : SeenTc reached treached tmo v0 rawTc true := by
  refine ⟨fun g sc => ?_, fun _ qc hq => ?_⟩
  · rw [scan_rawTc] at sc
    cases sc
    rw [groups_rawTc]
    exact ⟨rfl, rfl⟩
  · simp only [rawTc, Option.some.injEq] at hq
    subst hq
    exact seen_rawQc

/-- **The TC contract accepts it.** -/
theorem tc_accepted : TcAccepts S T true t := ⟨rawTc, rfl, den, tc_ok, seenTc⟩

theorem tc_sound : TcSound H t := VerifierContracts.tc_sound S T tc_accepted

/-- Digests of height 5 that never bind a sound and an unsound certificate together and
commit to the height. -/
noncomputable def D : Digests H := CompiledJustify.classicalDigests H 5

/-! ## `learned` -/

/-- `on_qc(rawQc, PqcVia::Tc)` with the lock at view 2. -/
def tcCall : CompiledLearnProgram.QcIn := { CompiledLearn.Example.wireIn with via := .tc, qc := toQC rawQc }

theorem tcCall_changed : (CompiledLearnProgram.onQc tcCall).lock ≠ tcCall.lock := by decide

/-- **`learned` on the compiled contracts**: the lock store is an honest-member PrepareQC. -/
theorem learned_witness : HonestPrepareQC H 3 value :=
  VerifierContracts.learned S T (D := D) (.tc rfl t rfl tc_sound) tcCall_changed

/-! ## `justified` -/

def bhId : Nat := value.blockHash
def resultId : Nat := value.result

/-- A re-proposal of `rawQc`'s block at view 4 justified by the TC. -/
noncomputable def prop : CompiledJustifyProgram.ProposalIn :=
  ⟨4, some t.head, bhId, true, false, 5, true, true, false, 4, none, none, none⟩

theorem head_t : t.head = ⟨5, 3, true, some (toQC rawQc)⟩ := rfl

theorem prop_eq : prop = ⟨4, some ⟨5, 3, true, some (toQC rawQc)⟩, bhId, true, false, 5, true, true, false, 4,
    none, none, none⟩ := rfl

theorem prop_accepted : CompiledJustifyProgram.onProposalAccepts prop = some ⟨4, bhId, some resultId⟩ := by
  rw [prop_eq]
  decide

/-- `try_prepare`'s candidate for the held re-proposal. -/
def pi : CompiledSigningProgram.PrepareInput :=
  ⟨4, none, none, none, some 0, true, false, some (4, bhId), fun _ => true, fun _ => some resultId,
   CompiledJustifyProgram.certifiedResults (some ⟨4, bhId, some resultId⟩) none, fun _ => true, 1, none, 0⟩

theorem pi_prepares : CompiledSigningProgram.preparePrefix pi = some (0, ⟨4, ⟨bhId, resultId⟩⟩) := by rfl

/-- The cache of the height, empty. -/
def cache : CompiledCertCacheProgram.Cache := CompiledCertCacheProgram.reset ⟨[], [], 0⟩ 8

/-- `verify_tc_cached(rawTc)`: a miss, then the full `verify_tc`. -/
noncomputable def call : CompiledCertCacheProgram.TcCall :=
  ⟨false, 5, 5, 0, 0, D.digest (.tc t), some (D.digest (.qc (toQC rawQc))), true, false⟩

theorem call_accepts : (CompiledCertCacheProgram.verifyTcCached call cache).1 = prop.verified := by
  simp [CompiledCertCacheProgram.verifyTcCached, call, cache, CompiledCertCacheProgram.reset,
    CompiledCertCacheProgram.hit, CompiledCertCacheProgram.highCached, CompiledCertCacheProgram.contains, prop]

/-- **`justified` on the compiled contracts**: the Prepare at view 4 has an `HonestTimeoutCert`
at view 3 binding its value. -/
theorem justified_witness :
    ∃ tc : HonestTimeoutCert H 3, ∀ u y, tc.high = some (u, y) → (⟨bhId, resultId⟩ : Value) = y :=
  VerifierContracts.justified S T (D := D) (cv := ⟨4, ⟨bhId, resultId⟩⟩) (lock := none) prop_accepted rfl
    pi_prepares rfl rfl rfl (CompiledCertCache.covered_reset _ _ _) rfl rfl
    (fun _ => @decide_eq_true _ (Classical.propDecidable _) tc_accepted) (fun h => by cases h)
    call_accepts rfl

/-- The `HonestTimeoutCert` that `justified_witness` gives carries `rawQc`'s view and value. -/
theorem justified_high : ∃ tc : HonestTimeoutCert H 3, tc.high = some (3, value) := by
  obtain ⟨htc, hhigh⟩ := tc_sound
  exact ⟨htc, hhigh⟩

end Sumeragi.VerifierContractsWitness
