import Sumeragi.Safety

/-!
# Agreement from honest-member certificates

`Safety` counts a certificate from every member of an exact quorum, faulty ones
included, and `HonestRules.learned`/`justified` produce such certificates. A
node that verifies a real aggregate learns only about the honest members: a
faulty key's signature need not correspond to any event of its history. This
module states the certificates and signing rules from the honest members only
and proves agreement from them.

`HonestTimeoutCert` mirrors what `Verifier::verify_tc_inner` and
`TimeoutCert::max_hq` (`crates/iroha_sumeragi/src/crypto.rs`, `message.rs`)
check. The signer entries `(signer, hq)` are data in the certificate, so the
range check `hq ≤ view` and the maximum are computed over every entry, faulty
ones included; only the aggregate signature attributes an entry to its
signer's history, and only for honest signers. Accordingly `signed`, `bounded`
and `upper` are required of honest signers only (`bounded` and `upper` are
checked by Rust for every entry, so this is weaker than the code). The member
whose `hq` equals the attached PrepareQC's view may be faulty; `attained`
therefore records that some signer's reported view is the attached view and
is within the TC view, which `verify_tc_inner` gives for every entry
(`HqAboveView`) and for the maximum (`max_hq`, `HighQcMismatch`). The attached
PrepareQC is verified, so `checked` gives an honest-member PrepareQC.

Agreement (`honestAgreement`) is proved by padding: the faulty members of
`pad h` have every event, honest histories are unchanged, a certificate of
`pad h` is exactly an honest-member certificate of `h` (`certified_pad_iff`),
and `HonestMemberRules h` gives `HonestRules (pad h)`. `Sumeragi.agreement`
then applies to `pad h`. Faulty histories are never used by the
quorum-intersection argument except through `Certified`, so padding them with
every event changes no honest obligation.
-/

namespace Sumeragi

variable {C : Committee} {H : History C} {v w : Nat} {x y : Value}

/-- Every honest member of one exact quorum has the event in its history. -/
def HonestCertified (H : History C) (e : Event) : Prop :=
  ∃ Q : Quorum C, ∀ p ∈ Q, C.Honest p → ∃ t, H.events p t = e

/-- A PrepareQC known from its honest members. -/
abbrev HonestPrepareQC (H : History C) (v : Nat) (x : Value) : Prop := HonestCertified H (.prepare v x)

/-- A CommitQC known from its honest members. -/
abbrev HonestCommitQC (H : History C) (v : Nat) (x : Value) : Prop := HonestCertified H (.commit v x)

theorem HonestCertified.of_certified {e : Event} (cert : Certified H e) : HonestCertified H e := by
  obtain ⟨Q, signed⟩ := cert
  exact ⟨Q, fun p m _ => signed p m⟩

/-- A TC at view `w` as a real verifier establishes it. Facts about the
certificate's own entries hold of every signer; facts about histories hold of
honest signers only. -/
structure HonestTimeoutCert (H : History C) (w : Nat) where
  signers : Quorum C
  reported : Nat → Option Nat
  high : Option (Nat × Value)
  signed : ∀ p ∈ signers, C.Honest p → ∃ t, H.events p t = .timeout w (reported p)
  bounded : ∀ p ∈ signers, C.Honest p → Signer.rank (reported p) ≤ w + 1
  upper : ∀ p ∈ signers, C.Honest p → Signer.rank (reported p) ≤ Signer.rank (high.map Prod.fst)
  attained : ∃ p ∈ signers, Signer.rank (high.map Prod.fst) = Signer.rank (reported p) ∧
    Signer.rank (reported p) ≤ w + 1
  checked : ∀ v x, high = some (v, x) → HonestPrepareQC H v x

/-- Both TCs may have different signer sets. The witness preserves the
same view bounds and block comparison as the full-history witness. -/
def HonestOverride (H : History C) (e u b : Nat) : Prop :=
  ∃ z ≤ e, u ≤ z ∧ ∃ a : HonestTimeoutCert H z,
    a.high.map (fun q => q.2.blockHash) ≠ some b

/-- `HonestRules` with honest-member certificates. -/
structure HonestMemberRules (H : History C) : Prop where
  signing : ∀ p, C.Honest p → Signer.Follows (H.events p)
  learned : ∀ p, C.Honest p → ∀ t v x, H.events p t = .learn v x → HonestPrepareQC H v x
  justified : ∀ p, C.Honest p → ∀ t w x, H.events p t = .prepare (w+1) x →
    ∃ tc : HonestTimeoutCert H w, ∀ u y, tc.high = some (u, y) →
      x = y ∨ HonestOverride H w u y.blockHash

