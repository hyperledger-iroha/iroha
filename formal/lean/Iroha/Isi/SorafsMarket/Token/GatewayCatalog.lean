import Iroha.Isi.SorafsMarket.Token.GatewayCheck

/-! # Stream-token gateway: per-action invariants, reachable states and catalog entries -/

namespace Iroha.Isi.SorafsMarket.Token.Gateway

open Authority (Exec Ctx)

theorem classify_bounded {o g p r rec now x id} (h : Gw.classify o g p r rec now = some x)
    (hl : rec.lease = none) (hg : x.2.lease = some id) : ∃ i q, r.identity = some i ∧
      x.1.quotas.get (i.scope o) = some q ∧ q.active ≤ i.streams ∧ q.requests ≤ i.rpm ∧
      q.bytes ≤ i.rate ∧ 0 < q.active ∧ now < i.expires := by
  unfold Gw.classify at h
  split at h
  · simp only [Gw.admitQuota, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      decide_eq_true_eq] at h
    obtain ⟨i, hi, q, _, _, _, _, hnow, h⟩ := h
    split at h
    · simp only [Option.some.injEq] at h
      subst h
      have : rec.lease = some id := hg
      rw [hl] at this; cases this
    · simp only [Option.bind_eq_some_iff] at h
      obtain ⟨g1, _, h2⟩ := h
      obtain ⟨x1, x2⟩ := x
      obtain ⟨y, hy, b1, b2, b3, _, b4⟩ := lease_bounded h2 hl hg (Nat.min_le_right _ _)
      exact ⟨i, y, hi, hy, b1, b2, b3, b4, by omega⟩
  · simp only [Option.some.injEq] at h
    subst h
    have : rec.lease = some id := hg
    rw [hl] at this; cases this

theorem admitNew_bounded {o g p e r x id} (h : Gw.admitNew o g p e r = some x)
    (hg : x.2.lease = some id) : ∃ i q, r.identity = some i ∧ x.1.quotas.get (i.scope o) = some q ∧
      q.active ≤ i.streams ∧ q.requests ≤ i.rpm ∧ q.bytes ≤ i.rate ∧ 0 < q.active ∧
      e.at_ < i.expires := by
  simp only [Gw.admitNew, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at h
  obtain ⟨_, _, _, _, n, _, y, hy, _, _, _, _, rfl⟩ := h
  obtain ⟨i, z, hi, hz, h⟩ := classify_bounded (rec := r.record p n) (x := y) hy rfl hg
  exact ⟨i, z, hi, hz, h⟩

/-- A fresh request context takes exactly the next sequence below the pending ceiling, and a granted
lease keeps its token inside the signed stream, request and byte limits. -/
theorem Admit.sequence {b c a q r w w' g p} (h : (Admit.exec b c a q r).run w = .ok ((), w'))
    (hx : q.current w.fam = some (g, p)) (hn : g.contexts.get r.context = none) :
    ∃ g' adm, w'.fam.gws.get q.gateway = some g' ∧ g'.head.high = g.head.high + 1 ∧
      g'.head.acked = g.head.acked ∧ g.head.high - g.head.acked < p.policy.qual.maxPending ∧
      g'.admissions.get (g.head.high + 1) = some adm ∧ adm.request = r ∧
      p.policy.allows b.nowMs = true ∧
      (∀ id, adm.record.lease = some id → ∃ i y, r.identity = some i ∧
        g'.quotas.get (i.scope w.fam.op) = some y ∧ y.active ≤ i.streams ∧ y.requests ≤ i.rpm ∧
        y.bytes ≤ i.rate ∧ b.nowMs < i.expires) := by
  obtain ⟨e, he, _, _, _, x, hx', s, hs, rfl⟩ := (Admit.ok_iff ..).1 h
  rw [hx] at hx'; cases hx'
  simp only [admitState, Option.bind_eq_bind, Option.bind_eq_some_iff] at hs
  obtain ⟨⟨o, rec⟩, hadm, g', hg', hs⟩ := hs
  simp only [Gw.admit, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, hn,
    Option.map_eq_some_iff, Prod.mk.injEq, Bool.and_eq_true] at hadm
  obtain ⟨_, ⟨_, hal⟩, y, hy, rfl, rfl⟩ := hadm
  have hat := (ctx_by he).2
  obtain ⟨_, n1, n2, n3, _, _, n4⟩ := admitNew_rows hy
  obtain ⟨_, s1, s2, _, s4, s5, _⟩ := settle_some hg'
  have hgw : s.gws.get q.gateway = some g' := by
    simp only [Option.isNone_some, Bool.false_eq_true, if_false, Option.map_eq_some_iff] at hs
    obtain ⟨s1, _, rfl⟩ := hs
    exact Table.get_put_same _ _ _
  refine ⟨g', ⟨r, y.2, e⟩, hgw, by rw [s1, n1], by rw [s2, n2], n3, by rw [s5]; exact n4, rfl,
    by rw [← hat]; exact hal, fun id hid => ?_⟩
  obtain ⟨i, z, hi, hz, b1, b2, b3, _, b5⟩ := admitNew_bounded hy hid
  exact ⟨i, z, hi, by rw [s4]; exact hz, b1, b2, b3, by rw [← hat]; exact b5⟩

