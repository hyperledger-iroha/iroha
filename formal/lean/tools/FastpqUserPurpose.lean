import FastpqEffectWire
import FastpqFundedAuthority

/-! Direct user authorization for one resolved transfer in
`smartcontracts/isi/asset.rs::transfer_authorization_digest`.
The actor is both debit owner and transcript authority. It can be
distinct from the debited account. Each asset includes its own resolved
scope. The quantity retains its original canonical mantissa and scale.
The six root schema identifiers are from the corresponding owned types. -/
namespace Fastpq.Security.UserPurpose
open NoritoProof (Bytes)
open TransactionAuth (Account actorId)
open GrantLookup (Key)
open FundedTape (Quantity)
open TransferPolicy (Asset)
open SourceAdmission (Hash)
open IteratorExecution (Request)
open TransferWire (account definition scope triple untriple)
open StatementBinding (frame field)
open DecoderRefinement (writeLE)
open PaymentDigest (payment)
set_option maxRecDepth 16384
set_option maxHeartbeats 1700000
set_option exponentiation.threshold 608

def domain := "iroha:fastpq:quantity-authorization:v1".toUTF8.data.toList ++ [0]

def debitSchema : Bytes := [110,1,132,118,137,23,99,26,75,234,46,9,172,169,146,117]
def transcriptSchema : Bytes := [146,66,159,226,192,240,30,40,15,205,188,60,247,116,34,95]
def sourceSchema : Bytes := [134,42,125,119,7,93,77,35,255,108,18,97,219,2,120,17]
def controlSchema : Bytes := [39,1,81,211,240,107,68,62,58,84,213,117,218,180,206,206]
def actorSchema : Bytes := [96,232,20,115,174,208,161,39,111,28,87,118,208,246,156,56]
def bindingsSchema : Bytes := [155,6,104,116,237,25,243,106,13,254,233,154,89,141,183,128]

def text (s : String) := field s.toUTF8.data.toList

def debit (a : Account) :=
  frame debitSchema (field (text "user") ++ field ([1] ++ field (account a)))

def transcript := frame transcriptSchema
  (triple (text "transaction") (text "asset transfer") (writeLE 8 0))
def source := frame sourceSchema (field (text "User") ++ field (writeLE 8 0))
def control := frame controlSchema (field (text "Enforce") ++ field (text "implicit-receive"))

/-- At a standalone AccountId root the codec uses layout flags zero. -/
def actorHeader (body : Bytes) : Bytes :=
  [78,82,84,48,0,0] ++ actorSchema ++ [0] ++ writeLE 8 body.length ++
    writeLE 8 (Sumeragi.NoritoChecksum.crc64 body).toNat ++ [0]

def authority (a : Account) := actorHeader (account a) ++ account a

def asset (k : Key) := triple (account k.account) (definition k.definition) (scope k.scope)

def bindings (l r : Key) (q : Quantity) :=
  frame bindingsSchema
    (writeLE 8 1 ++ field (triple (asset l) (asset r) (EffectQuantity.body q)))

def frames (a : Account) (l r : Key) (q : Quantity) :=
  [debit a,transcript,source,control,authority a,bindings l r q]

def delimited (f : Bytes) := writeLE 8 f.length ++ f

def preimage (a : Account) (l r : Key) (q : Quantity) :=
  domain ++ (frames a l r q).flatMap delimited

def digest (a : Account) (l r : Key) (q : Quantity) : Hash :=
  HashWriter.new payment (preimage a l r q)

/-- Recover typed fields from the numeric equality atoms of the admission
request. The projection on actual fixed-width identifiers is exact. -/
def recoverActor (n : Nat) := TransferWire.fixed 50 (FundedAuthority.bytes 50 n)

def recoverKey (x : Asset) : Key :=
  ⟨recoverActor x.account,TransferWire.fixed 16 (FundedAuthority.bytes 16 x.definition),x.scope⟩

theorem actor (a : Account) : recoverActor (actorId a) = a := by
  have read : FundedAuthority.bytes 50 (actorId a) = a.toList := by
    simpa only [Vector.length_toList,actorId] using FundedAuthority.read_name a.toList
  rw [recoverActor,read,TransferWire.fixed_eq]

theorem key (x : Key) : recoverKey x.project = x := by
  have read : FundedAuthority.bytes 16 (GrantLookup.defId x.definition) = x.definition.toList := by
    simpa only [Vector.length_toList,GrantLookup.defId] using
      FundedAuthority.read_name x.definition.toList
  simp only [recoverKey,Key.project,actor,read,TransferWire.fixed_eq]

