import Iroha.Isi.Soracloud.HfJoinEntry

/-! # `LeaveSoracloudHfSharedLease` -/

namespace Iroha.Isi.Soracloud.Hf.Leave
open Hf

structure Args where
  source : Nat
  pool : Nat
  term : Nat
  signed : AccountId → Bool
  fmtOk : Bool

def leftRow (m : Member) (now : Nat) : Member :=
  { m with active := false, updatedAt := now, lastCharge := 0, services := [], apartments := [] }

/-- The pool after one member left; `n` members remain. -/
def leftPool (p : Pool) (n now grace : Nat) : Pool :=
  if n = 0 then { p with members := 0, status := .draining, expires := min (now + max grace 1) maxU64 }
  else if p.expires ≤ now then { p with members := min n maxU32, status := .expired }
  else { p with members := min n maxU32, status := .active }

/-- Remaining active members once the row is stored. -/
def remaining (s : State) (m : Member) : Nat :=
  count (putMember s.hf.members (leftRow m s.env.nowMs)) m.pool

def nextPool (s : State) (p : Pool) (m : Member) : Pool :=
  leftPool p (remaining s m) s.env.nowMs s.env.drainGraceMs

def after (s : State) (a : AccountId) (p : Pool) (m : Member) (n : Nat) : State :=
  ((s.putMember (leftRow m s.env.nowMs)).putPool (nextPool s p m)).logHf
    ⟨n, .leave, p.id, a, s.env.nowMs, (nextPool s p m).members, 0⟩

/-- A sponsor of the queued window cannot leave. -/
def sponsors (p : Pool) (a : AccountId) : Bool :=
  match p.queued with
  | some q => q.sponsor == a
  | none => false

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.fmtOk && decide (0 < x.term)) .malformed
  require (x.signed a) .verification
  let w ← view
  let src ← expect (w.fam.hf.sources x.source) .notFound
  let p ← expect (w.fam.hf.pools x.pool) .notFound
  let q ← expect (settle w.fam p src) .policy
  let m ← expect (getMember q.1.hf.members x.pool a) .notFound
  require m.active .policy
  require (!sponsors q.2 a) .policy
  require (leftRow m q.1.env.nowMs).valid .malformed
  require (nextPool q.1 q.2 m).valid .malformed
  let n ← expect q.1.next .policy
  setFam (after q.1 a q.2 m n)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.fmtOk = true ∧ 0 < x.term ∧ x.signed a = true ∧
  ∃ src, w.fam.hf.sources x.source = some src ∧ ∃ p, w.fam.hf.pools x.pool = some p ∧
  ∃ q, settle w.fam p src = some q ∧ ∃ m, getMember q.1.hf.members x.pool a = some m ∧
  m.active = true ∧ sponsors q.2 a = false ∧ (leftRow m q.1.env.nowMs).valid = true ∧
  (nextPool q.1 q.2 m).valid = true ∧ ∃ n, q.1.next = some n ∧
  w' = { w with fam := after q.1 a q.2 m n }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.2.1⟩

/-- Leaving refunds nothing and moves nothing. -/
theorem no_refund {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) : w'.ledger = w.ledger := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := (ok ..).1 h
  rfl