/-- Acknowledgements are contiguous: the sequence advances by exactly one, or nothing changes; a live
pending delivery is never acknowledged. -/
theorem Acknowledge.ordered {b c a q r w w' g p}
    (h : (Acknowledge.exec b c a q r).run w = .ok ((), w'))
    (hx : q.current w.fam = some (g, p)) :
    ∃ g', w'.fam.gws.get q.gateway = some g' ∧ (g' = g ∨
      r.seq = g.head.acked + 1 ∧ g'.head.acked = g.head.acked + 1 ∧ g'.head.high = g.head.high ∧
      g.acks.get r.seq = none) := by
  obtain ⟨e, _, _, _, _, x, hx', s, hs, rfl⟩ := (Acknowledge.ok_iff ..).1 h
  rw [hx] at hx'; cases hx'
  simp only [ackedState, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hs
  obtain ⟨d, _, o, ho, g', hg', rfl⟩ := hs
  refine ⟨g', Table.get_put_same _ _ _, ?_⟩
  cases o with
  | none => exact Or.inl (settle_none hg')
  | some g1 =>
    obtain ⟨_, s1, s2, _⟩ := settle_some hg'
    obtain ⟨_, a1, a2⟩ := acknowledge_rows ho
    obtain ⟨a3, a4, _⟩ := acknowledge_spec ho
    exact Or.inr ⟨a3, by rw [s2, a2], by rw [s1, a1], a4⟩

/-- A lease is released once: a second release changes nothing. -/
theorem ReleaseLease.once {b c a q r w w' g p}
    (h : (ReleaseLease.exec b c a q r).run w = .ok ((), w'))
    (hx : q.current w.fam = some (g, p)) :
    ∃ g' id, w'.fam.gws.get q.gateway = some g' ∧ r.lease = some id ∧ (g' = g ∨
      g.terminals.get id = none ∧ (g'.terminals.get id).isSome = true) := by
  obtain ⟨e, _, _, _, _, x, hx', s, hs, rfl⟩ := (ReleaseLease.ok_iff ..).1 h
  rw [hx] at hx'; cases hx'
  simp only [releasedState, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hs
  obtain ⟨o, ho, g', hg', rfl⟩ := hs
  simp only [Gw.release, Option.bind_eq_bind, Option.bind_eq_some_iff] at ho
  obtain ⟨_, _, _, _, _, _, id, hid, ho⟩ := ho
  refine ⟨g', id, Table.get_put_same _ _ _, hid, ?_⟩
  cases o with
  | none => exact Or.inl (settle_none hg')
  | some g1 =>
    obtain ⟨l, y, _, _, ht, _, _, rfl⟩ := terminate_spec ho
    obtain ⟨_, _, _, _, _, _, s6, _⟩ := settle_some hg'
    refine Or.inr ⟨ht, ?_⟩
    rw [s6]
    show (Table.get (Table.put _ _ _) _).isSome = true
    rw [Table.get_put_same]; rfl

/-- Expiry never moves the admission or acknowledgement sequence. -/
theorem Expire.sequence {b c a q n w w' g p}
    (h : (Expire.exec b c a q n).run w = .ok ((), w')) (hx : q.current w.fam = some (g, p)) :
    ∃ g', w'.fam.gws.get q.gateway = some g' ∧ g'.head.high = g.head.high ∧
      g'.head.acked = g.head.acked ∧ Rows g g' := by
  obtain ⟨e, _, _, _, _, x, hx', s, hs, rfl⟩ := (Expire.ok_iff ..).1 h
  rw [hx] at hx'; cases hx'
  simp only [expiredState, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hs
  obtain ⟨o, ho, g', hg', rfl⟩ := hs
  refine ⟨g', Table.get_put_same _ _ _, ?_⟩
  cases o with
  | none => rw [settle_none hg']; exact ⟨rfl, rfl, Rows.refl _⟩
  | some g1 =>
    obtain ⟨_, s1, s2, _, _, _, _, _, s3⟩ := settle_some hg'
    simp only [Gw.expire, Option.bind_eq_bind, Option.bind_eq_some_iff] at ho
    obtain ⟨_, _, ho⟩ := ho
    split at ho
    · simp at ho
    · simp only [Option.map_eq_some_iff, Option.some.injEq] at ho
      obtain ⟨y, hy, rfl⟩ := ho
      obtain ⟨a0, a1, a2⟩ := expireAll_rows hy
      exact ⟨by rw [s1, a1], by rw [s2, a2], s3 a0⟩

/-- A new policy is the adjacent revision of the same gateway; a retry of a retained configuration
changes nothing. -/
theorem Configure.revision {b c a q p w w' g}
    (h : (Configure.exec b c a q p).run w = .ok ((), w')) (hg : w.fam.gws.get q.gateway = some g) :
    ∃ g', w'.fam.gws.get q.gateway = some g' ∧ (g' = g ∨
      g'.prev = p.qual.revision ∧ q.rev = g.prev ∧ p.qual.revision = g.prev + 1 ∧
      g'.head = g.head) := by
  obtain ⟨e, _, _, hok, g', hc, rfl⟩ := (Configure.ok_iff ..).1 h
  refine ⟨g', Table.get_put_same _ _ _, ?_⟩
  simp only [configureOk, Bool.and_eq_true, beq_iff_eq] at hok
  have hrev := hok.1.2
  simp only [configure, hg, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some] at hc
  obtain ⟨_, _, r, _, _, _, hc⟩ := hc
  split at hc
  · rename_i hcas
    simp only [Option.bind_eq_some_iff, Option.some.injEq] at hc
    obtain ⟨_, _, rfl⟩ := hc
    exact Or.inr ⟨rfl, hcas.1.symm, by rw [hcas.1]; exact hrev.symm, rfl⟩
  · simp only [Option.bind_eq_some_iff, Option.some.injEq] at hc
    obtain ⟨_, _, rfl⟩ := hc
    exact Or.inl rfl

/-! ## Reachable states -/

/-- The reputation family may change its own readers and mark one pending delivery delivered. -/
inductive Step : World State → World State → Prop where
  | configure {w w'} (b c a q p) (h : (Configure.exec b c a q p).run w = .ok ((), w')) : Step w w'
  | admit {w w'} (b c a q r) (h : (Admit.exec b c a q r).run w = .ok ((), w')) : Step w w'
  | ack {w w'} (b c a q r) (h : (Acknowledge.exec b c a q r).run w = .ok ((), w')) : Step w w'
  | release {w w'} (b c a q r) (h : (ReleaseLease.exec b c a q r).run w = .ok ((), w')) : Step w w'
  | expire {w w'} (b c a q n) (h : (Expire.exec b c a q n).run w = .ok ((), w')) : Step w w'
  | cancel {w w'} (b c a q r p y) (h : (CancelDelivery.exec b c a q r p y).run w = .ok ((), w')) :
    Step w w'
  | other {w : World State} (l : Ledger) (z : Authz) (x : Option RPolicy) (y : Nat → Option RPolicy)
    (o : Nat → Bool) (j : Source → Option Nat) : Step w ⟨l, z, { w.fam with
      active := x, policyAt := y, providerOk := o, journal := j }⟩
  | delivered {w : World State} (k : Nat × Nat) (d : DState) (n v : Nat) (e : Exec)
    (hd : w.fam.dstates.get k = some d) (hp : d.disp = .pending) : Step w { w with
      fam := { w.fam with dstates := w.fam.dstates.put k ⟨d.source, .delivered n v e⟩ } }

theorem Step.grows {w w'} (h : Step w w') : Grows w.fam w'.fam := by
  cases h with
  | configure b c a q p h => exact Configure.grows h
  | admit b c a q r h => exact Admit.grows h
  | ack b c a q r h => exact Acknowledge.grows h
  | release b c a q r h => exact ReleaseLease.grows h
  | expire b c a q n h => exact Expire.grows h
  | cancel b c a q r p y h => exact CancelDelivery.grows h
  | other l z x y o j => exact ⟨fun _ g h => ⟨g, h, Rows.refl g⟩, fun _ _ h => h,
      fun _ d h => ⟨d, h, rfl, fun _ => rfl⟩, fun m h => ⟨m, h, Nat.le_refl _⟩⟩
  | delivered k d n v e hd hp => exact dstate_put hd hp rfl

inductive Reach (init : World State) : World State → Prop where
  | init : Reach init init
  | step {w w'} : Reach init w → Step w w' → Reach init w'

theorem reachable_grows {init w} (h : Reach init w) : Grows init.fam w.fam := by
  induction h with
  | init => exact Grows.refl _
  | step _ hs ih => exact ih.trans hs.grows

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "Configure" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_gateway.rs::impl Execute for MutateSorafsStreamTokenGateway",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn configure(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_current(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_policy_record("]
  model := Configure.exec
  characterization := [Configure.ok_iff]
  effects := [Configure.within]
  authority := [Configure.authority]
  invariant := [Configure.revision, Configure.grows]

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "Admit" where
  rust := ["crates/iroha_core/src/query/stream_token_gateway/transition.rs::pub fn admit<R: GatewayRows>(",
    "crates/iroha_core/src/query/stream_token_gateway/transition.rs::fn admit_quota<R: GatewayRows>(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn prepare_delta(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation/stream_token_delivery.rs::pub fn prepare_admission("]
  model := Admit.exec
  characterization := [Admit.ok_iff]
  effects := [Admit.within]
  authority := [Admit.authority]
  invariant := [Admit.sequence, Admit.grows]

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "Acknowledge" where
  rust := ["crates/iroha_core/src/query/stream_token_gateway/transition.rs::pub fn acknowledge<R: GatewayRows>(",
    "crates/iroha_core/src/query/stream_token_gateway/read.rs::pub fn acknowledgement(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation/stream_token_delivery.rs::pub fn prepare_acknowledgement("]
  model := Acknowledge.exec
  characterization := [Acknowledge.ok_iff]
  effects := [Acknowledge.within]
  authority := [Acknowledge.authority]
  invariant := [Acknowledge.ordered, Acknowledge.grows]

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "ReleaseLease" where
  rust := ["crates/iroha_core/src/query/stream_token_gateway/transition.rs::pub fn release_lease<R: GatewayRows>(",
    "crates/iroha_core/src/query/stream_token_gateway/transition.rs::fn terminate_lease<R: GatewayRows>(",
    "crates/iroha_core/src/query/stream_token_gateway/read.rs::pub fn terminal("]
  model := ReleaseLease.exec
  characterization := [ReleaseLease.ok_iff]
  effects := [ReleaseLease.within]
  authority := [ReleaseLease.authority]
  invariant := [ReleaseLease.once, ReleaseLease.grows]

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "Expire" where
  rust := ["crates/iroha_core/src/query/stream_token_gateway/transition.rs::pub fn expire<R: GatewayRows>(",
    "crates/iroha_core/src/query/stream_token_gateway/read.rs::pub fn quota("]
  model := Expire.exec
  characterization := [Expire.ok_iff]
  effects := [Expire.within]
  authority := [Expire.authority]
  invariant := [Expire.sequence, Expire.grows]

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "CancelReputationDelivery" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_gateway.rs::impl Execute for MutateSorafsStreamTokenGateway",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation/stream_token_delivery.rs::pub fn prepare_cancellation("]
  model := CancelDelivery.exec
  characterization := [CancelDelivery.ok_iff]
  effects := [CancelDelivery.within]
  authority := [CancelDelivery.authority]
  invariant := [CancelDelivery.grows]

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway" / "Check" where
  rust := ["crates/iroha_core/src/query/stream_token_gateway/check.rs::pub fn evaluate_check(",
    "crates/iroha_core/src/query/stream_token_gateway/check.rs::fn subject(",
    "crates/iroha_core/src/query/stream_token_gateway/check.rs::fn roles(",
    "crates/iroha_core/src/query/stream_token_gateway/read.rs::pub fn live_lease("]
  model := Check.exec
  characterization := [Check.ok_iff]
  effects := [Check.within]
  authority := [Check.authority]
  property := [Check.serving, Check.readonly]

end Iroha.Isi.SorafsMarket.Token.Gateway
