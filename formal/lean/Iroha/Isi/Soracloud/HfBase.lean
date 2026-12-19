import Iroha.Isi.Soracloud.State
import Iroha.Isi.Soracloud.HfMath

/-!
# Shared-lease tables and payments

A lease payment is one nested user transfer: its policy admission and the settlement movements it
applies first are opaque (`Env.transferPlan`), the movement itself is exact.
-/

namespace Iroha.Isi.Soracloud.Hf

/-! ## Payments -/

abbrev Moves := List (AssetKey × AssetKey × Nat)

def events (l : Moves) : List LedgerEvent := l.map fun m => .move m.1 m.2.1 m.2.2

def moves : Moves → Prog State Unit
  | [] => pure ()
  | m :: rest => do move m.1 m.2.1 m.2.2; moves rest

theorem moves_ok : ∀ (l : Moves) (w w' : W) {u : Unit}, (moves l).run w = .ok (u, w') ↔
    ∃ g, replay (events l) w.ledger = .ok g ∧ w' = { w with ledger := g }
  | [], w, w', u => by
    simp only [moves, events, List.map_nil, replay, pure_ok_iff, Except.ok.injEq]
    constructor
    · rintro ⟨_, rfl⟩; exact ⟨_, rfl, rfl⟩
    · rintro ⟨_, rfl, rfl⟩; exact ⟨trivial, rfl⟩
  | m :: rest, w, w', u => by
    unfold moves
    simp only [bind_ok_iff, move_ok_iff, moves_ok rest, events, List.map_cons, replay,
      LedgerEvent.apply]
    cases hm : w.ledger.move m.1 m.2.1 m.2.2 with
    | error e => simp
    | ok g => simp

theorem moves_within : ∀ l, (moves l).Within Effects.transfers
  | [] => Prog.Within.pure _
  | _ :: rest => Prog.Within.bind (Prog.Within.move _ _ _ rfl) fun _ => moves_within rest

def payKey (s : State) (d : AssetDefId) (a : AccountId) : AssetKey := ⟨a, d, s.env.scopeOf d⟩

/-- Settlement movements followed by the payment itself. -/
def payMoves (s : State) (a : AccountId) (d : AssetDefId) (q : Nat) (dst : AccountId) (plan : Moves) :
    Moves := plan ++ [(payKey s d a, payKey s d dst, q)]

/-- `transfer_hf_shared_lease_amount`: nothing moves for a zero amount or to oneself. -/
def pay (a : AccountId) (d : AssetDefId) (q : Nat) (dst : AccountId) : Prog State Unit :=
  if q = 0 ∨ a = dst then pure () else do
    let w ← view
    let plan ← expect (w.fam.env.transferPlan a d q dst) .policy
    moves (payMoves w.fam a d q dst plan)

