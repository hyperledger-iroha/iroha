import Sumeragi.Trace
import Sumeragi.Safety

/-! Move from the two finite Core rehearsals to the unbounded-history safety theorem.
For each observed QC the signer set is its actual bitmap. Later idle slots pad the
finite history so agreement quantifies over every certificate constructible from it.
Both rehearsals use an unlocked TC for the view-zero to view-one transition. -/
namespace Sumeragi.Trace

def committee : Committee where
  members := List.range 4
  unique := by decide
  nonempty := by decide
  faulty := fun _ => false
  faultBound := by decide

def history (rows : List Row) : History committee where
  events p i := if p < 4 then (signerEvents rows p)[i]?.getD .idle else .idle

/-- Every signer indicated by this exact bitmap contributed its original share. -/
private def supports (rows : List Row) (mask : Nat) (event : Event) : Bool :=
  decide (mask < 16 ∧ committee.members.countP mask.testBit = committee.q) &&
  committee.members.all fun p => !mask.testBit p || (signerEvents rows p).contains event

private theorem shares {rows : List Row} {mask : Nat} {event : Event}
    (yes : supports rows mask event = true) :
    ∃ q : Quorum committee, q.bitmap = mask.testBit ∧
      ∀ p ∈ q, ∃ t, (history rows).events p t = event := by
  obtain ⟨size, signers⟩ := Bool.and_eq_true_iff.mp yes
  let q : Quorum committee := ⟨mask.testBit, (of_decide_eq_true size).2⟩
  refine ⟨q, rfl, fun p hp => ?_⟩
  have present := List.all_eq_true.mp signers p hp.1
  have signed : mask.testBit p = true := hp.2
  simp only [signed, Bool.not_true, Bool.false_or, List.contains_iff_mem] at present
  obtain ⟨t, original⟩ := List.mem_iff_getElem?.mp present
  exact ⟨t, by simp [history, List.mem_range.mp hp.1, original]⟩

/-- Read the signer mask from the unlocked TC actually observed by this voter. -/
private def timeoutMask (holder : Nat) (row : Row) : Option Nat := do
  let .tc none reports := row.action | none
  guard (row.member == holder && row.view == 0 && row.height == 1)
  guard (reports.all fun (p, high) => p < 4 && high.isNone)
  return reports.foldl (fun mask entry => mask ||| (1 <<< entry.1)) 0

private def hasFreshTC (rows : List Row) (holder : Nat) :=
  rows.any fun row => (timeoutMask holder row).any fun mask => supports rows mask (.timeout 0 none)

/-- Check the certificate justifications required of the two first-height scenarios. -/
def evidence (rows : List Row) : Bool :=
  rows.all fun r => match r.action with
    | .prepare _ => r.view == 0 || (r.view == 1 && hasFreshTC rows r.member)
    | .learn x mask => supports rows mask (.prepare r.view x)
    | .install x mask => supports rows mask (.commit r.view x)
    | _ => true

private theorem origin {rows : List Row} {p t : Nat} {e : Event} (used : e ≠ .idle)
    (he : (history rows).events p t = e) :
    ∃ r ∈ rows, r.signature = some e := by
  by_cases member : p < 4
  · simp only [history, member, if_true] at he
    cases h : (signerEvents rows p)[t]? with
    | none => simp_all
    | some a =>
      have eq : a = e := by simpa [h] using he
      subst a
      obtain ⟨r, hr, hr'⟩ := List.mem_filterMap.mp (List.mem_of_getElem? h)
      exact ⟨r, hr, by split at hr' <;> simp_all⟩
  · simp_all [history]

private theorem emptyTC {rows : List Row} {holder : Nat}
    (yes : hasFreshTC rows holder = true) :
    ∃ tc : TimeoutCert (history rows) 0, tc.high = none := by
  obtain ⟨r, _, observed⟩ := List.any_eq_true.mp yes
  cases mask : timeoutMask holder r with
  | none => simp [mask] at observed
  | some m =>
    have supported : supports rows m (.timeout 0 none) = true := by simpa [mask] using observed
    obtain ⟨q, _, signed⟩ := shares supported
    obtain ⟨p, hp, _⟩ := q.honestSigner
    exact ⟨⟨q, fun _ => none, none, signed, by simp [Signer.rank],
    by simp, ⟨p, hp, rfl⟩, by simp⟩, rfl⟩

/-- Combine the finite signing guard check with the actual QC and TC evidence. -/
theorem rulesOfEvidence {rows : List Row}
    (follows : ∀ p < 4, Signer.Follows (fun i => (signerEvents rows p)[i]?.getD .idle))
    (yes : evidence rows = true) : HonestRules (history rows) := by
  have each := List.all_eq_true.mp yes
  constructor
  · intro p _
    by_cases hp : p < 4
    · simpa [history, hp] using follows p hp
    · simp [history, hp, Signer.Follows, Signer.Allowed]
  · intro p _ t v x learned
    obtain ⟨r, hr, he⟩ := origin (by simp) learned
    have cert := each r hr
    cases ha : r.action <;> simp [Row.signature, ha] at he
    obtain ⟨rfl, rfl⟩ := he
    simp only [ha] at cert
    obtain ⟨q, _, signed⟩ := shares cert
    exact ⟨q, signed⟩
  · intro p _ t w x prepared
    obtain ⟨r, hr, he⟩ := origin (by simp) prepared
    have cert := each r hr
    cases ha : r.action <;> simp [Row.signature, ha] at he
    obtain ⟨view, _⟩ := he
    have support : w + 1 = 0 ∨ (w + 1 = 1 ∧ hasFreshTC rows r.member = true) := by
      simpa only [ha, view, Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq] using cert
    have hz : w = 0 := by rcases support with h | ⟨h, _⟩ <;> omega
    subst w
    obtain ⟨tc, high⟩ := emptyTC (by simpa [ha, view] using each r hr)
    exact ⟨tc, by simp [high]⟩

