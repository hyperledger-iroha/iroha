import Iroha.Isi.SorafsMarket.Token.CustodyFacts

/-! # Stream-token signer custody: the three actions -/

namespace Iroha.Isi.SorafsMarket.Token.Custody

def Configure.exec (b : Block) (a : AccountId) (pr rev dig : Nat) (p : Policy) : Prog State Unit :=
  Custody.exec b a ⟨pr, rev, dig, .configure p⟩
def Enroll.exec (b : Block) (a : AccountId) (pr rev dig : Nat) (e : Enrollment) : Prog State Unit :=
  Custody.exec b a ⟨pr, rev, dig, .enroll e⟩
def Revoke.exec (b : Block) (a : AccountId) (pr rev dig : Nat) (g t : Bool) : Prog State Unit :=
  Custody.exec b a ⟨pr, rev, dig, .revoke g t⟩

/-- Outcome of one mutation: a new transition, or an exact replay that changes nothing. -/
def Done (b : Block) (a : AccountId) (x : Args) (cur : Option Rec) (w w' : World State) : Prop :=
  (x.current w.fam cur = true ∧ ∃ s, x.applied w.fam b a cur = some s ∧ w' = { w with fam := s }) ∨
  (x.current w.fam cur = false ∧ x.replays w.fam a cur = true ∧ w' = w)

def Admitted (a : AccountId) (pr : Nat) (w : World State) : Prop :=
  w.ledger.account a = true ∧ w.authz.holds a (manage pr) = true ∧ (w.fam.owners.get pr).isSome = true

theorem exec_done (b a x w w') : (exec b a x).run w = .ok ((), w') ↔ Admitted a x.provider w ∧
    ∃ cur, w.fam.active x.provider = some cur ∧ Done b a x cur w w' := by
  rw [exec_ok]
  constructor
  · rintro ⟨h1, h2, h3, h⟩; exact ⟨⟨h1, h2, h3⟩, h⟩
  · rintro ⟨⟨h1, h2, h3⟩, h⟩; exact ⟨h1, h2, h3, h⟩

theorem Configure.ok_iff (b a pr rev dig p w w') :
    (Configure.exec b a pr rev dig p).run w = .ok ((), w') ↔ Admitted a pr w ∧
      ∃ cur, w.fam.active pr = some cur ∧ Done b a ⟨pr, rev, dig, .configure p⟩ cur w w' :=
  exec_done ..
theorem Enroll.ok_iff (b a pr rev dig e w w') :
    (Enroll.exec b a pr rev dig e).run w = .ok ((), w') ↔ Admitted a pr w ∧
      ∃ cur, w.fam.active pr = some cur ∧ Done b a ⟨pr, rev, dig, .enroll e⟩ cur w w' :=
  exec_done ..
theorem Revoke.ok_iff (b a pr rev dig g t w w') :
    (Revoke.exec b a pr rev dig g t).run w = .ok ((), w') ↔ Admitted a pr w ∧
      ∃ cur, w.fam.active pr = some cur ∧ Done b a ⟨pr, rev, dig, .revoke g t⟩ cur w w' :=
  exec_done ..

theorem Configure.within (b a pr rev dig p) : (Configure.exec b a pr rev dig p).Within Effects.tables :=
  exec_within _ _ _
theorem Enroll.within (b a pr rev dig e) : (Enroll.exec b a pr rev dig e).Within Effects.tables :=
  exec_within _ _ _
theorem Revoke.within (b a pr rev dig g t) : (Revoke.exec b a pr rev dig g t).Within Effects.tables :=
  exec_within _ _ _

theorem Configure.authority {b a pr rev dig p w w'}
    (h : (Configure.exec b a pr rev dig p).run w = .ok ((), w')) :
    w.ledger.account a = true ∧ w.authz.holds a (manage pr) = true ∧
      (w.fam.owners.get pr).isSome = true := exec_authority h
theorem Enroll.authority {b a pr rev dig e w w'}
    (h : (Enroll.exec b a pr rev dig e).run w = .ok ((), w')) :
    w.ledger.account a = true ∧ w.authz.holds a (manage pr) = true ∧
      (w.fam.owners.get pr).isSome = true := exec_authority h
theorem Revoke.authority {b a pr rev dig g t w w'}
    (h : (Revoke.exec b a pr rev dig g t).run w = .ok ((), w')) :
    w.ledger.account a = true ∧ w.authz.holds a (manage pr) = true ∧
      (w.fam.owners.get pr).isSome = true := exec_authority h

theorem Configure.grows {b a pr rev dig p w w'}
    (h : (Configure.exec b a pr rev dig p).run w = .ok ((), w')) : Grows w.fam w'.fam := exec_grows h
theorem Enroll.grows {b a pr rev dig e w w'}
    (h : (Enroll.exec b a pr rev dig e).run w = .ok ((), w')) : Grows w.fam w'.fam := exec_grows h
theorem Revoke.grows {b a pr rev dig g t w w'}
    (h : (Revoke.exec b a pr rev dig g t).run w = .ok ((), w')) : Grows w.fam w'.fam := exec_grows h

/-- A new transition, seen from the world it leaves. -/
theorem done_new {b a x cur} {w w' : World State} (hc : x.current w.fam cur = true)
    (h : Done b a x cur w w') : ∃ o n, x.next w.fam b cur = some n ∧
      w'.fam.recs.get (x.provider, x.revision + 1) = some (x.record w.fam b a o n) ∧
      (∀ k ∈ n.keys, (w'.fam.keys.get k).isSome = true) := by
  rcases h with ⟨_, s, hs, rfl⟩ | ⟨h1, _⟩
  · obtain ⟨o, n, hn, _, rfl, _⟩ := applied_spec hs
    refine ⟨o, n, hn, ?_, fun k hk => ?_⟩
    · show Table.get (Table.put _ _ _) _ = _
      exact Table.get_put_same _ _ _
    · show (Table.get (putKeys _ _ _) k).isSome = true
      rw [putKeys_get, if_pos hk]; rfl
  · rw [hc] at h1; cases h1

/-- A signer key is used once: a reconfiguration keeps the current key or takes one that this
provider never used, and a revoked key stays revoked. -/
theorem Configure.key_once {b a pr rev dig p w w' c}
    (h : (Configure.exec b a pr rev dig p).run w = .ok ((), w'))
    (hcur : w.fam.active pr = some (some c)) (hc : rev = c.revision ∧ dig = w.fam.op.digest c) :
    ∃ r, w'.fam.recs.get (pr, rev + 1) = some r ∧ r.state.policy = p ∧
      (p.key = c.state.policy.key ∧ (c.state.sRev = true → r.state.sRev = true) ∨
       w.fam.keys.get (pr, true, p.key) = none ∧ (w'.fam.keys.get (pr, true, p.key)).isSome = true) := by
  obtain ⟨_, cur, hcur', hd⟩ := (Configure.ok_iff ..).1 h
  rw [hcur] at hcur'; cases hcur'
  have hcc : (Args.mk pr rev dig (.configure p)).current w.fam (some c) = true := by
    simp [Args.current, hc.1, hc.2]
  obtain ⟨o, n, hn, hr, hk⟩ := done_new hcc hd
  have hn' : nextConfigure w.fam (some c) pr p = some n := hn
  refine ⟨_, hr, ?_⟩
  have hkey := configure_key hn'
  simp only [nextConfigure, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq,
    Option.map_some, configured] at hn'
  obtain ⟨_, _, c', hc', k, _, rfl⟩ := hn'
  obtain ⟨e1, _, _, _, _, _, _, hs, _⟩ := configure_spec hc'
  refine ⟨e1, ?_⟩
  rcases hkey with ⟨c0, h0, e⟩ | ⟨h0, h1⟩
  · cases h0
    refine Or.inl ⟨e.symm, fun hr => ?_⟩
    rcases hs hr with h2 | h2
    · exact h2
    · exact absurd e.symm h2
  · exact Or.inr ⟨h0, hk _ h1⟩

/-- An enrollment needs both keys unrevoked, the next sequence number, and a control that has not
changed since its committed approval anchor; it advances the sequence by one. -/
theorem Enroll.sequence {b a pr rev dig e w w' c}
    (h : (Enroll.exec b a pr rev dig e).run w = .ok ((), w'))
    (hcur : w.fam.active pr = some (some c)) (hc : rev = c.revision ∧ dig = w.fam.op.digest c) :
    c.state.sRev = false ∧ c.state.aRev = false ∧ e.seq = c.state.next ∧
      w.fam.anchored b c pr e = true ∧
      ∃ r, w'.fam.recs.get (pr, rev + 1) = some r ∧ r.state.next = c.state.next + 1 ∧
        r.state.pred = e.digest ∧ r.state.policy = c.state.policy := by
  obtain ⟨_, cur, hcur', hd⟩ := (Enroll.ok_iff ..).1 h
  rw [hcur] at hcur'; cases hcur'
  have hcc : (Args.mk pr rev dig (.enroll e)).current w.fam (some c) = true := by
    simp [Args.current, hc.1, hc.2]
  obtain ⟨o, n, hn, hr, _⟩ := done_new hcc hd
  have hn' : nextEnroll w.fam b (some c) pr e = some n := hn
  simp only [nextEnroll, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq, chk_some,
    addMax_some, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at hn'
  obtain ⟨c0, rfl, _, ha, _, ⟨⟨⟨⟨_, h1⟩, _⟩, h2⟩, h3⟩, m, ⟨_, rfl⟩, rfl⟩ := hn'
  exact ⟨h2, h3, h1, ha, _, hr, rfl, rfl, rfl⟩

/-- Revocation only sets flags, sets at least one new flag, and keeps everything else. -/
theorem Revoke.sets {b a pr rev dig g t w w' c}
    (h : (Revoke.exec b a pr rev dig g t).run w = .ok ((), w'))
    (hcur : w.fam.active pr = some (some c)) (hc : rev = c.revision ∧ dig = w.fam.op.digest c) :
    (g = true ∧ c.state.sRev = false ∨ t = true ∧ c.state.aRev = false) ∧
      ∃ r, w'.fam.recs.get (pr, rev + 1) = some r ∧
        r.state = { c.state with sRev := c.state.sRev || g, aRev := c.state.aRev || t } := by
  obtain ⟨_, cur, hcur', hd⟩ := (Revoke.ok_iff ..).1 h
  rw [hcur] at hcur'; cases hcur'
  have hcc : (Args.mk pr rev dig (.revoke g t)).current w.fam (some c) = true := by
    simp [Args.current, hc.1, hc.2]
  obtain ⟨o, n, hn, hr, _⟩ := done_new hcc hd
  have hn' : nextRevoke (some c) g t = some n := hn
  simp only [nextRevoke, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq, chk_some,
    Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true'] at hn'
  obtain ⟨c0, rfl, _, hf, rfl⟩ := hn'
  exact ⟨hf, _, hr, rfl⟩

/-- **Finding.** A policy may raise the key generation to the maximum. From then on the key can never
change again, so a revocation of that key is permanent for the provider. -/
theorem generation_exhausted_counterexample {o c p c'} (h : Control.configure o c p = some c')
    (hmax : c.policy.keyRev = u64Max) (hp : p.keyRev ≤ u64Max) (hr : c.sRev = true) :
    c'.sRev = true ∧ c'.policy.key = c.policy.key := by
  simp only [Control.configure, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at h
  obtain ⟨_, _, _, _, _, _, s, hs, a, _, _, _, _, _, rfl⟩ := h
  obtain ⟨s1, s2, s3, _⟩ := advanced_spec hs
  have e : c.policy.keyRev = p.keyRev := by omega
  refine ⟨?_, s3 e⟩
  cases s with
  | true => have := s2.1 rfl; omega
  | false => show (c.sRev && !false) = true; rw [hr]; rfl

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenCustody" / "Configure" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_custody.rs::impl Execute for MutateSorafsStreamTokenCustody",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_custody.rs::fn apply_control(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_custody.rs::fn prepare_keys(",
    "crates/iroha_core/src/query/stream_token_custody.rs::pub(crate) fn read_active(",
    "crates/sorafs_manifest/src/signer/custody_control.rs::pub fn configure_signer_custody_policy_v1("]
  model := Configure.exec
  characterization := [Configure.ok_iff]
  effects := [Configure.within]
  authority := [Configure.authority]
  invariant := [Configure.grows, Configure.key_once]

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenCustody" / "Enroll" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_custody.rs::impl Execute for MutateSorafsStreamTokenCustody",
    "crates/iroha_core/src/query/stream_token_custody.rs::pub(crate) fn read_at(",
    "crates/iroha_core/src/query/stream_token_custody.rs::pub fn read_stream_token_custody_control_at_v1(",
    "crates/sorafs_manifest/src/signer/custody.rs::pub fn verify_signer_custody_enrollment_v1("]
  model := Enroll.exec
  characterization := [Enroll.ok_iff]
  effects := [Enroll.within]
  authority := [Enroll.authority]
  invariant := [Enroll.grows, Enroll.sequence]

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenCustody" / "Revoke" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_custody.rs::impl Execute for MutateSorafsStreamTokenCustody",
    "crates/iroha_core/src/query/stream_token_custody.rs::pub(crate) fn read_record("]
  model := Revoke.exec
  characterization := [Revoke.ok_iff]
  effects := [Revoke.within]
  authority := [Revoke.authority]
  invariant := [Revoke.grows, Revoke.sets]

end Iroha.Isi.SorafsMarket.Token.Custody
