import Iroha.Isi.SorafsMarket.Token.AuthorityTypes

/-! # Stream-token operation authority: Reserve, Complete and Expire -/

namespace Iroha.Isi.SorafsMarket.Token.Authority

def operate (p : Nat) : Perm := ⟨"CanOperateSorafsStreamToken", [p]⟩
def check_ (p : Nat) : Perm := ⟨"CanCheckSorafsStreamToken", [p]⟩
def manage (p : Nat) : Perm := ⟨"CanManageSorafsStreamTokenCustody", [p]⟩

/-- The exact directly signed instruction position. -/
structure Ctx where
  index : Option Nat
  /-- Outer entrypoint, inner call and signed transaction agree. -/
  direct : Bool
  tx : Nat
  entry : Option Nat

/-- `execution`: one exact directly signed instruction of the executing block. -/
def Ctx.exec (c : Ctx) (b : Block) (a : AccountId) : Option Exec := do
  let i ← c.index
  chk c.direct
  let e ← c.entry
  chk (b.height == b.parents + 1 && b.nowMs != 0 && decide (b.nowMs < u64Max))
  some ⟨b.height, c.tx, e, i, b.nowMs, a⟩

/-- Coordinates of one request. -/
structure Req where
  network : Nat
  provider : Nat
  rev : Nat
  dig : Nat
  /-- Digest of the whole signed instruction and account. -/
  digest : Nat

def has (w : World State) (a : AccountId) (p : Perm) : Bool := w.ledger.account a && w.authz.holds a p

def owns (w : World State) (a : AccountId) (p : Nat) : Bool :=
  w.fam.custody.owners.get p == some a

def operates (w : World State) (a : AccountId) (p : Nat) : Bool :=
  owns w a p && has w a (operate p)

def Req.bound (q : Req) (s : State) : Bool :=
  q.network == s.network && q.network != 0 && q.provider != 0

/-- `current_custody`: the exact current control, unchanged since the committed parent. -/
def Req.custody (q : Req) (s : State) (b : Block) : Option Custody.Rec := do
  let c ← (← s.custody.active q.provider)
  chk (c.revision == q.rev && s.custody.op.digest c == q.dig)
  chk (b.parents != 0)
  let r ← s.custody.at_ q.provider b.parents
  chk (s.custody.op.digest r == s.custody.op.digest c && r.state == c.state)
  chk (s.op.committed b.parents)
  some c

/-- `eligible_custody`. -/
def eligible (o : Opaque) (c : Custody.Rec) (record now : Nat) : Bool :=
  c.state.head.any (fun h => !c.state.sRev && !c.state.aRev &&
    decide (o.from_ c.state.policy ≤ now) && decide (now < o.until_ c.state.policy) &&
    h.digest == record && h.keyRev == c.state.policy.keyRev && h.polRev == c.state.policy.polRev &&
    h.polDig == c.state.policy.polDig)

/-- What one action appends: the row, the next head and whether the identifier is new. -/
structure Next where
  row : Row
  audit : Audit
  fence : Nat
  total : Nat
  active : Option Nat
  first : Bool

/-- Reservation deadline: one minute, the request or the policy, whichever is first. -/
def deadline (o : Opaque) (r : Reviewed) (c : Custody.Rec) (now : Nat) : Nat :=
  min (min (now + 60000) r.expires) (o.until_ c.state.policy)

def reserveOk (s : State) (q : Req) (r : Reviewed) (c : Custody.Rec) (h : Head) (now : Nat) :
    Bool :=
  r.valid s.op h.audit && eligible s.op c r.custody now && r.control == s.custody.op.digest c &&
  decide (r.issued ≤ now) && decide (now < r.expires) && h.active.isNone &&
  s.slot q.provider r.id == some none && decide (h.total < 65536) &&
  decide (h.revision + 2 ≤ 131072) && decide (now < deadline s.op r c now) &&
  decide (deadline s.op r c now < u64Max)