/-- The actual QC bitmap on each installation yields a CommitQC in the same history. -/
theorem certifiedInstall {rows : List Row} (yes : evidence rows = true)
    {r : Row} (hr : r ∈ rows) {x : Value} {mask : Nat} (act : r.action = .install x mask) :
    ∃ q : Quorum committee, q.bitmap = mask.testBit ∧
      ∀ p ∈ q, ∃ t, (history rows).events p t = .commit r.view x := by
  apply shares
  simpa only [act] using List.all_eq_true.mp yes r hr

/-- The executable entry point checks chronology, bounded installation, the durable
signing guards, and evidence for the history interpreted by the agreement theorem. -/
private def withEvidence (rows : List Row) (outcome : Except Failure Unit) : Except Failure Unit :=
  match outcome with
  | .error e => .error e
  | .ok () => if evidence rows then .ok () else .error .justification

def verify (rows : List Row) := withEvidence rows (check rows)

def verifySilent (silent : Nat) (rows : List Row) := withEvidence rows (checkSilent silent rows)

private theorem verified {rows outcome} (ok : withEvidence rows outcome = .ok ()) :
    outcome = .ok () ∧ evidence rows = true := by
  cases outcome <;> simp_all [withEvidence]

theorem verifiedRules {rows : List Row} (ok : verify rows = .ok ()) : HonestRules (history rows) :=
  rulesOfEvidence (fun _ hp => checkedSignerFollows (verified ok).1 hp) (verified ok).2

private theorem installedQC {rows : List Row} {p : Nat} {x : Value}
    (ev : evidence rows = true) (applied : ∃ r ∈ rows, r.installs p x) :
    CommitQC (history rows) 1 x := by
  obtain ⟨r, hr, _, _, hv, _, hx⟩ := applied
  cases ha : r.action <;> simp [Row.installedValue, ha] at hx
  rename_i y mask
  subst y
  obtain ⟨q, _, votes⟩ := certifiedInstall ev hr ha
  exact ⟨q, hv ▸ votes⟩

/-- All CommitQCs constructible from this history agree on the installed value.
Each running member installed it before the virtual-clock deadline. -/
def CertifiedProgress (rows : List Row) (live : Nat → Prop) : Prop :=
  ∃ x, (∀ p, live p → ∃ r ∈ rows, r.installs p x) ∧ CommitQC (history rows) 1 x ∧
    ∀ v y, CommitQC (history rows) v y → y = x

private theorem certifiedProgress {rows : List Row} {live : Nat → Prop}
    (rules : HonestRules (history rows)) (evidenceOK : evidence rows = true)
    (witness : ∃ p, live p) (done : ∀ p, live p → ∃ x, ∃ r ∈ rows, r.installs p x) :
    CertifiedProgress rows live := by
  obtain ⟨peer, active⟩ := witness
  obtain ⟨x, first⟩ := done peer active
  have qc := installedQC evidenceOK first
  refine ⟨x, ?_, qc, fun _ _ other => agreement rules other qc⟩
  intro p hp
  obtain ⟨y, applied⟩ := done p hp
  exact agreement rules (installedQC evidenceOK applied) qc ▸ applied

/-- Certified finality in the intact-restart rehearsal. -/
theorem verifiedFinality {rows : List Row} (ok : verify rows = .ok ()) :
    CertifiedProgress rows (· < 4) :=
  certifiedProgress (verifiedRules ok) (verified ok).2 ⟨0, by decide⟩ (checkedProgress (verified ok).1)

/-- Certified finality for all three running peers in the silent-leader rehearsal.
The silent key occurs in no event, certificate signer set or timeout report. -/
theorem verifiedSilentFinality {rows : List Row} {silent : Nat} (ok : verifySilent silent rows = .ok ()) :
    (silent < 4 ∧ ∀ row ∈ rows, row.withoutSilent silent = true) ∧
    CertifiedProgress rows (fun p => p < 4 ∧ p ≠ silent) := by
  obtain ⟨checked, ev⟩ := verified ok
  refine ⟨checkedSilence checked, certifiedProgress
    (rulesOfEvidence (fun _ hp => silentSignerFollows checked hp) ev) ev ?_
    (fun p hp => silentProgress checked p hp.1 hp.2)⟩
  by_cases h : silent = 0
  · exact ⟨1, by omega⟩
  · exact ⟨0, by omega⟩

end Sumeragi.Trace
