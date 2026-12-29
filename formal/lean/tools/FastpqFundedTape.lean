import FastpqFundedKey
import FastpqFundedScales
import FastpqFundedRows

/-! From the typed, chronological execution effects to the quantities,
keys and paths of the funded preparation. Scales use the full asset name.
A transfer has two separately supplied asset incarnations. Invalid pairs
are rejected. Retirement has no quantity fields in the source tape.
TODO: refine the native Norito reader, incarnation validation, metering and
borrowed buffers to this projection. -/
namespace Fastpq.Security.FundedTape
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open GrantLookup (Key)
open FundedKey (Asset Port encode name)
open FundedDictionary (build locate ordered)
open FundedUnits (normalize)
open FundedScales (larger)
open FundedStatement (Census Input Output)
open FundedIntervals (Table)
open EffectExecution (Entry)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

structure Quantity where
  magnitude : Nat
  scale : Fin 29

def Quantity.raw (q : Quantity) := q.magnitude * FundedUnits.factor q.scale

structure Values where
  amount : Quantity
  before₀ : Quantity
  after₀ : Quantity
  before₁ : Quantity
  after₁ : Quantity

def Values.peak (v : Values) :=
  larger v.amount.scale (larger v.before₀.scale (larger v.after₀.scale (larger v.before₁.scale v.after₁.scale)))

inductive Op where
  | transfer (i : Hash) (left : Key) (j : Hash) (right : Key) (v : Values)
  | mint (i : Hash) (k : Key) (v : Values)
  | burn (i : Hash) (k : Key) (v : Values)
  | retire (a : Asset)

structure Effect where
  ordinal : UInt32
  authority : Hash
  purpose : Hash
  op : Op

abbrev Tape := List Effect

def Op.ports : Op → Port × Port
  | .transfer i l j r _ => (.balance i l,.balance j r)
  | .mint i k _ | .burn i k _ => (.balance i k,.supply ⟨k.definition,i⟩)
  | .retire a => (.supply a,.lifecycle a)

def Op.kind : Op → Effects.Kind
  | .transfer .. => .transfer
  | .mint .. => .mint
  | .burn .. => .burn
  | .retire .. => .retire

def Op.rank : Op → Nat
  | .transfer .. => 0
  | .mint .. => 1
  | .burn .. => 2
  | .retire .. => 3

def Op.values : Op → Values
  | .transfer _ _ _ _ v | .mint _ _ v | .burn _ _ v => v
  | .retire _ => ⟨⟨0,0⟩,⟨0,0⟩,⟨0,0⟩,⟨1,0⟩,⟨0,0⟩⟩

def Effect.asset (e : Effect) := e.op.ports.1.asset
def Effect.item (e : Effect) : FundedScales.Item := (name e.asset,e.op.values.peak)
def common (t : Tape) (a : Asset) := FundedScales.scale (t.map Effect.item) (name a)

theorem maximum {t : Tape} {e} (hit : e ∈ t) :
    (∀ d ∈ t, d.asset = e.asset → d.op.values.peak ≤ common t e.asset) ∧
    ∃ d ∈ t, d.asset = e.asset ∧ d.op.values.peak = common t e.asset := by
  constructor
  · intro d mem eq
    apply FundedScales.covers
    exact List.mem_map.mpr ⟨d,mem,by rw [← eq];rfl⟩
  · have occurs := FundedScales.occurs (xs := t.map Effect.item)
      (key := name e.asset) (s := e.op.values.peak) (List.mem_map.mpr ⟨e,hit,rfl⟩)
    obtain ⟨d,mem,eq⟩ := List.mem_map.mp occurs
    exact ⟨d,mem,FundedKey.name_eq.mp (congrArg Prod.fst eq),congrArg Prod.snd eq⟩

theorem scales {t : Tape} {e} (hit : e ∈ t) :
    let v := e.op.values
    let s := common t e.asset
    v.amount.scale ≤ s ∧ v.before₀.scale ≤ s ∧ v.after₀.scale ≤ s ∧
      v.before₁.scale ≤ s ∧ v.after₁.scale ≤ s := by
  have h := (maximum hit).1 e hit rfl
  have le (a b c : Fin 29) : larger a b ≤ c ↔ a ≤ c ∧ b ≤ c := by
    unfold larger;split <;> omega
  simp only [Values.peak,le] at h
  exact h