def reserveRow (s : State) (q : Req) (r : Reviewed) (c : Custody.Rec) (h : Head) (e : Exec) : Row :=
  let d := deadline s.op r c e.at_
  ⟨q.provider, c.revision, s.custody.op.digest c, r,
    ⟨s.op.reservation q.provider r (s.custody.op.digest c) (h.fence + 1) d e, h.fence + 1, d⟩,
    .reserved, e, none⟩

def nextReserve (s : State) (q : Req) (r : Reviewed) (c : Custody.Rec) (h : Head) (e : Exec) :
    Option Next := do
  chk (reserveOk s q r c h e.at_)
  some ⟨reserveRow s q r c h e, h.audit, h.fence + 1, h.fence + 1, some r.id, true⟩

/-- `StreamTokenCompleteRequestV1`. -/
structure Completion where
  reviewed : Reviewed
  reservation : Reservation
  audit : Audit
  response : Nat
  sigs : Nat

/-- The reserved row of the single active operation. -/
def State.openRow (s : State) (p id : Nat) (h : Head) : Option Rec := do
  let x ← (← s.slot p id)
  chk (h.active == some id && x.2.row.outcome == .reserved && x.2.revision == h.revision)
  some x.2

def completable (s : State) (k : Completion) (c : Custody.Rec) (x : Rec) (e : Exec) : Bool :=
  x.row.crev == c.revision && x.row.cdig == s.custody.op.digest c && x.row.reserved.by_ == e.by_ &&
  decide (x.row.reserved.height < e.height) && decide (e.at_ < x.row.reservation.expires) &&
  decide (e.at_ < x.row.reviewed.expires) && eligible s.op c x.row.reviewed.custody e.at_ &&
  k.reviewed == x.row.reviewed && k.reservation == x.row.reservation && k.reservation.id != 0 &&
  k.reservation.fence != 0 && k.reservation.expires != 0 &&
  k.audit.seq == k.reviewed.prev.seq + 1 && k.audit.digest != 0 &&
  k.audit.digest != k.reviewed.prev.digest && k.response != 0 && k.sigs != 0

def nextComplete (s : State) (q : Req) (k : Completion) (c : Custody.Rec) (h : Head) (e : Exec) :
    Option Next := do
  let x ← s.openRow q.provider k.reviewed.id h
  chk (completable s k c x e)
  some ⟨{ x.row with outcome := .completed k.audit k.response k.sigs e.at_, terminal := some e },
    k.audit, h.fence, h.total, none, false⟩

/-- `StreamTokenExpireV1`. -/
structure Expiry where
  id : Nat
  reservation : Reservation

/-- Stale or revoked custody, or an elapsed reservation. -/
def expirable (s : State) (k : Expiry) (c : Custody.Rec) (x : Rec) (now : Nat) : Bool :=
  k.id == x.row.reviewed.id && k.reservation == x.row.reservation && k.id != 0 &&
  k.reservation.id != 0 && k.reservation.fence != 0 && k.reservation.expires != 0 &&
  (x.row.crev != c.revision || x.row.cdig != s.custody.op.digest c || c.state.sRev || c.state.aRev ||
    decide (x.row.reservation.expires ≤ now))

def nextExpire (s : State) (q : Req) (k : Expiry) (c : Custody.Rec) (h : Head) (e : Exec) :
    Option Next := do
  let x ← s.openRow q.provider k.id h
  chk (expirable s k c x e.at_)
  some ⟨{ x.row with outcome := .expired, terminal := some e }, h.audit, h.fence, h.total, none,
    false⟩

/-! ## Publication -/

def State.publish (s : State) (p : Nat) (r : Rec) (h : Head) (first : Bool) : State :=
  { s with
    recs := s.recs.put (p, r.revision) r
    admissions := if first then s.admissions.put (p, r.row.reviewed.id) r.revision else s.admissions
    slots := s.slots.put (p, r.row.reviewed.id) r.revision
    heads := s.heads.put p h }

