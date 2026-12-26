import Iroha.Isi.SorafsMarket.Token.CustodyTypes

/-! # Stream-token signer custody: the mutation -/

namespace Iroha.Isi.SorafsMarket.Token.Custody

def manage (p : Nat) : Perm := ⟨"CanManageSorafsStreamTokenCustody", [p]⟩

/-- `key_generation_advanced`. -/
def advanced (oldRev newRev oldKey newKey : Nat) : Option Bool :=
  if newRev < oldRev ∨ (newRev = oldRev ∧ newKey ≠ oldKey) ∨ (oldRev < newRev ∧ newKey = oldKey)
  then none else some (decide (oldRev < newRev))

/-- Policy generations are monotone and an equal generation keeps its digest. -/
def Policy.follows (p q : Policy) : Bool :=
  decide (q.polRev ≤ p.polRev) && decide (q.aPolRev ≤ p.aPolRev) &&
  (p.polRev != q.polRev || p.polDig == q.polDig) && (p.aPolRev != q.aPolRev || p.aPolDig == q.aPolDig)

/-- Any other identity change advances its policy generation. -/
def Policy.versioned (p q : Policy) (rotated : Bool) : Bool :=
  (p.polRev == q.polRev && p.polDig == q.polDig && p.ident == q.ident &&
      (rotated || p.handle == q.handle) || decide (q.polRev < p.polRev)) &&
  (p.aPolRev == q.aPolRev && p.aPolDig == q.aPolDig && p.aIdent == q.aIdent && p.terms == q.terms ||
      decide (q.aPolRev < p.aPolRev))

def Control.configure (o : Opaque) (c : Control) (p : Policy) : Option Control := do
  chk (o.policyOk p && c.valid o)
  chk (p.scope == c.policy.scope && p.provider == c.policy.provider)
  chk (p != c.policy)
  let s ← advanced c.policy.keyRev p.keyRev c.policy.key p.key
  let a ← advanced c.policy.aKeyRev p.aKeyRev c.policy.aKey p.aKey
  chk (p.follows c.policy)
  chk (p.versioned c.policy s)
  some ⟨p, c.next, c.pred, none, c.sRev && !s, c.aRev && !a⟩

/-- `configure_signer_custody_policy_v1`. -/
def configured (o : Opaque) (cur : Option Control) (p : Policy) : Option Control :=
  match cur with
  | none => if o.policyOk p then some ⟨p, 1, 0, none, false, false⟩ else none
  | some c => c.configure o p

/-- A key changes only to one that this provider never used on this side. -/
def State.newKey (s : State) (k : Nat × Bool × Nat) : Option (List (Nat × Bool × Nat)) :=
  if (s.keys.get k).isNone then some [k] else none

def State.keyPath (s : State) (cur : Option Rec) (k : Nat × Bool × Nat) (old : Policy → Nat) :
    Option (List (Nat × Bool × Nat)) :=
  match cur with
  | none => s.newKey k
  | some c =>
    if old c.state.policy = k.2.2 then
      if (s.keys.get k).any (fun i => i.revision != 0 && decide (i.revision ≤ c.revision)) then some []
      else none
    else s.newKey k

/-- `prepare_keys`. -/
def State.keyPaths (s : State) (cur : Option Rec) (pr : Nat) (p : Policy) :
    Option (List (Nat × Bool × Nat)) := do
  let x ← s.keyPath cur (pr, true, p.key) (·.key)
  let y ← s.keyPath cur (pr, false, p.aKey) (·.aKey)
  some (x ++ y)

/-- The transition one action prepares. -/
structure Next where
  state : Control
  keys : List (Nat × Bool × Nat)
  enrollment : Option Enrollment

def nextConfigure (s : State) (cur : Option Rec) (pr : Nat) (p : Policy) : Option Next := do
  chk (p.scope == s.op.scope && p.provider == pr && pr != 0)
  let c ← configured s.op (cur.map (·.state)) p
  let k ← s.keyPaths cur pr p
  some ⟨c, k, none⟩