/-- Remove the extra powers of ten introduced by normalization. -/
def strip : Nat → Nat → Quantity
  | 0, n => ⟨n,0⟩
  | s+1, n =>
    if n % 10 = 0 then strip s (n/10)
    else ⟨n,⟨(s+1)%29,Nat.mod_lt _ (by decide)⟩⟩

private theorem stripped (q : Quantity) (ok : FundedBinding.canonical q = true) (k : Nat) :
    strip (q.scale.val+k) (q.magnitude * 10^k) = q := by
  induction k with
  | zero =>
    obtain ⟨n,⟨s,hs⟩⟩ := q
    simp only [FundedBinding.canonical,decide_eq_true_eq] at ok
    simp only [Nat.add_zero,Nat.pow_zero,Nat.mul_one]
    cases s with
    | zero => rfl
    | succ d =>
      have ne : n % 10 ≠ 0 := by omega
      rw [strip]
      simp [ne,Nat.mod_eq_of_lt hs]
  | succ k ih =>
    rw [← Nat.add_assoc,Nat.pow_succ,← Nat.mul_assoc,strip]
    simp only [Nat.mul_mod_left,↓reduceIte,Nat.mul_div_cancel _ (by decide : 0 < 10),ih]

theorem quantity {q : Quantity} (ok : EffectQuantity.Valid q) :
    strip 28 q.raw = q := by
  have h := stripped q ok.2 (28-q.scale.val)
  rw [show q.scale.val + (28-q.scale.val) = 28 by omega] at h
  exact h

def purpose (a : Nat) (l r : Asset) (u : QuantityWords.Units) : Hash :=
  digest (recoverActor a) (recoverKey l) (recoverKey r) (strip 28 (EffectSelection.amount u))

def specialize (q : Request) : Request :=
  {q with ctx := {q.ctx with selection := {q.ctx.selection with purpose := purpose}}}

theorem projected (a : Account) (l r : Key) {q : Quantity} {u : QuantityWords.Units}
    (ok : EffectQuantity.Valid q) (same : EffectSelection.amount u = q.raw) :
    purpose (actorId a) l.project r.project u = digest a l r q := by
  rw [purpose,actor,key,key,same,quantity ok]

theorem selected {q t lim b d} (checked : FundedBinding.Checked (specialize q) t lim b)
    (signed : FundedBinding.Signed (specialize q) t lim b d) :
    b.effect.purpose = digest d.tx.payload.authority b.input.left b.input.right
      b.effect.op.values.amount := by
  have ok := (EffectWire.valid (checked.inputs _ (List.mem_of_getElem? checked.effect))).1
  have value : EffectSelection.amount b.entry.amount = b.input.quantity :=
    (FundedStatement.ready checked.prepared).values.1
  obtain ⟨_,l,r,v,op,_,eq⟩ := checked.transfer
  refine signed.2.2.2.2.trans (projected _ _ _ ok (value.trans ?_))
  rw [eq,op]
  rfl

/-- Replace the effect amount with the exact decimal carried by the
signed transfer. The wire may leave the source scope open for routing. -/
theorem transaction {q t lim b d stmt} {x : TransferWire.Fields}
    (checked : FundedBinding.Checked (specialize q) t lim b)
    (signed : FundedBinding.Signed (specialize q) t lim b d)
    (paths : PaymentAuthorization.AtPaths
      (FundedBinding.install (specialize q) t lim b).ctx.request stmt d)
    (valid : TransferWire.Valid x) (action : TransferWire.project x = d.action) :
    x.source = b.input.left.account ∧ x.definition = b.input.left.definition ∧
    (x.scope = none ∨ x.scope = b.input.left.scope) ∧
    x.destination = b.input.right.account ∧ x.definition = b.input.right.definition ∧
    EffectQuantity.body b.effect.op.values.amount = TransferWire.decimal x.amount ∧
    b.effect.purpose = digest d.tx.payload.authority b.input.left b.input.right
      (EffectQuantity.restore x.amount) := by
  have owner := paths.owner
  have recipient := paths.recipient
  have defn := paths.definition
  have routeScope := paths.scope
  have amt := paths.quantity
  rw [← action] at owner recipient defn routeScope amt
  have sourceDef : x.definition = b.input.left.definition := GrantLookup.def_eq.mp defn
  obtain ⟨tok,l,r,v,op,same,eq⟩ := checked.transfer
  have otherDef : b.input.left.definition = b.input.right.definition := by
    rw [eq];exact same
  have value : EffectSelection.amount b.entry.amount = b.input.quantity :=
    (FundedStatement.ready checked.prepared).values.1
  have canonical := (EffectWire.valid (checked.inputs _ (List.mem_of_getElem? checked.effect))).1
  have sameRaw : b.effect.op.values.amount.raw = x.amount.units := by
    apply Eq.trans _ (amt.trans value).symm
    rw [eq,op]; rfl
  have compatible := EffectQuantity.compatible canonical valid.2.2.1 sameRaw
  refine ⟨TransactionAuth.actor_eq owner,sourceDef,?_,TransactionAuth.actor_eq recipient,
    sourceDef.trans otherDef,compatible,?_⟩
  · by_cases empty : x.scope = none
    · exact Or.inl empty
    exact Or.inr (congrArg Asset.scope (routeScope empty))
  · have original := EffectQuantity.recover canonical
    rw [compatible,EffectQuantity.read,TransferWire.read_decimal valid.2.2.1] at original
    rw [original]
    exact selected checked signed

