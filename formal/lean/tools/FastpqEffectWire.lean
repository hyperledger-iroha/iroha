import FastpqEffectQuantity

/-! Compact Norito representation of one FastpqExecutionEffectV1.
Re-encoding checks the entire record and, at the frame boundary, the
schema, length, CRC and flags. The accepted domain is exactly the image
of FundedBinding.valid. Native typed validation of identifiers, accounts
and digests is separate from this wire correspondence. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionEffectV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub enum FastpqExecutionEffectKindV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionTransferV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionSupplyChangeV1 {
namespace Fastpq.Security.EffectWire
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open GrantLookup (Key)
open FundedTape (Effect Op Values)
open StatementBinding (field)
open DecoderRefinement (little writeLE)
open TransferWire (splitField split_append split_single triple untriple untriple_eq fixed)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192
set_option exponentiation.threshold 608

/-- Norito V1 type-name digest for iroha_data_model::fastpq::FastpqExecutionEffectV1. -/
def schema : Bytes := [224,4,124,205,84,38,211,71,238,203,149,244,57,147,23,107]

def balance (raw : Bytes) : Hash × Key :=
  let b := untriple raw
  let a := FundedKey.readName b.1
  (a.token,⟨TransferWire.readAccount b.2.1,a.definition,TransferWire.readScope b.2.2⟩)

theorem balance_eq (i : Hash) (k : Key) : balance (PortKey.balance i k) = (i,k) := by
  have asset : FundedKey.readName (PortKey.asset i k.definition) = ⟨k.definition,i⟩ :=
    FundedKey.name_recover ⟨k.definition,i⟩
  simp only [balance,PortKey.balance,untriple_eq,asset,TransferWire.read_account,
    TransferWire.read_scope]

def quantities (v : Values) : Bytes :=
  field (EffectQuantity.body v.amount) ++ (field (EffectQuantity.body v.before₀) ++
    triple (EffectQuantity.body v.after₀) (EffectQuantity.body v.before₁) (EffectQuantity.body v.after₁))

def readValues (raw : Bytes) : Values :=
  let q := splitField raw
  let a := splitField q.2
  let rest := untriple a.2
  ⟨EffectQuantity.read q.1,EffectQuantity.read a.1,EffectQuantity.read rest.1,
    EffectQuantity.read rest.2.1,EffectQuantity.read rest.2.2⟩

def Valid (v : Values) : Prop :=
  EffectQuantity.Valid v.amount ∧ EffectQuantity.Valid v.before₀ ∧
    EffectQuantity.Valid v.after₀ ∧ EffectQuantity.Valid v.before₁ ∧ EffectQuantity.Valid v.after₁

theorem valid {e : Effect} (ok : FundedBinding.valid e = true) : Valid e.op.values := by
  simp only [FundedBinding.valid,FundedBinding.small,Bool.and_eq_true,decide_eq_true_eq] at ok
  obtain ⟨⟨⟨⟨⟨⟨⟨q,a,b,y,z⟩,_⟩,cq⟩,ca⟩,cb⟩,cy⟩,cz⟩ := ok
  exact ⟨⟨q,cq⟩,⟨a,ca⟩,⟨b,cb⟩,⟨y,cy⟩,⟨z,cz⟩⟩

theorem values_eq {v : Values} (ok : Valid v) : readValues (quantities v) = v := by
  obtain ⟨q,a,b,y,z⟩ := ok
  simp only [readValues,quantities,split_append,untriple_eq,
    EffectQuantity.recover q,EffectQuantity.recover a,EffectQuantity.recover b,
    EffectQuantity.recover y,EffectQuantity.recover z]

/-- The supply key is implicit in a mint or burn. A retirement carries
the asset alone, without the synthetic lifecycle quantities. -/
def payload : Op → Bytes
  | .transfer i l j r v =>
    field (PortKey.balance i l) ++ (field (PortKey.balance j r) ++ quantities v)
  | .mint i k v | .burn i k v => field (PortKey.balance i k) ++ quantities v
  | .retire a => FundedKey.name a

def kind (op : Op) := writeLE 4 op.rank ++ field (payload op)

def untag (raw : Bytes) : Nat × Bytes := (little (raw.take 4),(splitField (raw.drop 4)).1)

theorem untag_eq (op : Op) : untag (kind op) = (op.rank,payload op) := by
  have fit : op.rank < 256^4 := by cases op <;> simp [Op.rank]
  have front : (kind op).take 4 = writeLE 4 op.rank :=
    TransferWire.written 4 op.rank ▸
      List.take_left (l₁ := writeLE 4 op.rank) (l₂ := field (payload op))
  have rest : (kind op).drop 4 = field (payload op) :=
    TransferWire.written 4 op.rank ▸
      List.drop_left (l₁ := writeLE 4 op.rank) (l₂ := field (payload op))
  simp only [untag,front,rest,TransferWire.load _ _ fit,split_single]

def readKind (raw : Bytes) : Option Op :=
  let (tag,bs) := untag raw
  let x := splitField bs
  let (i,l) := balance x.1
  match tag with
  | 0 =>
    let y := splitField x.2
    let (j,r) := balance y.1
    some (.transfer i l j r (readValues y.2))
  | 1 => some (.mint i l (readValues x.2))
  | 2 => some (.burn i l (readValues x.2))
  | 3 => some (.retire (FundedKey.readName bs))
  | _ => none

theorem kind_eq {op : Op} (ok : Valid op.values) : readKind (kind op) = some op := by
  rw [readKind,untag_eq]
  cases op with
  | transfer i l j r v | mint i l v | burn i l v =>
    have eq : readValues (quantities v) = v := values_eq ok
    simp only [Op.rank,payload,split_append,balance_eq,eq]
  | retire a => simp only [Op.rank,payload,FundedKey.name_recover]

def body (e : Effect) : Bytes :=
  field (writeLE 4 e.ordinal.toNat) ++ triple e.authority.toList e.purpose.toList (kind e.op)

def project (raw : Bytes) : Option Effect := do
  let first := splitField raw
  let tail := untriple first.2
  let op ← readKind tail.2.2
  return ⟨(little first.1).toUInt32,fixed 32 tail.1,fixed 32 tail.2.1,op⟩

theorem project_eq {e : Effect} (ok : FundedBinding.valid e = true) :
    project (body e) = some e := by
  have ordinal : little (writeLE 4 e.ordinal.toNat) = e.ordinal.toNat :=
    TransferWire.load _ _ e.ordinal.toNat_lt
  simp [project,body,split_append,untriple_eq,kind_eq (valid ok),ordinal,TransferWire.fixed_eq]

def read (raw : Bytes) : Option Effect := do
  let e ← project raw
  if FundedBinding.valid e = true ∧ raw = body e then some e else none

theorem recover {e : Effect} (ok : FundedBinding.valid e = true) :
    read (body e) = some e := by
  simp [read,project_eq ok,ok]

theorem read_iff {raw : Bytes} {e : Effect} :
    read raw = some e ↔ FundedBinding.valid e = true ∧ raw = body e := by
  constructor
  · intro h
    obtain ⟨x,_,test⟩ := Option.bind_eq_some_iff.mp h
    split at test
    · cases test; assumption
    · contradiction
  · rintro ⟨ok,rfl⟩
    exact recover ok

theorem body_eq {e f : Effect} (left : FundedBinding.valid e = true)
    (right : FundedBinding.valid f = true) : body e = body f ↔ e = f := by
  constructor
  · intro eq
    exact Option.some.inj ((recover left).symm.trans (eq ▸ recover right))
  · rintro rfl
    rfl

def frame (e : Effect) : Bytes := StatementBinding.frame schema (body e)

def readFrame (raw : Bytes) : Option Effect := do
  let e ← read (raw.drop 40)
  if raw = frame e then some e else none

theorem unframe (e : Effect) : (frame e).drop 40 = body e := by
  have width : (StatementBinding.header schema (body e)).length = 40 := by
    simp only [StatementBinding.header,List.length_append,TransferWire.written]
    rfl
  rw [frame,StatementBinding.frame,← width,List.drop_left]

theorem recover_frame {e : Effect} (ok : FundedBinding.valid e = true) :
    readFrame (frame e) = some e := by
  simp [readFrame,unframe,recover ok]

theorem frame_iff {raw : Bytes} {e : Effect} :
    readFrame raw = some e ↔ FundedBinding.valid e = true ∧ raw = frame e := by
  constructor
  · intro h
    obtain ⟨x,parsed,test⟩ := Option.bind_eq_some_iff.mp h
    split at test
    · cases test;exact ⟨(read_iff.mp parsed).1,by assumption⟩
    · contradiction
  · rintro ⟨ok,rfl⟩
    exact recover_frame ok

theorem frame_eq {e f : Effect} (left : FundedBinding.valid e = true)
    (right : FundedBinding.valid f = true) : frame e = frame f ↔ e = f := by
  constructor
  · intro eq
    exact (body_eq left right).mp ((unframe e).symm.trans ((congrArg (List.drop 40) eq).trans (unframe f)))
  · rintro rfl
    rfl

end Fastpq.Security.EffectWire