/-- The approval anchor names the control that is still current. -/
def State.anchored (s : State) (b : Block) (c : Rec) (pr : Nat) (e : Enrollment) : Bool :=
  e.anchor.height != 0 && decide (e.anchor.height ≤ b.parents) &&
  (s.at_ pr e.anchor.height).any (fun r => s.op.digest r == s.op.digest c && r.state == c.state) &&
  e.anchor == ⟨e.anchor.height, s.op.hash e.anchor.height, s.op.digest c⟩

def nextEnroll (s : State) (b : Block) (cur : Option Rec) (pr : Nat) (e : Enrollment) :
    Option Next := do
  let c ← cur
  chk (s.anchored b c pr e)
  chk (s.op.enrolled e c.state.policy b.nowMs && e.seq == c.state.next && e.pred == c.state.pred &&
    !c.state.sRev && !c.state.aRev)
  let n ← addMax u64Max c.state.next 1
  some ⟨{ c.state with
    next := n
    pred := e.digest
    head := some ⟨e.digest, e.seq, e.anchor, c.state.policy.keyRev, c.state.policy.polRev,
      c.state.policy.polDig⟩ }, [], some e⟩

def nextRevoke (cur : Option Rec) (signer attester : Bool) : Option Next := do
  let c ← cur
  chk (signer && !c.state.sRev || attester && !c.state.aRev)
  some ⟨{ c.state with sRev := c.state.sRev || signer, aRev := c.state.aRev || attester }, [],
    c.enrollment⟩

def Args.next (x : Args) (s : State) (b : Block) (cur : Option Rec) : Option Next :=
  match x.action with
  | .configure p => nextConfigure s cur x.provider p
  | .enroll e => nextEnroll s b cur x.provider e
  | .revoke g t => nextRevoke cur g t

def Action.emergency : Action → Bool
  | .revoke _ _ => true
  | _ => false

def ordinal (cur : Option Rec) (h now : Nat) : Option Nat :=
  match cur with
  | none => some 0
  | some c =>
    if h < c.height ∨ now < c.at_ then none
    else if c.height = h then (if c.at_ = now then addMax u32Max c.ordinal 1 else none)
    else some 0

def Args.record (x : Args) (s : State) (b : Block) (a : AccountId) (o : Nat) (n : Next) : Rec :=
  ⟨x.provider, x.revision + 1, x.digest, s.op.request x a, b.height, o, b.nowMs, a, n.state,
    n.enrollment⟩

def putKeys (t : Table (Nat × Bool × Nat) Index) (i : Index) :
    List (Nat × Bool × Nat) → Table (Nat × Bool × Nat) Index
  | [] => t
  | k :: l => putKeys (t.put k i) i l

/-- The single publication. -/
def State.publish (s : State) (r : Rec) (ks : List (Nat × Bool × Nat)) : State :=
  { s with
    recs := s.recs.put (r.provider, r.revision) r
    heights := s.heights.put (r.provider, r.height, r.ordinal) (r.index s.op)
    keys := putKeys s.keys (r.index s.op) ks
    heads := s.heads.put r.provider (r.index s.op) }

/-- Every condition of a new transition. -/
def Args.applied (x : Args) (s : State) (b : Block) (a : AccountId) (cur : Option Rec) :
    Option State := do
  chk (decide (x.revision + 1 ≤ 8194) && (x.action.emergency || decide (x.revision + 1 ≤ 8192)))
  chk (b.parents + 1 == b.height && b.nowMs != 0 && decide (b.nowMs < u64Max))
  let o ← ordinal cur b.height b.nowMs
  let n ← x.next s b cur
  chk (n.state.valid s.op && scopeOk s.op n.state x.provider)
  chk ((s.recs.get (x.provider, x.revision + 1)).isNone &&
    (s.heights.get (x.provider, b.height, o)).isNone)
  some (s.publish (x.record s b a o n) n.keys)

