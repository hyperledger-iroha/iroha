import Iroha.Isi.Runtime.ChildAdmin

/-! The three child-administrator actions and the child support attestation. -/

namespace Iroha.Isi.Runtime.ChangeSets

theorem ascending_nodup : ∀ {l : List Nat}, ascending l = true → l.Nodup ∧ ∀ a, l.head? = some a → ∀ x ∈ l, a ≤ x
  | [], _ => ⟨List.nodup_nil, fun _ h => by cases h⟩
  | [a], _ => ⟨by simp, fun b h x hx => by simp at h hx; omega⟩
  | a :: b :: l, h => by
    simp only [ascending, Bool.and_eq_true, decide_eq_true_eq] at h
    obtain ⟨n, low⟩ := ascending_nodup h.2
    refine ⟨List.nodup_cons.2 ⟨?_, n⟩, ?_⟩
    · intro hm; have := low b rfl a hm; omega
    · intro c hc x hx
      simp at hc
      rcases List.mem_cons.1 hx with rfl | hx
      · omega
      · have := low b rfl x hx; omega

/-- What the certificate proves about the committed administrators. -/
theorem certificate_facts {k : Keys} {cert : Cert} {m : Admin} {height : Nat}
    (h : ∀ g ∈ certificateGuards k cert m height, g.1 = true) :
    cert.plan.root = m.root ∧ cert.plan.revision = m.policy.revision ∧
      cert.plan.policyId = k.policyId m.policy ∧ cert.plan.nonce = m.nextNonce ∧
      (cert.plan.validFrom ≤ height ∧ height < cert.plan.validUntil) ∧
      (cert.sigs.map Sig.signer).Nodup ∧ m.policy.threshold ≤ cert.sigs.length ∧
      (∀ g ∈ cert.sigs, k.signed cert.plan g = true ∧ g.signer ∈ m.policy.admins) ∧
      planOk cert.plan = true ∧ policyOk m.policy = true := by
  simp only [certificateGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
    and_true, beq_iff_eq, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true,
    List.contains_iff_mem, and_assoc] at h
  obtain ⟨_, h0, h1, h2, h3, h4, _, h5, h6, _, _, h7, _, h8, h9, h10, h11⟩ := h
  exact ⟨h1, h2, h3, h4, ⟨h5, h6⟩, (ascending_nodup h7).1, h10, fun g hg => ⟨h9 g hg, h11 g hg⟩, h8, h0⟩