/-- `stage_transition`. -/
def State.stage (s : State) (p : Nat) (r : Rec) (h : Head) (first : Bool) : Option State := do
  chk (r.row.valid s.op p)
  chk (s.recs.get (p, r.revision)).isNone
  chk (if first then (s.admissions.get (p, r.row.reviewed.id)).isNone &&
      (s.slots.get (p, r.row.reviewed.id)).isNone
    else (s.slots.get (p, r.row.reviewed.id)).isSome)
  some (s.publish p r h first)

def Next.record (n : Next) (q : Req) (h : Head) : Rec := ⟨h.revision + 1, h.digest, q.digest, n.row⟩

def Next.head (n : Next) (o : Opaque) (q : Req) (h : Head) : Head :=
  ⟨h.revision + 1, o.digest (n.record q h), n.fence, n.audit, n.active, n.total⟩

/-- `apply` for the three journal actions. -/
def applied (s : State) (b : Block) (q : Req)
    (next : Custody.Rec → Head → Option Next) : Option State := do
  chk (q.bound s)
  let c ← q.custody s b
  let h ← s.head q.provider
  let n ← next c h
  s.stage q.provider (n.record q h) (n.head s.op q h) n.first

def exec (b : Block) (c : Ctx) (a : AccountId) (q : Req) (auth : World State → Bool)
    (next : State → Exec → Custody.Rec → Head → Option Next) : Prog State Unit := do
  let e ← expect (c.exec b a) .policy
  let w ← view
  require (auth w) .unauthorized
  let s ← expect (applied w.fam b q (next w.fam e)) .policy
  setFam s

theorem exec_ok (b c a q auth next w w') : (exec b c a q auth next).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ auth w = true ∧
      ∃ s, applied w.fam b q (next w.fam e) = some s ∧ w' = { w with fam := s } := by
  isi_ok [exec]

theorem exec_within (b c a q auth next) : (exec b c a q auth next).Within Effects.tables := by
  unfold exec; effects

def Reserve.exec (b : Block) (c : Ctx) (a : AccountId) (q : Req) (r : Reviewed) : Prog State Unit :=
  Authority.exec b c a q (fun w => operates w a q.provider) (fun s e k h => nextReserve s q r k h e)

def Complete.exec (b : Block) (c : Ctx) (a : AccountId) (q : Req) (k : Completion) :
    Prog State Unit :=
  Authority.exec b c a q (fun w => operates w a q.provider) (fun s e r h => nextComplete s q k r h e)

def Expire.exec (b : Block) (c : Ctx) (a : AccountId) (q : Req) (k : Expiry) : Prog State Unit :=
  Authority.exec b c a q (fun w => operates w a q.provider || has w a (manage q.provider))
    (fun s e r h => nextExpire s q k r h e)

theorem Reserve.ok_iff (b c a q r w w') : (Reserve.exec b c a q r).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ operates w a q.provider = true ∧
      ∃ s, applied w.fam b q (fun k h => nextReserve w.fam q r k h e) = some s ∧
        w' = { w with fam := s } := exec_ok ..

theorem Complete.ok_iff (b c a q k w w') : (Complete.exec b c a q k).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ operates w a q.provider = true ∧
      ∃ s, applied w.fam b q (fun r h => nextComplete w.fam q k r h e) = some s ∧
        w' = { w with fam := s } := exec_ok ..

theorem Expire.ok_iff (b c a q k w w') : (Expire.exec b c a q k).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧
      (operates w a q.provider || has w a (manage q.provider)) = true ∧
      ∃ s, applied w.fam b q (fun r h => nextExpire w.fam q k r h e) = some s ∧
        w' = { w with fam := s } := exec_ok ..

theorem Reserve.within (b c a q r) : (Reserve.exec b c a q r).Within Effects.tables :=
  exec_within _ _ _ _ _ _
theorem Complete.within (b c a q k) : (Complete.exec b c a q k).Within Effects.tables :=
  exec_within _ _ _ _ _ _
theorem Expire.within (b c a q k) : (Expire.exec b c a q k).Within Effects.tables :=
  exec_within _ _ _ _ _ _

end Iroha.Isi.SorafsMarket.Token.Authority