def TimeoutCert.honest (tc : TimeoutCert H w) : HonestTimeoutCert H w where
  signers := tc.signers
  reported := tc.reported
  high := tc.high
  signed p m _ := tc.signed p m
  bounded p m _ := tc.bounded p m
  upper p m _ := tc.upper p m
  attained := by
    obtain ⟨p, m, same⟩ := tc.attained
    exact ⟨p, m, same, tc.bounded p m⟩
  checked v x high := HonestCertified.of_certified (tc.checked v x high)

/-- Restrict both the justification and any override to honest members. -/
theorem HonestRules.honestMember (rules : HonestRules H) : HonestMemberRules H where
  signing := rules.signing
  learned p honest t v x ev := HonestCertified.of_certified (rules.learned p honest t v x ev)
  justified p honest t w x ev := by
    obtain ⟨tc, binds⟩ := rules.justified p honest t w x ev
    refine ⟨tc.honest, fun u y high => ?_⟩
    rcases binds u y high with eq | ⟨a, upper, lower, other⟩
    · exact Or.inl eq
    · exact Or.inr ⟨a.view, upper, lower, a.tc.honest, other⟩

/-! ## Padding faulty histories -/

/-- Diagonal enumeration of pairs: `(0,0), (1,0), (0,1), (2,0), (1,1), …`. -/
def unpair : Nat → Nat × Nat
  | 0 => (0, 0)
  | n + 1 =>
    match unpair n with
    | (0, b) => (b + 1, 0)
    | (a + 1, b) => (a, b + 1)

private theorem unpair_diag (s : Nat) : ∀ b, b ≤ s → ∃ n, unpair n = (s - b, b) := by
  induction s with
  | zero =>
    intro b le
    obtain rfl : b = 0 := by omega
    exact ⟨0, rfl⟩
  | succ s ih =>
    intro b
    induction b with
    | zero =>
      intro _
      obtain ⟨n, hn⟩ := ih s (Nat.le_refl s)
      refine ⟨n + 1, ?_⟩
      rw [Nat.sub_self] at hn
      simp only [unpair, hn, Nat.sub_zero]
    | succ b ihb =>
      intro le
      obtain ⟨n, hn⟩ := ihb (by omega)
      have split : s + 1 - b = (s - b) + 1 := by omega
      rw [split] at hn
      refine ⟨n + 1, ?_⟩
      have goal : s + 1 - (b + 1) = s - b := by omega
      rw [goal]
      simp only [unpair, hn]

theorem unpair_onto (a b : Nat) : ∃ n, unpair n = (a, b) := by
  obtain ⟨n, hn⟩ := unpair_diag (a + b) b (by omega)
  rw [show a + b - b = a by omega] at hn
  exact ⟨n, hn⟩

/-- An enumeration of all events. -/
def anyEvent (n : Nat) : Event :=
  match (unpair n).1 with
  | 0 => .idle
  | 1 => .learn (unpair (unpair n).2).1 ⟨(unpair (unpair (unpair n).2).2).1, (unpair (unpair (unpair n).2).2).2⟩
  | 2 => .prepare (unpair (unpair n).2).1 ⟨(unpair (unpair (unpair n).2).2).1, (unpair (unpair (unpair n).2).2).2⟩
  | 3 => .commit (unpair (unpair n).2).1 ⟨(unpair (unpair (unpair n).2).2).1, (unpair (unpair (unpair n).2).2).2⟩
  | _ => .timeout (unpair (unpair n).2).1
    (match (unpair (unpair n).2).2 with
     | 0 => none
     | k + 1 => some k)

private theorem anyValue (tag view : Nat) (x : Value) :
    ∃ n, (unpair n).1 = tag ∧ (unpair (unpair n).2).1 = view ∧
      (unpair (unpair (unpair n).2).2).1 = x.blockHash ∧ (unpair (unpair (unpair n).2).2).2 = x.result := by
  obtain ⟨r, hr⟩ := unpair_onto x.blockHash x.result
  obtain ⟨rest, hrest⟩ := unpair_onto view r
  obtain ⟨n, hn⟩ := unpair_onto tag rest
  exact ⟨n, by rw [hn], by rw [hn, hrest], by rw [hn, hrest, hr], by rw [hn, hrest, hr]⟩

theorem anyEvent_onto (e : Event) : ∃ n, anyEvent n = e := by
  cases e with
  | idle =>
    obtain ⟨n, hn⟩ := unpair_onto 0 0
    exact ⟨n, by simp [anyEvent, hn]⟩
  | learn view x =>
    obtain ⟨n, tag, hv, hb, hr⟩ := anyValue 1 view x
    exact ⟨n, by simp only [anyEvent, tag, hv, hb, hr]⟩
  | prepare view x =>
    obtain ⟨n, tag, hv, hb, hr⟩ := anyValue 2 view x
    exact ⟨n, by simp only [anyEvent, tag, hv, hb, hr]⟩
  | commit view x =>
    obtain ⟨n, tag, hv, hb, hr⟩ := anyValue 3 view x
    exact ⟨n, by simp only [anyEvent, tag, hv, hb, hr]⟩
  | timeout view reported =>
    cases reported with
    | none =>
      obtain ⟨rest, hrest⟩ := unpair_onto view 0
      obtain ⟨n, hn⟩ := unpair_onto 4 rest
      exact ⟨n, by simp only [anyEvent, hn, hrest]⟩
    | some k =>
      obtain ⟨rest, hrest⟩ := unpair_onto view (k + 1)
      obtain ⟨n, hn⟩ := unpair_onto 4 rest
      exact ⟨n, by simp only [anyEvent, hn, hrest]⟩