def chunks (fs : List Bytes) : List Bytes :=
  domain :: fs.flatMap fun f => [writeLE 8 f.length,f]

private theorem parts (fs : List Bytes) :
    (fs.flatMap fun f => [writeLE 8 f.length,f]).flatten = fs.flatMap delimited := by
  induction fs with
  | nil => rfl
  | cons f fs ih => simp only [List.flatMap_cons,List.flatten_append,ih,
      List.flatten_cons,List.flatten_nil,List.append_nil,delimited]

theorem stream (a : Account) (l r : Key) (q : Quantity) :
    HashWriter.newFromWriter payment (chunks (frames a l r q)) (.ok () : Except Unit Unit) =
      .ok (digest a l r q) := by
  rw [HashWriter.writer_success,chunks,List.flatten_cons,parts]
  rfl

/-- Quota includes a fixed reservation of 64 followed by the six
eight-byte delimiters and the complete frames. -/
def reserve : Nat → List Bytes → Option Nat
  | n, [] => some n
  | n, f::fs => if f.length + 8 ≤ n then reserve (n - (f.length + 8)) fs else none

theorem charged (n : Nat) (fs : List Bytes) :
    reserve n fs =
      let cost := (fs.flatMap delimited).length
      if cost ≤ n then some (n-cost) else none := by
  induction fs generalizing n with
  | nil => simp [reserve]
  | cons f fs ih =>
    simp only [reserve,ih,List.flatMap_cons,List.length_append,delimited,TransferWire.written]
    repeat' first | split | omega | (congr 1;omega) | rfl

def readKey (bs : Bytes) : Key :=
  let key := untriple bs
  ⟨TransferWire.readAccount key.1,TransferWire.readDefinition key.2.1,TransferWire.readScope key.2.2⟩

theorem read_key (k : Key) : readKey (asset k) = k := by
  simp only [readKey,asset,TransferWire.untriple_eq,TransferWire.read_account,
    TransferWire.read_definition,TransferWire.read_scope]

private theorem inline_size {bs : Bytes} {n : Nat} (size : bs.length = n) (small : n < 128) :
    (field bs).length = 1 + n := by
  rw [field,List.length_append,size,NoritoProof.digits]
  simp only [small,↓reduceIte]
  rfl

private theorem sizes (a : Account) :
    (debit a).length = 107 ∧ (authority a).length = 98 := by
  have ac : (account a).length = 58 := by simp [account,TransferWire.written]
  have opt : ([1] ++ field (account a)).length = 60 := by
    rw [List.length_append,inline_size ac (by decide)]
    rfl
  constructor
  · rw [debit,frame,List.length_append,List.length_append,inline_size opt (by decide)]
    rfl
  · rw [authority,List.length_append,ac]
    rfl

def lead (a : Account) :=
  domain ++ (delimited (debit a) ++ (delimited transcript ++ (delimited source ++ delimited control)))

theorem lead_size (a : Account) : (lead a).length = 378 := by
  simp only [lead,delimited,List.length_append,TransferWire.written,(sizes a).1]
  decide

def recover (bs : Bytes) : Account × Key × Key × Quantity :=
  let rest := bs.drop 378
  let actor := TransferWire.readAccount (((rest.drop 8).take 98).drop 40)
  let body := (((rest.drop 106).drop 8).drop 40).drop 8
  let triple := untriple (TransferWire.splitField body).1
  (actor, readKey triple.1, readKey triple.2.1, EffectQuantity.read triple.2.2)