def Effect.keys (e : Effect) := [encode e.op.ports.1,encode e.op.ports.2]
def keys (t : Tape) := t.flatMap Effect.keys
def rank (t : Tape) (i : Nat) := (t[i / 2]?.map fun e => e.op.rank).getD 0

theorem count (t : Tape) : (keys t).length = 2 * t.length := by
  induction t with
  | nil => rfl
  | cons e t ih =>
    change (e.keys ++ keys t).length = _
    rw [List.length_append,ih,List.length_cons]
    have : e.keys.length = 2 := rfl
    omega

structure Limits where
  maxKeys : Nat
  maxSteps : Nat

def census (t : Tape) (i : Nat) (e : Effect) (lim : Limits) : Census :=
  ⟨e.asset.token,keys (t.take i) ++ keys (t.drop (i+1)),common t e.asset,lim.maxKeys,lim.maxSteps⟩

def input (l r : Key) (v : Values) : Input :=
  ⟨l,r,v.amount.raw,v.before₀.raw,v.after₀.raw,v.before₁.raw,v.after₁.raw⟩

def derive (t : Tape) (tab : Table) (e : Effect) : Option Entry := do
  if e.asset ≠ e.op.ports.2.asset then none else
    let v := e.op.values
    let s := common t e.asset
    let s' := match e.op with | .retire _ => 0 | _ => s
    let q ← normalize s v.amount.raw
    let a ← normalize s v.before₀.raw
    let b ← normalize s v.after₀.raw
    let y ← normalize s' v.before₁.raw
    let z ← normalize s' v.after₁.raw
    let p ← locate tab (encode e.op.ports.1)
    let r ← locate tab (encode e.op.ports.2)
    return ⟨StatementBinding.name e.asset.token.toList,e.op.kind,q,⟨p,a,b⟩,⟨r,y,z⟩⟩

def entries (t : Tape) (tab : Table) : Nat → Tape → Option (List Entry)
  | _, [] => some []
  | n, e::es => do
    if e.ordinal.toNat ≠ n then none else
      let u ← derive t tab e
      if !EffectExecution.check u then none else
        let us ← entries t tab (n+1) es
        return u::us

structure Result where
  table : Table
  rows : List Entry

def prepare (t : Tape) (lim : Limits) : Option Result := do
  let tab ← build (keys t) lim.maxKeys lim.maxSteps
  let us ← entries t tab 0 t
  return ⟨tab,us⟩

theorem indexed {t tab n es us} (h : entries t tab n es = some us) :
    es.length = us.length ∧ ∀ i e, es[i]? = some e →
    e.ordinal.toNat = n+i ∧ ∃ u, us[i]? = some u ∧ derive t tab e = some u ∧
      EffectExecution.check u = true := by
  induction es generalizing n us with
  | nil => cases h;exact ⟨rfl,by simp⟩
  | cons e es ih =>
    rw [entries] at h
    split at h
    · contradiction
    rename_i ord
    obtain ⟨u,d,h⟩ := Option.bind_eq_some_iff.mp h
    split at h
    · contradiction
    rename_i ar
    obtain ⟨tail,rest,h⟩ := Option.bind_eq_some_iff.mp h
    cases h
    obtain ⟨len,ind⟩ := ih rest
    refine ⟨congrArg Nat.succ len,?_⟩
    rintro (_|i) x hit
    · cases hit
      exact ⟨by omega,u,rfl,d,by simpa using ar⟩
    · obtain ⟨ordinal,more⟩ := ind i x (by simpa using hit)
      exact ⟨by omega,more⟩

theorem prepared {t lim o} (ok : prepare t lim = some o) :
    build (keys t) lim.maxKeys lim.maxSteps = some o.table ∧ entries t o.table 0 t = some o.rows := by
  obtain ⟨tab,h,rest⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨us,u,rest⟩ := Option.bind_eq_some_iff.mp rest
  cases rest
  exact ⟨h,u⟩

theorem selected {t lim o i e} (ok : prepare t lim = some o) (hit : t[i]? = some e) :
    e.ordinal.toNat = i ∧ ∃ u, o.rows[i]? = some u ∧ derive t o.table e = some u ∧
      EffectExecution.check u = true := by
  simpa only [Nat.zero_add] using (indexed (prepared ok).2).2 i e hit

end Fastpq.Security.FundedTape