def Paid (a : AccountId) (d : AssetDefId) (q : Nat) (dst : AccountId) (w w' : W) : Prop :=
  if q = 0 ∨ a = dst then w' = w else
    ∃ plan, w.fam.env.transferPlan a d q dst = some plan ∧
      ∃ g, replay (events (payMoves w.fam a d q dst plan)) w.ledger = .ok g ∧
        w' = { w with ledger := g }

theorem pay_ok (a d q dst) (w w' : W) {u : Unit} :
    (pay a d q dst).run w = .ok (u, w') ↔ Paid a d q dst w w' := by
  unfold pay Paid
  split
  · isi_ok [pure_ok_iff]
  · isi_ok [moves_ok]

theorem pay_within (a d q dst) : (pay a d q dst).Within Effects.transfers := by
  unfold pay; effects [moves_within]

theorem Paid.frame {a d q dst} {w w' : W} (h : Paid a d q dst w w') :
    w'.fam = w.fam ∧ w'.authz = w.authz := by
  unfold Paid at h
  split at h
  · subst h; exact ⟨rfl, rfl⟩
  · obtain ⟨_, _, _, _, rfl⟩ := h; exact ⟨rfl, rfl⟩

/-- Without a pending settlement a payment changes exactly the two balances, by exactly `q`. -/
theorem Paid.exact {a d q dst} {w w' : W} (h : Paid a d q dst w w') (hq : q ≠ 0) (hn : a ≠ dst)
    (hp : w.fam.env.transferPlan a d q dst = some []) :
    w'.ledger.amount (payKey w.fam d a) + q = w.ledger.amount (payKey w.fam d a) ∧
    w'.ledger.amount (payKey w.fam d dst) = w.ledger.amount (payKey w.fam d dst) + q := by
  unfold Paid at h
  rw [if_neg (by simp [hq, hn])] at h
  obtain ⟨plan, hplan, g, hg, rfl⟩ := h
  rw [hp] at hplan; cases hplan
  obtain ⟨m, hm, hr⟩ := replay_cons_ok hg
  have hmg : m = g := Except.ok.inj hr
  subst hmg
  have hm : w.ledger.move (payKey w.fam d a) (payKey w.fam d dst) q = .ok m := hm
  have hne : payKey w.fam d a ≠ payKey w.fam d dst := fun e => hn (congrArg AssetKey.account e)
  obtain ⟨_, _, hle, _, _, _, _, _, ham⟩ := Ledger.move_ok hm
  have h1 := ham (payKey w.fam d a)
  have h2 := ham (payKey w.fam d dst)
  simp only [hne, hne.symm, if_true, if_false] at h1 h2
  show m.amount _ + q = _ ∧ m.amount _ = _
  constructor <;> omega

/-! ## Tables -/

def memberKey (m : Member) : Nat × AccountId := (m.pool, m.account)

def getMember (ms : List Member) (p : Nat) (a : AccountId) : Option Member :=
  ms.find? fun m => memberKey m == (p, a)
def eraseMember (ms : List Member) (k : Nat × AccountId) : List Member :=
  ms.filter fun m => memberKey m != k
def putMember (ms : List Member) (m : Member) : List Member := m :: eraseMember ms (memberKey m)

/-- Active members of one pool. -/
def activeIn (ms : List Member) (p : Nat) : List Member :=
  ms.filter fun m => m.pool == p && m.active

/-- `canonical_hf_member_order`. -/
def ordered (ms : List Member) (p : Nat) : List Member :=
  (activeIn ms p).mergeSort fun x y =>
    decide (x.joinedAt < y.joinedAt) ||
      (x.joinedAt == y.joinedAt && decide (x.account.id ≤ y.account.id))

theorem ordered_perm (ms : List Member) (p : Nat) : (ordered ms p).Perm (activeIn ms p) :=
  List.mergeSort_perm _ _

/-- `SoraHfSharedLeaseMemberV1::validate`. -/
def _root_.Iroha.Isi.Soracloud.Member.valid (m : Member) : Bool :=
  decide (0 < m.joinedAt) && decide (m.joinedAt ≤ m.updatedAt) && decide (m.refunded ≤ m.paid) &&
  decide (m.lastCharge ≤ m.paid)

/-- `SoraHfSharedLeasePoolV1::validate`. -/
def _root_.Iroha.Isi.Soracloud.Pool.valid (p : Pool) : Bool :=
  decide (0 < p.fee) && decide (0 < p.term) && decide (0 < p.started) &&
  decide (p.started < p.expires) &&
  match p.queued with
  | none => true
  | some q => decide (0 < q.fee) && decide (0 < q.sponsoredAt) && decide (q.sponsoredAt ≤ q.started) &&
      decide (q.started < q.expires) && p.status == .active && q.started == p.expires &&
      q.expires == min (q.started + p.term) maxU64 && q.asset == p.asset

/-- `SoraHfSourceRecordV1::validate`. -/
def _root_.Iroha.Isi.Soracloud.Source.valid (s : Source) : Bool := decide (0 < s.createdAt) && decide (s.createdAt ≤ s.updatedAt)

def setHf (s : State) (h : HfTables) : State := { s with hf := h }

/-- The complete HF table update of one handler phase. -/
def _root_.Iroha.Isi.Soracloud.State.putPool (s : State) (p : Pool) : State :=
  setHf s { s.hf with pools := upd s.hf.pools p.id (some p) }
def _root_.Iroha.Isi.Soracloud.State.putSource (s : State) (x : Source) : State :=
  setHf s { s.hf with sources := upd s.hf.sources x.id (some x) }
def _root_.Iroha.Isi.Soracloud.State.putMember (s : State) (m : Member) : State :=
  setHf s { s.hf with members := Hf.putMember s.hf.members m }
/-- `record_hf_shared_lease_audit_event`. -/
def _root_.Iroha.Isi.Soracloud.State.logHf (s : State) (e : HfEvent) : State :=
  { s with seq := e.seq, hf := { s.hf with events := e :: s.hf.events } }

/-- `bind_hf_shared_lease_targets`. -/
def bindTargets (m : Member) (service : Nat) (apartment : Option Nat) : Member :=
  { m with services := service :: m.services.filter (· != service)
           apartments := match apartment with
             | some x => x :: m.apartments.filter (· != x)
             | none => m.apartments }

/-! ## Counting active members -/

def KeysUnique (ms : List Member) : Prop := (ms.map memberKey).Nodup

def count (ms : List Member) (p : Nat) : Nat := (activeIn ms p).length

theorem erase_unique {ms : List Member} (h : KeysUnique ms) (k) : KeysUnique (eraseMember ms k) :=
  List.Nodup.sublist (List.Sublist.map _ List.filter_sublist) h

theorem put_unique {ms : List Member} (h : KeysUnique ms) (m : Member) : KeysUnique (putMember ms m) := by
  refine List.nodup_cons.2 ⟨?_, erase_unique h _⟩
  intro hm
  obtain ⟨x, hx, hk⟩ := List.mem_map.1 hm
  have := (List.mem_filter.1 hx).2
  simp [hk] at this

theorem count_cons (m : Member) (ms : List Member) (p : Nat) :
    count (m :: ms) p = (if m.pool = p ∧ m.active = true then 1 else 0) + count ms p := by
  unfold count activeIn
  by_cases h : m.pool = p ∧ m.active = true
  · rw [List.filter_cons_of_pos (by simp [h.1, h.2]), if_pos h, List.length_cons, Nat.add_comm]
  · rw [List.filter_cons_of_neg (by simpa using h), if_neg h, Nat.zero_add]

/-- Erasing a key removes its active row, if any, from the count of its pool. -/
theorem count_erase : ∀ {ms : List Member}, KeysUnique ms → ∀ (k : Nat × AccountId) (p : Nat),
    count (eraseMember ms k) p +
      (match getMember ms k.1 k.2 with
        | some m => if m.pool = p ∧ m.active = true then 1 else 0
        | none => 0) = count ms p
  | [], _, _, _ => rfl
  | m :: ms, h, k, p => by
    have hu : KeysUnique ms := (List.nodup_cons.1 h).2
    have hn : memberKey m ∉ ms.map memberKey := (List.nodup_cons.1 h).1
    have ih := count_erase hu k p
    by_cases hk : memberKey m = k
    · have he : eraseMember (m :: ms) k = ms := by
        unfold eraseMember
        rw [List.filter_cons_of_neg (by simp [hk])]
        refine List.filter_eq_self.2 fun x hx => ?_
        rw [bne_iff_ne]
        exact fun hc => hn (List.mem_map.2 ⟨x, hx, hc.trans hk.symm⟩)
      have hg : getMember (m :: ms) k.1 k.2 = some m := by
        unfold getMember; exact List.find?_cons_of_pos (by simp [hk])
      rw [he, hg, count_cons, Nat.add_comm]
    · have he : eraseMember (m :: ms) k = m :: eraseMember ms k := by
        unfold eraseMember; rw [List.filter_cons_of_pos (by simp [hk])]
      have hg : getMember (m :: ms) k.1 k.2 = getMember ms k.1 k.2 := by
        unfold getMember; exact List.find?_cons_of_neg (by simpa using hk)
      rw [he, hg, count_cons, count_cons, Nat.add_assoc, ih]

theorem get_spec {ms : List Member} {p : Nat} {a : AccountId} {m : Member}
    (h : getMember ms p a = some m) : m ∈ ms ∧ m.pool = p ∧ m.account = a := by
  have := List.find?_some h
  simp only [memberKey, beq_iff_eq, Prod.mk.injEq] at this
  exact ⟨List.mem_of_find?_eq_some h, this.1, this.2⟩

theorem get_put (ms : List Member) (m : Member) (p : Nat) (a : AccountId) :
    getMember (putMember ms m) p a = if memberKey m = (p, a) then some m else getMember ms p a := by
  unfold getMember putMember eraseMember
  by_cases h : memberKey m = (p, a)
  · rw [List.find?_cons_of_pos (by simp [h]), if_pos h]
  · rw [List.find?_cons_of_neg (by simpa using h), if_neg h, List.find?_filter]
    congr 1
    funext x
    by_cases hx : memberKey x = (p, a) <;> simp [hx, Ne.symm h]

end Iroha.Isi.Soracloud.Hf