/-- Honest histories as in `H`; every faulty member has every event. -/
def pad (H : History C) : History C :=
  ⟨fun p t => if C.faulty p then anyEvent t else H.events p t⟩

theorem pad_honest {p : Nat} (honest : C.Honest p) : (pad H).events p = H.events p := by
  funext t
  show (if C.faulty p then anyEvent t else H.events p t) = H.events p t
  rw [show C.faulty p = false from honest]
  exact if_neg (by decide)

theorem pad_faulty {p : Nat} (faulty : C.faulty p = true) (e : Event) : ∃ t, (pad H).events p t = e := by
  obtain ⟨t, ht⟩ := anyEvent_onto e
  refine ⟨t, ?_⟩
  show (if C.faulty p then anyEvent t else H.events p t) = e
  rw [faulty, if_pos rfl, ht]

/-- A certificate of the padded history is exactly an honest-member
certificate of the original one. -/
theorem certified_pad_iff {e : Event} : Certified (pad H) e ↔ HonestCertified H e := by
  constructor
  · rintro ⟨Q, signed⟩
    refine ⟨Q, fun p m honest => ?_⟩
    obtain ⟨t, ht⟩ := signed p m
    exact ⟨t, by rw [← pad_honest honest]; exact ht⟩
  · rintro ⟨Q, signed⟩
    refine ⟨Q, fun p m => ?_⟩
    cases hf : C.faulty p with
    | true => exact pad_faulty hf e
    | false =>
      obtain ⟨t, ht⟩ := signed p m hf
      exact ⟨t, by rw [pad_honest hf]; exact ht⟩

/-- A real TC gives a TC of the padded history with the same attachment.
Faulty signers report the attached view. -/
def HonestTimeoutCert.pad (tc : HonestTimeoutCert H w) : TimeoutCert (pad H) w where
  signers := tc.signers
  reported p := if C.faulty p then tc.high.map Prod.fst else tc.reported p
  high := tc.high
  signed p m := by
    cases hf : C.faulty p with
    | true => exact pad_faulty hf _
    | false =>
      obtain ⟨t, ht⟩ := tc.signed p m hf
      exact ⟨t, by rw [pad_honest hf, if_neg (by simp)]; exact ht⟩
  bounded p m := by
    cases hf : C.faulty p with
    | true =>
      rw [if_pos rfl]
      obtain ⟨q, _, same, within⟩ := tc.attained
      rw [same]
      exact within
    | false =>
      rw [if_neg (by simp)]
      exact tc.bounded p m hf
  upper p m := by
    cases hf : C.faulty p with
    | true =>
      rw [if_pos rfl]
      exact Nat.le_refl _
    | false =>
      rw [if_neg (by simp)]
      exact tc.upper p m hf
  attained := by
    obtain ⟨q, m, same, _⟩ := tc.attained
    refine ⟨q, m, ?_⟩
    cases hf : C.faulty q with
    | true => rw [if_pos rfl]
    | false =>
      rw [if_neg (by simp)]
      exact same
  checked v x high := certified_pad_iff.mpr (tc.checked v x high)

/-- Padding the two TCs keeps their original high attachments and views. -/
theorem HonestMemberRules.pad (rules : HonestMemberRules H) : HonestRules (pad H) where
  signing p honest := by
    rw [pad_honest honest]
    exact rules.signing p honest
  learned p honest t v x ev :=
    certified_pad_iff.mpr (rules.learned p honest t v x (by rw [pad_honest honest] at ev; exact ev))
  justified p honest t w x ev := by
    obtain ⟨tc, binds⟩ := rules.justified p honest t w x (by rw [pad_honest honest] at ev; exact ev)
    refine ⟨tc.pad, fun u y high => ?_⟩
    rcases binds u y high with eq | ⟨z, upper, lower, a, other⟩
    · exact Or.inl eq
    · exact Or.inr ⟨⟨z, a.pad⟩, upper, lower, other⟩

/-- Agreement from the honest members of two CommitQCs at one height, across
views. Faulty members' histories are arbitrary. -/
theorem honestAgreement (rules : HonestMemberRules H)
    (first : HonestCommitQC H v x) (second : HonestCommitQC H w y) : x = y :=
  agreement rules.pad (certified_pad_iff.mpr first) (certified_pad_iff.mpr second)

end Sumeragi