/-- The compare-and-set coordinates name the current control. -/
def Args.current (x : Args) (s : State) (cur : Option Rec) : Bool :=
  match cur with
  | none => x.revision == 0 && x.digest == 0
  | some c => x.revision == c.revision && x.digest == s.op.digest c

/-- Exact replay of a retained transition by its original authority. -/
def Args.replays (x : Args) (s : State) (a : AccountId) (cur : Option Rec) : Bool :=
  cur.any (fun c => decide (x.revision < c.revision) &&
    (s.record x.provider (x.revision + 1)).any (fun r =>
      r.pred == x.digest && r.by_ == a && r.req == s.op.request x a))

def exec (b : Block) (a : AccountId) (x : Args) : Prog State Unit := do
  let w ← view
  require (w.ledger.account a && w.authz.holds a (manage x.provider)) .unauthorized
  require (w.fam.owners.get x.provider).isSome .notFound
  let cur ← expect (w.fam.active x.provider) .malformed
  if x.current w.fam cur then do
    let s ← expect (x.applied w.fam b a cur) .policy
    setFam s
  else require (x.replays w.fam a cur) .policy

theorem exec_ok (b a x w w') : (exec b a x).run w = .ok ((), w') ↔
    w.ledger.account a = true ∧ w.authz.holds a (manage x.provider) = true ∧
    (w.fam.owners.get x.provider).isSome = true ∧
    ∃ cur, w.fam.active x.provider = some cur ∧
      ((x.current w.fam cur = true ∧ ∃ s, x.applied w.fam b a cur = some s ∧
          w' = { w with fam := s }) ∨
       (x.current w.fam cur = false ∧ x.replays w.fam a cur = true ∧ w' = w)) := by
  isi_ok [exec]
  refine and_congr_right fun _ => and_congr_right fun _ => and_congr_right fun _ =>
    exists_congr fun cur => and_congr_right fun _ => ?_
  cases h : x.current w.fam cur <;> isi_ok [Bool.false_eq_true, if_false, if_true, false_and,
    true_and, false_or, or_false, reduceCtorEq]

theorem exec_within (b a x) : (exec b a x).Within Effects.tables := by
  unfold exec; effects

theorem exec_authority {b a x w w'} (h : (exec b a x).run w = .ok ((), w')) :
    w.ledger.account a = true ∧ w.authz.holds a (manage x.provider) = true ∧
    (w.fam.owners.get x.provider).isSome = true :=
  ⟨((exec_ok ..).1 h).1, ((exec_ok ..).1 h).2.1, ((exec_ok ..).1 h).2.2.1⟩

/-- What a new transition writes: one vacant record, one vacant height row, first-use key rows and
the head. -/
theorem applied_spec {x : Args} {s b a cur s'} (h : x.applied s b a cur = some s') :
    ∃ o n, x.next s b cur = some n ∧ n.state.valid s.op = true ∧
      s' = s.publish (x.record s b a o n) n.keys ∧
      s.recs.get (x.provider, x.revision + 1) = none ∧
      s.heights.get (x.provider, b.height, o) = none ∧ x.revision + 1 ≤ 8194 ∧
      (x.action.emergency = true ∨ x.revision + 1 ≤ 8192) := by
  simp only [Args.applied, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, Bool.and_eq_true, Bool.or_eq_true, decide_eq_true_eq,
    Option.isNone_iff_eq_none] at h
  obtain ⟨_, ⟨h1, h2⟩, _, _, o, _, n, hn, _, ⟨hv, _⟩, _, ⟨h3, h4⟩, rfl⟩ := h
  exact ⟨o, n, hn, hv, rfl, h3, h4, h1, h2⟩

end Iroha.Isi.SorafsMarket.Token.Custody