private theorem drop {l : Bytes} {n : Nat} (len : l.length = n) (ys : Bytes) :
    (l ++ ys).drop n = ys := len ▸ List.drop_left

theorem recovered (a : Account) (l r : Key) {q : Quantity} (ok : EffectQuantity.Valid q) :
    recover (preimage a l r q) = (a,l,r,q) := by
  have front : preimage a l r q =
      lead a ++ (delimited (authority a) ++ delimited (bindings l r q)) := by
    simp only [preimage,frames,List.flatMap_cons,List.flatMap_nil,lead,
      List.append_assoc,List.append_nil]
  have size : (delimited (authority a)).length = 106 := by
    rw [delimited,List.length_append,TransferWire.written,(sizes a).2]
  have auth : (((delimited (authority a) ++ delimited (bindings l r q)).drop 8).take 98).drop 40 =
      account a := by
    rw [delimited,List.append_assoc,drop (TransferWire.written ..),← (sizes a).2,
      List.take_left,authority,drop (show (actorHeader (account a)).length = 40 from rfl)]
  have leg : (((delimited (bindings l r q)).drop 8).drop 40).drop 8 =
      field (triple (asset l) (asset r) (EffectQuantity.body q)) := by
    rw [delimited,drop (TransferWire.written ..),bindings,frame,
      drop (show (StatementBinding.header bindingsSchema _).length = 40 from rfl),
      drop (TransferWire.written ..)]
  simp only [recover,front,drop (lead_size a),auth,drop size,leg,TransferWire.read_account,
    TransferWire.split_single,TransferWire.untriple_eq,read_key,EffectQuantity.recover ok]