/-- Authority: at least the committed threshold of distinct administrators signed this exact plan
for this root, policy revision, nonce and height interval. -/
theorem authorize_authority {c k index who cert} {w w' : World State}
    (h : (authorize c k index who cert).run w = .ok ((), w')) :
    ∃ m, w.fam.admin = some m ∧ w.fam.identity = some m.root ∧ cert.plan.root = m.root ∧
      (cert.sigs.map Sig.signer).Nodup ∧ m.policy.threshold ≤ cert.sigs.length ∧
      ∀ g ∈ cert.sigs, k.signed cert.plan g = true ∧ g.signer ∈ m.policy.admins := by
  obtain ⟨m, hm, ok, _⟩ := (authorize_ok ..).1 h
  have f := certificate_facts ok.certificate
  have id := ok.service (w.fam.admin.all (fun m => w.fam.identity == some m.root), .policy)
    (by simp [authorityGuards])
  refine ⟨m, hm, by simpa [hm] using id, f.1, f.2.2.2.2.2.1, f.2.2.2.2.2.2.1, f.2.2.2.2.2.2.2.1⟩

theorem applyAction_admin (m : Admin) (s : State) (a : Action) :
    ∃ m', (applyAction m s a).admin = some m' ∧ m'.root = m.root ∧ m'.nextNonce = m.nextNonce + 1 ∧
      (applyAction m s a).childEntry = none := by
  cases a <;> exact ⟨_, rfl, rfl, rfl, rfl⟩

/-- Every success spends the nonce and the one-shot source token and keeps the root. -/
theorem authorize_spends {c k index who cert} {w w' : World State}
    (h : (authorize c k index who cert).run w = .ok ((), w')) :
    ∃ m m', w.fam.admin = some m ∧ w'.fam.admin = some m' ∧ m'.root = m.root ∧
      m'.nextNonce = m.nextNonce + 1 ∧ cert.plan.nonce = m.nextNonce ∧ w'.fam.childEntry = none := by
  obtain ⟨m, hm, ok, rfl⟩ := (authorize_ok ..).1 h
  obtain ⟨m', h1, h2, h3, h4⟩ := applyAction_admin m w.fam cert.plan.action
  exact ⟨m, m', hm, h1, h2, h3, (certificate_facts ok.certificate).2.2.2.1, h4⟩

/-- A certificate is never accepted at a later nonce, whatever token the transaction carries. -/
theorem authorize_no_replay {c k index who cert} {w w' : World State} {m : Admin}
    (hm : w.fam.admin = some m) (spent : cert.plan.nonce < m.nextNonce) :
    (authorize c k index who cert).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨m2, hm2, ok, _⟩ := (authorize_ok ..).1 h
  rw [hm] at hm2; cases hm2
  have := (certificate_facts ok.certificate).2.2.2.1
  omega

/-! ## Variants -/

def withAction (cert : Cert) (a : Action) : Cert := { cert with plan := { cert.plan with action := a } }

def scheduleChild (c : Crypto) (k : Keys) (index : List Nat) (who : AccountId) (cert : Cert)
    (cs : ChangeSet) (prov : List Endorsement) : Prog State Unit :=
  authorize c k index who (withAction cert (.schedule cs prov))

def cancelChild (c : Crypto) (k : Keys) (index : List Nat) (who : AccountId) (cert : Cert) (id : Nat) :
    Prog State Unit := authorize c k index who (withAction cert (.cancel id))

def rotateChild (c : Crypto) (k : Keys) (index : List Nat) (who : AccountId) (cert : Cert)
    (p : AdminPolicy) : Prog State Unit := authorize c k index who (withAction cert (.rotate p))

theorem schedule_ok (c k index who cert cs prov) (w w' : World State) :
    (scheduleChild c k index who cert cs prov).run w = .ok ((), w') ↔
      ∃ m, w.fam.admin = some m ∧ Authorized c k index (withAction cert (.schedule cs prov)) m w.fam ∧
        w' = { w with fam := applyAction m w.fam (.schedule cs prov) } := authorize_ok ..

theorem cancel_ok (c k index who cert id) (w w' : World State) :
    (cancelChild c k index who cert id).run w = .ok ((), w') ↔
      ∃ m, w.fam.admin = some m ∧ Authorized c k index (withAction cert (.cancel id)) m w.fam ∧
        w' = { w with fam := applyAction m w.fam (.cancel id) } := authorize_ok ..

theorem rotate_ok (c k index who cert p) (w w' : World State) :
    (rotateChild c k index who cert p).run w = .ok ((), w') ↔
      ∃ m, w.fam.admin = some m ∧ Authorized c k index (withAction cert (.rotate p)) m w.fam ∧
        w' = { w with fam := applyAction m w.fam (.rotate p) } := authorize_ok ..

theorem schedule_within (c k index who cert cs prov) :
    (scheduleChild c k index who cert cs prov).Within Effects.tables := by
  unfold scheduleChild; exact authorize_within _ _ _ _ _
theorem cancel_within (c k index who cert id) :
    (cancelChild c k index who cert id).Within Effects.tables := by
  unfold cancelChild; exact authorize_within _ _ _ _ _
theorem rotate_within (c k index who cert p) :
    (rotateChild c k index who cert p).Within Effects.tables := by
  unfold rotateChild; exact authorize_within _ _ _ _ _

theorem schedule_authority {c k index who cert cs prov} {w w' : World State}
    (h : (scheduleChild c k index who cert cs prov).run w = .ok ((), w')) :
    ∃ m, w.fam.admin = some m ∧ w.fam.identity = some m.root ∧ cert.plan.root = m.root ∧
      (cert.sigs.map Sig.signer).Nodup ∧ m.policy.threshold ≤ cert.sigs.length ∧
      ∀ g ∈ cert.sigs, k.signed (withAction cert (.schedule cs prov)).plan g = true ∧
        g.signer ∈ m.policy.admins := by
  unfold scheduleChild at h
  exact authorize_authority h

theorem cancel_authority {c k index who cert id} {w w' : World State}
    (h : (cancelChild c k index who cert id).run w = .ok ((), w')) :
    ∃ m, w.fam.admin = some m ∧ w.fam.identity = some m.root ∧ cert.plan.root = m.root ∧
      (cert.sigs.map Sig.signer).Nodup ∧ m.policy.threshold ≤ cert.sigs.length ∧
      ∀ g ∈ cert.sigs, k.signed (withAction cert (.cancel id)).plan g = true ∧
        g.signer ∈ m.policy.admins := by
  unfold cancelChild at h
  exact authorize_authority h

theorem rotate_authority {c k index who cert p} {w w' : World State}
    (h : (rotateChild c k index who cert p).run w = .ok ((), w')) :
    ∃ m, w.fam.admin = some m ∧ w.fam.identity = some m.root ∧ cert.plan.root = m.root ∧
      (cert.sigs.map Sig.signer).Nodup ∧ m.policy.threshold ≤ cert.sigs.length ∧
      ∀ g ∈ cert.sigs, k.signed (withAction cert (.rotate p)).plan g = true ∧
        g.signer ∈ m.policy.admins := by
  unfold rotateChild at h
  exact authorize_authority h

theorem schedule_spends {c k index who cert cs prov} {w w' : World State}
    (h : (scheduleChild c k index who cert cs prov).run w = .ok ((), w')) :
    ∃ m m', w.fam.admin = some m ∧ w'.fam.admin = some m' ∧ m'.root = m.root ∧
      m'.nextNonce = m.nextNonce + 1 ∧ cert.plan.nonce = m.nextNonce ∧ w'.fam.childEntry = none := by
  unfold scheduleChild at h
  obtain ⟨m, m', a1, a2, a3, a4, a5, a6⟩ := authorize_spends h
  exact ⟨m, m', a1, a2, a3, a4, a5, a6⟩
theorem cancel_spends {c k index who cert id} {w w' : World State}
    (h : (cancelChild c k index who cert id).run w = .ok ((), w')) :
    ∃ m m', w.fam.admin = some m ∧ w'.fam.admin = some m' ∧ m'.root = m.root ∧
      m'.nextNonce = m.nextNonce + 1 ∧ cert.plan.nonce = m.nextNonce ∧ w'.fam.childEntry = none := by
  unfold cancelChild at h
  obtain ⟨m, m', a1, a2, a3, a4, a5, a6⟩ := authorize_spends h
  exact ⟨m, m', a1, a2, a3, a4, a5, a6⟩
theorem rotate_spends {c k index who cert p} {w w' : World State}
    (h : (rotateChild c k index who cert p).run w = .ok ((), w')) :
    ∃ m m', w.fam.admin = some m ∧ w'.fam.admin = some m' ∧ m'.root = m.root ∧
      m'.nextNonce = m.nextNonce + 1 ∧ cert.plan.nonce = m.nextNonce ∧ w'.fam.childEntry = none := by
  unfold rotateChild at h
  obtain ⟨m, m', a1, a2, a3, a4, a5, a6⟩ := authorize_spends h
  exact ⟨m, m', a1, a2, a3, a4, a5, a6⟩

/-- A scheduled child change names the authenticated child root, gives the committed notice and has
never been recorded. -/
theorem schedule_notice {c k index who cert cs prov} {w w' : World State}
    (h : (scheduleChild c k index who cert cs prov).run w = .ok ((), w')) :
    ∃ m, w.fam.admin = some m ∧ ownRoot m cs = true ∧ w.fam.records cs.id = none ∧
      w.fam.height ≤ cs.effective ∧ (noticeFor m.policy cs).blocks ≤ cs.effective - w.fam.height ∧
      1 ≤ (noticeFor m.policy cs).blocks ∧ provenanceMet k m.policy cs prov = true := by
  obtain ⟨m, hm, ok, _⟩ := (schedule_ok ..).1 h
  have f := certificate_facts ok.certificate
  have act := ok.action
  simp only [withAction, actionGuards, List.forall_mem_cons, List.not_mem_nil, false_implies,
    implies_true, and_true, Bool.and_eq_true, decide_eq_true_eq, Option.isNone_iff_eq_none] at act
  obtain ⟨⟨a1, a2⟩, a3, a4, _, _⟩ := act
  have pl := f.2.2.2.2.2.2.2.2.1
  have po := f.2.2.2.2.2.2.2.2.2
  simp only [planOk, actionOk, withAction, Bool.and_eq_true, beq_iff_eq] at pl
  have r := f.1
  simp only [withAction] at r
  refine ⟨m, hm, ?_, a3, a1, a2, ?_, a4⟩
  · simp only [ownRoot, Bool.and_eq_true, beq_iff_eq, ← r]
    exact ⟨pl.1.2.1.1.1, pl.1.2.1.1.2⟩
  · simp only [policyOk, noticeOk, Bool.and_eq_true, bne_iff_ne, ne_eq, decide_eq_true_eq] at po
    have h1 : m.policy.activation.blocks ≠ 0 := po.1.1.1.2
    have h2 := po.1.1.2.1.1
    unfold noticeFor; split <;> omega

/-- A rotation advances the policy revision by exactly one and installs a well-formed policy. -/
theorem rotate_revision {c k index who cert p} {w w' : World State}
    (h : (rotateChild c k index who cert p).run w = .ok ((), w')) :
    ∃ m m', w.fam.admin = some m ∧ w'.fam.admin = some m' ∧ m'.policy = p ∧
      p.revision = m.policy.revision + 1 ∧ policyOk p = true := by
  obtain ⟨m, hm, ok, rfl⟩ := (rotate_ok ..).1 h
  have f := certificate_facts ok.certificate
  have pl := f.2.2.2.2.2.2.2.2.1
  have r := f.2.1
  simp only [planOk, actionOk, withAction, Bool.and_eq_true, beq_iff_eq] at pl r
  refine ⟨m, _, hm, rfl, rfl, ?_, pl.1.2.1.1⟩
  rw [pl.1.2.2, r]

end Iroha.Isi.Runtime.ChangeSets