/-- One active member fewer; the membership invariant holds afterwards. -/
theorem safe {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hg : Good w.fam.hf) :
    Good w'.fam.hf ∧ Frame w.fam w'.fam ∧ w.fam.seq < w'.fam.seq := by
  obtain ⟨_, _, _, _, src, _, p, hp, ⟨s, p'⟩, hq, m, hm, ha, hsp, _, _, n, hn, rfl⟩ := (ok ..).1 h
  have hid := (hg.pools _ _ hp).id
  have hs := settle_spec hg (by rw [hid]; exact hp) hq
  have hpid : p'.id = x.pool := hs.id.trans hid
  have hrow : s.hf.pools x.pool = some p' := hid ▸ hs.row
  have hok := hs.good.pools _ _ hrow
  have hms := get_spec hm
  have hinact : (leftRow m s.env.nowMs).active = false := rfl
  have hkey : memberKey (leftRow m s.env.nowMs) = (x.pool, a) := by
    simp [memberKey, leftRow, hms.2.1, hms.2.2]
  have hrem : remaining s m + 1 = count s.hf.members x.pool := by
    unfold remaining
    rw [hms.2.1, count_put, hkey, if_neg (by simp [hinact]), Nat.zero_add]
    have := count_erase hs.good.unique (x.pool, a) x.pool
    simp only [hm, hms.2.1, ha, and_self, if_true] at this
    exact this
  have hlive : ¬ p'.expires ≤ s.env.nowMs := by
    intro hle
    have hna := hs.live (by rw [← hs.env]; exact hle)
    exact hna (hok.active.2 (by omega))
  have hact : p'.status = .active := hok.active.2 (by omega)
  have hnid : (nextPool s p' m).id = x.pool := by
    unfold nextPool leftPool
    split <;> first | exact hpid | (split <;> exact hpid)
  refine ⟨?_, ⟨hs.env, hs.svc, hs.inrou, hs.agents, hs.models⟩, ?_⟩
  · show Good ⟨s.hf.sources, upd s.hf.pools (nextPool s p' m).id (some (nextPool s p' m)),
      putMember s.hf.members (leftRow m s.env.nowMs), _⟩
    have hrc : count (putMember s.hf.members (leftRow m s.env.nowMs)) x.pool = remaining s m := by
      unfold remaining; rw [hms.2.1]
    refine Good.write hs.good (put_unique hs.good.unique _) ?_ (fun k hk => ?_) (fun k hk => ?_)
    · rw [hnid]
      have hqueue : ∀ q, p'.queued = some q → ∃ m', getMember (putMember s.hf.members
          (leftRow m s.env.nowMs)) x.pool q.sponsor = some m' ∧ m'.active = true := by
        intro q hq
        obtain ⟨_, m', hm', ha'⟩ := hok.queued q hq
        refine ⟨m', ?_, ha'⟩
        rw [get_put, if_neg]
        · exact hm'
        · rw [hkey]
          intro e
          simp only [Prod.mk.injEq, true_and] at e
          simp [sponsors, hq, e] at hsp
      unfold nextPool leftPool
      rw [← hrc]
      by_cases hz : count (putMember s.hf.members (leftRow m s.env.nowMs)) x.pool = 0
      · rw [if_pos hz]
        refine ⟨hpid, by rw [hz]; rfl, by rw [hz]; simp, fun q hq => ?_⟩
        obtain ⟨m', hm', ha'⟩ := hqueue q hq
        have hsm := get_spec hm'
        have : m' ∈ activeIn (putMember s.hf.members (leftRow m s.env.nowMs)) x.pool :=
          List.mem_filter.2 ⟨hsm.1, by simp [hsm.2.1, ha']⟩
        have hpos : 0 < count (putMember s.hf.members (leftRow m s.env.nowMs)) x.pool :=
          List.length_pos_of_mem this
        omega
      · rw [if_neg hz, if_neg hlive]
        exact ⟨hpid, rfl, ⟨fun _ => Nat.pos_of_ne_zero hz, fun _ => rfl⟩,
          fun q hq => ⟨rfl, hqueue q hq⟩⟩
    · exact (put_other hs.good.unique _ (by
        rw [show (leftRow m s.env.nowMs).pool = x.pool from hms.2.1, ← hnid]; exact hk)).1
    · exact (put_other hs.good.unique _ (by
        rw [show (leftRow m s.env.nowMs).pool = x.pool from hms.2.1, ← hnid]; exact hk)).2
  · show _ < n
    rw [(State.next_eq hn).2]
    exact Nat.lt_succ_of_le hs.seq

isi "soracloud::LeaveSoracloudHfSharedLease" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::LeaveSoracloudHfSharedLease {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_hf_shared_lease_leave_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_hf_shared_lease_queued_window(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn expire_hf_shared_lease_members("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [no_refund]
  invariant := [safe]

end Iroha.Isi.Soracloud.Hf.Leave
