import FastpqFieldDebit

/-! TransactionPayload and SignedTransaction slice decoder control flow.
Baseline 1d2221496371 used separate field functions. TransactionFields
stores a per-record flag byte and reacquires each live budget at the next
prefix, including after recursive payload and instruction decoders.

The interface parameterizes the unchanged child codecs, the empty archive
case (including its own guard), payload construction and attachment binding.
Child effects include the current TLS state. Schema and child-specific
diagnostics are outside this projection. Assume valid slice addresses,
synchronous return and the FieldDebit conditions within each prefix read. -/

namespace Fastpq.Security.TransactionFields
open FieldDebit
open NoritoProof (Bytes)
set_option maxRecDepth 8192
set_option maxHeartbeats 600000
noncomputable section

inductive Role where
  | signature | payload | multisig | witness
  | domain | authority | created | instructions | ttl | nonce | fee | metadata | attachments
  deriving DecidableEq, Repr

def codec : Role → Bool
  | .signature | .domain | .fee | .metadata => true
  | _ => false

def sanitize (f : UInt8) : UInt8 := if f = 130 then 130 else f &&& 2

structure Record where
  base : Nat
  bytes : Bytes
  flags : UInt8

def record (base : Nat) (bs : Bytes) (s : Tls) : Record := ⟨base,bs,s.effective⟩

abbrev Reader := Tls → Nat → UInt8 → Bytes → Return

def freeRead : Reader := fun s ptr flags bs =>
  previous s ⟨s.active,s.active,s.active⟩ 64 ptr flags bs

def methodRead : Reader := fun s ptr flags bs => charged s s.active 64 ptr flags bs

theorem lookup : freeRead = methodRead := by
  funext s ptr flags bs
  exact explicit _ ⟨s.active,s.active,s.active⟩ _ _ _ _ ⟨rfl,rfl,rfl⟩

inductive Failure where
  | length | ceiling | allocation | child | attachment
  deriving DecidableEq, Repr

structure Body where
  ptr : Nat
  bytes : Bytes
  stop : Nat

structure Taken where
  result : Except Failure Body
  tls : Tls

def afterRead (s : Tls) (r : Return) : Tls :=
  { s with payload := r.payload, thread := { s.thread with store := r.store } }

/-- Both checked additions precede the body slice. -/
def extent (r : Record) (off hdr n : Nat) : Except Failure Body :=
  let start := off + hdr
  let stop := start + n
  if start ≥ 2^64 then .error .length
  else if stop ≥ 2^64 then .error .length
  else if stop ≤ r.bytes.length then
    .ok ⟨r.base+start,(r.bytes.drop start).take n,stop⟩
  else .error .length

/-- take_prefixed_slice. Even when the declared body is truncated, the
successful length read has already debited the caller's counters. -/
def takeField (read : Reader) (r : Record) (off : Nat) (s : Tls) : Taken :=
  if off ≤ r.bytes.length then
    let h := read s (r.base+off) r.flags (r.bytes.drop off)
    let out := afterRead s h
    match h.reply with
    | .lengthMismatch => ⟨.error .length,out⟩
    | .fieldLimit => ⟨.error .ceiling,out⟩
    | .allocationLimit => ⟨.error .allocation,out⟩
    | .ok n hdr => ⟨extent r off hdr n,out⟩
  else ⟨.error .length,s⟩

theorem truncated (read : Reader) (r : Record) (off : Nat) (s : Tls) (n hdr : Nat)
    (within : off ≤ r.bytes.length)
    (ok : (read s (r.base+off) r.flags (r.bytes.drop off)).reply = .ok n hdr)
    (short : r.bytes.length < off + hdr + n) :
    takeField read r off s =
      ⟨.error .length,afterRead s (read s (r.base+off) r.flags (r.bytes.drop off))⟩ := by
  simp [takeField,within,ok,extent,Nat.not_le.mpr short]

theorem bodyLength (r : Record) (off hdr n : Nat) (b : Body)
    (ok : extent r off hdr n = .ok b) :
    b.bytes.length = n ∧ b.stop = off+hdr+n ∧ b.stop < 2^64 := by
  simp only [extent] at ok
  split at ok
  · contradiction
  split at ok
  · contradiction
  split at ok
  · cases ok
    simp only [List.length_take,List.length_drop]
    exact ⟨Nat.min_eq_left (by omega),trivial,by omega⟩
  · contradiction