theorem exact_inputs {a a' l l' r r' q q'} (left : EffectQuantity.Valid q)
    (right : EffectQuantity.Valid q') :
    preimage a l r q = preimage a' l' r' q' ↔ a = a' ∧ l = l' ∧ r = r' ∧ q = q' := by
  constructor
  · intro h
    simpa only [recovered _ _ _ left,recovered _ _ _ right,Prod.mk.injEq] using congrArg recover h
  · rintro ⟨rfl,rfl,rfl,rfl⟩
    rfl

/-- `direct_frame` already selected the owner's slot. A populated entry
can only have arisen from a successful direct computation for that owner. -/
structure Memo where
  source : Key
  destination : Key
  mantissa : UInt64
  scale : Fin 29
  value : Hash

def saved (l r : Key) (q : Quantity) : Memo :=
  ⟨l,r,q.magnitude.toUInt64,q.scale,digest l.account l r q⟩

def ValidSlot : Option Memo → Prop
  | none => True
  | some x => ∃ l r, ∃ q : Quantity, q.magnitude < 2^64 ∧ x = saved l r q

def direct (slot : Option Memo) (a : Account) (l r : Key) (q : Quantity) :
    Option Memo × Hash :=
  if a = l.account ∧ q.magnitude < 2^64 then
    match slot with
    | none => (some (saved l r q),digest a l r q)
    | some x =>
      if x.source = l ∧ x.destination = r ∧ x.mantissa.toNat = q.magnitude ∧ x.scale = q.scale
        then (slot,x.value) else (slot,digest a l r q)
  else (slot,digest a l r q)

theorem cached {slot : Option Memo} (ok : ValidSlot slot) (a : Account) (l r : Key) (q : Quantity) :
    ValidSlot (direct slot a l r q).1 ∧ (direct slot a l r q).2 = digest a l r q := by
  unfold direct
  split
  · rename_i allowed
    cases slot with
    | none => exact ⟨⟨l,r,q,allowed.2,rfl⟩,rfl⟩
    | some x =>
      simp only
      split
      · rename_i exactHit
        refine ⟨ok,?_⟩
        obtain ⟨s,t,v,small,rfl⟩ := ok
        simp only [saved,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt small] at exactHit
        obtain ⟨rfl,rfl,mag,scale⟩ := exactHit
        have eq : v = q := by cases v; cases q; exact (Quantity.mk.injEq ..).mpr ⟨mag,scale⟩
        rw [allowed.1,eq]
        rfl
      · exact ⟨ok,rfl⟩
  · exact ⟨ok,rfl⟩

private theorem pairs (bs : Bytes) : (bs.flatMap fun b => [1,b]).length = 2*bs.length := by
  induction bs with
  | nil => rfl
  | cons b bs ih => simp [ih];omega

def extra (k : Key) : Nat := if k.scope.isSome then 10 else 0

theorem asset_size (k : Key) : (asset k).length = 97 + extra k := by
  have ac : (account k.account).length = 58 := by simp [account,TransferWire.written]
  have defn : (definition k.definition).length = 32 := by rw [definition,pairs];simp
  rw [asset,triple,List.length_append,List.length_append,inline_size ac (by decide),
    inline_size defn (by decide),extra]
  cases k.scope with
  | none => rfl
  | some i =>
    have s : (scope (some i)).length = 14 := by simp [scope,TransferWire.written]
    rw [inline_size s (by decide)]
    rfl

private theorem two {bs : Bytes} (small : bs.length < 128^2) (large : 128 ≤ bs.length) :
    (field bs).length = 2 + bs.length := by
  rw [field,List.length_append,← TransferWire.extend small (by decide) (by omega),
    NoritoProof.digits,NoritoProof.digits]
  simp only [show ¬bs.length < 128 by omega,show bs.length/128 < 128 by omega,↓reduceIte]
  rfl

theorem binding_size (l r : Key) {q : Quantity} (ok : EffectQuantity.Valid q) :
    (bindings l r q).length = 257 + extra l + extra r + (EffectQuantity.decimal q).width := by
  let d := EffectQuantity.decimal q
  have small : d.width ≤ 64 := (EffectQuantity.valid ok).1
  have mag : (writeLE 4 d.width ++ writeLE d.width d.mantissa).length = 4+d.width := by
    simp only [List.length_append,TransferWire.written]
  have amount : (EffectQuantity.body q).length = 10+d.width := by
    change (TransferWire.decimal d).length = _
    rw [TransferWire.decimal,List.length_append,inline_size mag (by omega),
      inline_size (TransferWire.written ..) (by decide)]
    omega
  have left : extra l ≤ 10 := by unfold extra;split <;> decide
  have right : extra r ≤ 10 := by unfold extra;split <;> decide
  have tripleSize : (triple (asset l) (asset r) (EffectQuantity.body q)).length =
      207 + extra l + extra r + d.width := by
    rw [triple,List.length_append,List.length_append,inline_size (asset_size l) (by omega),
      inline_size (asset_size r) (by omega),inline_size amount (by omega)]
    omega
  rw [bindings,frame,List.length_append,show (StatementBinding.header bindingsSchema _).length =
    40 from rfl,List.length_append,TransferWire.written,
    two (by rw [tripleSize];omega) (by rw [tripleSize];omega),tripleSize]
  change _ = 257 + extra l + extra r + d.width
  omega

theorem size (a : Account) (l r : Key) {q : Quantity} (ok : EffectQuantity.Valid q) :
    (preimage a l r q).length = 749 + extra l + extra r + (EffectQuantity.decimal q).width := by
  have front : preimage a l r q =
      lead a ++ (delimited (authority a) ++ delimited (bindings l r q)) := by
    simp only [preimage,frames,List.flatMap_cons,List.flatMap_nil,lead,
      List.append_assoc,List.append_nil]
  rw [front,List.length_append,lead_size,List.length_append,delimited,delimited,
    List.length_append,List.length_append,TransferWire.written,TransferWire.written,
    (sizes a).2,binding_size l r ok]
  omega

def remaining (limit : UInt64) (fs : List Bytes) :=
  if 64 ≤ limit.toNat then reserve (limit.toNat - 64) fs else none

theorem quota (limit : UInt64) (a : Account) (l r : Key) (q : Quantity) :
    (remaining limit (frames a l r q)).isSome = true ↔
      (preimage a l r q).length + 25 ≤ limit.toNat := by
  have domainSize : domain.length = 39 := by decide
  simp only [remaining,charged,preimage,List.length_append,domainSize]
  split
  · split
    · exact iff_of_true rfl (by omega)
    · exact iff_of_false (by decide) (by omega)
  exact iff_of_false (by decide) (by omega)

theorem unbounded (a : Account) (l r : Key) {q : Quantity} (ok : EffectQuantity.Valid q) :
    (remaining 18446744073709551615 (frames a l r q)).isSome = true := by
  rw [quota,size a l r ok]
  have left : extra l ≤ 10 := by unfold extra;split <;> decide
  have right : extra r ≤ 10 := by unfold extra;split <;> decide
  have small := (EffectQuantity.valid ok).1
  change _ ≤ 18446744073709551615
  omega

end Fastpq.Security.UserPurpose