/-- PayloadCtxState::absorb_nested_access on a 64-bit host. -/
def absorb (p : Payload) (q : Payload) : Payload :=
  if q.high = 0 then p
  else if q.base = p.base ∧ q.len = p.len then { p with high := max p.high q.high }
  else if p.base ≤ q.base ∧ q.base - p.base < p.len then
    let stop := min (2^64-1) (q.base-p.base+q.high)
    if stop > p.high then { p with high := min p.len stop } else p
  else p

def enter (s : Tls) (b : Body) : Tls :=
  let f := sanitize s.effective
  { s with payload := some ⟨b.ptr,b.bytes.length,0,some f⟩, selected := some f }

def leave (s out : Tls) : Tls :=
  let p := match s.payload, out.payload with
    | some parent, some child => some (absorb parent child)
    | parent, _ => parent
  { out with payload := p, selected :=
      if s.selected = some (sanitize s.effective) then out.selected else s.selected }

variable {α : Type}

abbrev Child (α : Type) := Role → Nat → Bytes → Tls → Option (α × Nat) × Tls

structure Services (α : Type) where
  decode : Child α
  empty : Role → Tls → Option α × Tls
  archivedZero : Role → Bool
  construct : List (Role × α) → α
  bindAttachments : α → Tls → Bool × Tls

/-- Old require_full_consumption is true at this call site. Codec fields
always check used explicitly. -/
abbrev Exact := Nat → Nat → Bool

def oldExact : Exact := fun used len => !(true && used != len)
def newExact : Exact := fun used len => !(used != len)

theorem consumption : oldExact = newExact := by
  funext u n
  simp [oldExact,newExact]

def consume (exactly : Exact) (b : Body) (v : Option (α × Nat)) : Except Failure α :=
  match v with
  | none => .error .child
  | some (x,n) => if exactly n b.bytes.length then .ok x else .error .length

theorem complete (b : Body) (x : α) (used : Nat) :
    consume newExact b (some (x,used)) = .ok x ↔ used = b.bytes.length := by
  simp [consume,newExact]

def decode (ops : Services α) (exactly : Exact) (role : Role) (b : Body)
    (s : Tls) : Except Failure α × Tls :=
  if codec role then
    let r := ops.decode role b.ptr b.bytes s
    (consume newExact b r.1,r.2)
  else if b.bytes.isEmpty then
    if ops.archivedZero role then
      let r := ops.empty role s
      (r.1.elim (.error .child) Except.ok,r.2)
    else (.error .length,s)
  else
    let r := ops.decode role b.ptr b.bytes (enter s b)
    let value := consume exactly b r.1
    let out := match value with
      | .error _ => r.2
      | .ok _ => { r.2 with payload := mark b.ptr b.bytes.length r.2.payload }
    (value,leave s out)

/-- The attempted offsets and the successfully decoded values are proof
observations. Rust holds only its cursor and the individual field values. -/
structure Cursor (α : Type) where
  tls : Tls
  offset : Nat := 0
  attempted : List (Role × Nat) := []
  values : List (Role × α) := []
  failed : Option Failure := none

def layout (flags : UInt8) (body : Cursor α → Cursor α) (c : Cursor α) : Cursor α :=
  if c.failed.isSome then c
  else
    let saved := c.tls.selected
    let out := body { c with tls := { c.tls with selected := some (sanitize flags) } }
    { out with tls := { out.tls with selected := saved } }

theorem restored (flags : UInt8) (body : Cursor α → Cursor α) (c : Cursor α) :
    (layout flags body c).tls.selected = c.tls.selected := by
  unfold layout
  split <;> rfl

/-- The offset advances only after slicing succeeds, before calling the
child. Failed child decoding retains all prefix and child effects. -/
def field (read : Reader) (exactly : Exact) (ops : Services α) (r : Record)
    (role : Role) (c : Cursor α) : Cursor α :=
  let t := takeField read r c.offset c.tls
  let begun := { c with tls := t.tls, attempted := c.attempted ++ [(role,c.offset)] }
  match t.result with
  | .error e => { begun with failed := some e }
  | .ok b =>
    let v := decode ops exactly role b t.tls
    let next := { begun with offset := b.stop, tls := v.2 }
    match v.1 with
    | .error e => { next with failed := some e }
    | .ok x => { next with values := c.values ++ [(role,x)] }

def step (read : Reader) (exactly : Exact) (ops : Services α) (r : Record)
    (c : Cursor α) (role : Role) : Cursor α :=
  if c.failed.isSome then c
  else if role = .instructions then layout r.flags (field read exactly ops r role) c
  else field read exactly ops r role c

theorem badChild (read : Reader) (exactly : Exact) (ops : Services α) (r : Record)
    (c : Cursor α) (role : Role) (b : Body) (s : Tls) (err : Failure) (out : Tls)
    (taken : takeField read r c.offset c.tls = ⟨.ok b,s⟩)
    (failed : decode ops exactly role b s = (.error err,out)) :
    let next := field read exactly ops r role c
    next.offset = b.stop ∧ next.failed = some err ∧ next.tls = out ∧ next.values = c.values := by
  simp [field,taken,failed]

abbrev Walker (α : Type) := Services α → Record → List Role → Cursor α → Cursor α

def former (ops : Services α) (r : Record) : List Role → Cursor α → Cursor α
  | [], c => c
  | role::rest, c =>
    if c.failed.isSome then c
    else former ops r rest (step freeRead oldExact ops r c role)

def current (ops : Services α) (r : Record) (roles : List Role) (c : Cursor α) : Cursor α :=
  roles.foldl (step methodRead newExact ops r) c

theorem stopped (ops : Services α) (r : Record) (roles : List Role) (c : Cursor α)
    (bad : c.failed.isSome = true) : current ops r roles c = c := by
  unfold current
  induction roles with
  | nil => rfl
  | cons role roles ih =>
    rw [List.foldl_cons,show step methodRead newExact ops r c role = c by simp [step,bad],ih]

/-- Reacquisition uses the latest TLS state on every iteration. No
assumption equates the state of two distinct prefix reads. -/
theorem walk : @former α = @current α := by
  funext ops r roles c
  induction roles generalizing c with
  | nil => rfl
  | cons role roles ih =>
    rw [former]
    split
    · next h => exact (stopped ops r _ c h).symm
    · rw [ih,lookup,consumption]
      rfl

def finish (r : Record) (c : Cursor α) : Cursor α :=
  if c.failed.isSome then c
  else if c.offset = r.bytes.length then
    { c with tls := { c.tls with payload := mark r.base c.offset c.tls.payload } }
  else { c with failed := some .length }

def bindPayload (ops : Services α) (c : Cursor α) : Cursor α :=
  if c.failed.isSome then c
  else
    let x := ops.bindAttachments (ops.construct c.values) c.tls
    { c with tls := x.2, failed := if x.1 then none else some .attachment }

theorem trailing (ops : Services α) (r : Record) (c : Cursor α)
    (live : c.failed = none) (extra : c.offset < r.bytes.length) :
    bindPayload ops (finish r c) = { c with failed := some .length } := by
  simp [bindPayload,finish,live,Nat.ne_of_lt extra]

theorem bind_exact (ops : Services α) (r : Record) (c : Cursor α)
    (live : c.failed = none) (done : c.offset = r.bytes.length) :
    let marked := { c.tls with payload := mark r.base c.offset c.tls.payload }
    let call := ops.bindAttachments (ops.construct c.values) marked
    let out := bindPayload ops (finish r c)
    out.tls = call.2 ∧ (out.failed = none ↔ call.1 = true) := by
  simp [bindPayload,finish,live,done]

def payloadOrder : List Role :=
  [.domain,.authority,.created,.instructions,.ttl,.nonce,.fee,.metadata,.attachments]

/-- Restore layout before the exact-length check and descriptor binding. -/
def payload (run : Walker α) (ops : Services α) (base : Nat) (bs : Bytes) (s : Tls) :=
  let r := record base bs s
  let c := layout r.flags (run ops r payloadOrder) { tls := s }
  bindPayload ops (finish r c)

theorem payload_eq (ops : Services α) (base : Nat) (bs : Bytes) (s : Tls) :
    payload former ops base bs s = payload current ops base bs s := by rw [walk]

/-- Install the recursive payload call in the envelope's child interface.
The slice kernel still verifies the child's consumed length. -/
def nested (run : Walker α) (ops : Services α) : Services α :=
  { ops with decode := fun role ptr bytes s =>
      if role = .payload then
        let p := payload run ops ptr bytes s
        (if p.failed.isSome then none else some (ops.construct p.values,p.offset),p.tls)
      else ops.decode role ptr bytes s }

/-- Signature uses the codec before entering the guard. Finish the signed
envelope inside the guard, unlike the payload itself. -/
def signed (run : Walker α) (ops : Services α) (base : Nat) (bs : Bytes) (s : Tls) :=
  let r := record base bs s
  let service := nested run ops
  let first := run service r [.signature] { tls := s }
  layout r.flags (fun c => finish r (run service r [.payload,.multisig,.witness] c)) first

theorem signed_eq (ops : Services α) (base : Nat) (bs : Bytes) (s : Tls) :
    signed former ops base bs s = signed current ops base bs s := by rw [walk]

end
end Fastpq.Security.TransactionFields
