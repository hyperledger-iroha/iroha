import FastpqFundedTape

/-! Quantity conversion in `funded_preparation.rs::normalized_values`.
The ordinary branch copies the little-endian magnitude digits and propagates
decimal carries. Retirement builds the two limb constants directly and
keeps the lifecycle scale at zero. The native bigint iterator and slice
accesses remain outside this arithmetic model. -/
namespace Fastpq.Security.FundedDecimal
open QuantityWords (Digit Units value)
open FundedTape (Quantity Values Op Effect Tape common)
open FundedUnits (Magnitude fromQuantity normalize factor)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192
set_option exponentiation.threshold 608

/-- Magnitude digits without redundant high zeros. Zero emits no digit. -/
def unpack (n : Nat) : List Digit :=
  if n = 0 then []
  else ⟨n % 4294967296,Nat.mod_lt _ (by decide)⟩ :: unpack (n / 4294967296)
termination_by n
decreasing_by omega

theorem unpacked (n : Nat) : value (unpack n) = n ∧ Magnitude (unpack n) := by
  induction n using Nat.strongRecOn with
  | ind n ih =>
    rw [unpack]
    split
    · next zero => exact ⟨zero.symm,.zero⟩
    · next ne =>
      obtain ⟨exactValue,mag⟩ := ih (n / 4294967296) (by omega)
      constructor
      · rw [value,exactValue,Nat.mod_add_div]
      · generalize unpack (n / 4294967296) = ds at exactValue mag ⊢
        cases mag with
        | zero =>
          change 0 = n / 4294967296 at exactValue
          exact Magnitude.pos [] _ (show 0 < n % 4294967296 by omega)
        | pos low d positive => exact Magnitude.pos (_ :: low) d positive

def copy (s : Fin 29) (q : Quantity) := fromQuantity (unpack q.magnitude) q.scale s

theorem accepted {s : Fin 29} {q : Quantity} (small : q.magnitude < 2^511)
    (le : q.scale ≤ s) : ∃ u, copy s q = some u ∧ normalize s q.raw = some u := by
  obtain ⟨eq,mag⟩ := unpacked q.magnitude
  obtain ⟨u,built,spec⟩ := FundedUnits.sufficient (source := q.scale) (scale := s) mag
    (by rw [eq];exact small) le
  rw [eq] at spec
  exact ⟨u,built,spec⟩

theorem any_digits {ds : List Digit} {s : Fin 29} {q : Quantity}
    (mag : Magnitude ds) (exactValue : value ds = q.magnitude)
    (small : q.magnitude < 2^511) (le : q.scale ≤ s) :
    fromQuantity ds q.scale s = copy s q := by
  obtain ⟨u,left,right⟩ := FundedUnits.sufficient (source := q.scale) (scale := s) mag
    (by rw [exactValue];exact small) le
  obtain ⟨v,run,ok⟩ := accepted small le
  rw [exactValue] at right
  rw [left,run,← right,← ok]
  rfl

def Small (v : Values) : Prop :=
  v.amount.magnitude < 2^511 ∧ v.before₀.magnitude < 2^511 ∧
    v.after₀.magnitude < 2^511 ∧ v.before₁.magnitude < 2^511 ∧ v.after₁.magnitude < 2^511

def Bounded (e : Effect) : Prop :=
  match e.op with
  | .retire _ => True
  | _ => Small e.op.values

def lifecycle (s : Fin 29) : Op → Fin 29
  | .retire _ => 0
  | _ => s

structure Five where
  amount : Units
  before₀ : Units
  after₀ : Units
  before₁ : Units
  after₁ : Units

def convert (f : Fin 29 → Quantity → Option Units) (s l : Fin 29) (v : Values) : Option Five := do
  let q ← f s v.amount
  let a ← f s v.before₀
  let b ← f s v.after₀
  let y ← f l v.before₁
  let z ← f l v.after₁
  return ⟨q,a,b,y,z⟩

def expected (s : Fin 29) (op : Op) : Option Five :=
  convert (fun k q => normalize k q.raw) s (lifecycle s op) op.values

theorem copies {t : Tape} {e : Effect} (mem : e ∈ t) (bound : Bounded e) :
    let s := common t e.asset
    ∃ u, convert copy s (lifecycle s e.op) e.op.values = some u ∧ expected s e.op = some u := by
  have small : Small e.op.values := by
    unfold Bounded at bound
    cases kind : e.op <;> rw [kind] at bound
    · exact bound
    · exact bound
    · exact bound
    · simp [Small,Op.values]
  obtain ⟨q₀,a₀,b₀,y₀,z₀⟩ := small
  obtain ⟨q₁,a₁,b₁,y₁,z₁⟩ := FundedTape.scales mem
  have last : e.op.values.before₁.scale ≤ lifecycle (common t e.asset) e.op ∧
      e.op.values.after₁.scale ≤ lifecycle (common t e.asset) e.op := by
    cases kind : e.op <;> rw [kind] at y₁ z₁
    · exact ⟨y₁,z₁⟩
    · exact ⟨y₁,z₁⟩
    · exact ⟨y₁,z₁⟩
    · exact ⟨Fin.le_refl _,Fin.le_refl _⟩
  obtain ⟨q,cq,nq⟩ := accepted q₀ q₁
  obtain ⟨a,ca,na⟩ := accepted a₀ a₁
  obtain ⟨b,cb,nb⟩ := accepted b₀ b₁
  obtain ⟨y,cy,ny⟩ := accepted y₀ last.1
  obtain ⟨z,cz,nz⟩ := accepted z₀ last.2
  exact ⟨⟨q,a,b,y,z⟩,by simp [convert,cq,ca,cb,cy,cz],
    by simp [expected,convert,nq,na,nb,ny,nz]⟩

/-- Restoring division visits the high words first, passing a remainder
below ten to the next word. The low digit is the low half of the quotient. -/
def divide : List Digit → List Digit × Nat
  | [] => ([],0)
  | d :: ds =>
    let high := divide ds
    let n := high.2 * 4294967296 + d.val
    (⟨n / 10 % 4294967296,Nat.mod_lt _ (by decide)⟩ :: high.1,n % 10)

theorem numerator (d : Digit) {carry : Nat} (small : carry < 10) :
    carry * 4294967296 + d.val < 2^64 ∧
      (carry * 4294967296 + d.val) / 10 < 4294967296 := by
  have := d.isLt
  omega

theorem divided (ds : List Digit) :
    (divide ds).1.length = ds.length ∧ (divide ds).2 < 10 ∧
      value (divide ds).1 * 10 + (divide ds).2 = value ds := by
  induction ds with
  | nil => exact ⟨rfl,by decide,rfl⟩
  | cons d ds ih =>
    obtain ⟨width,small,amount⟩ := ih
    simp only [divide,List.length_cons,width,value,Nat.mod_eq_of_lt (numerator d small).2]
    constructor
    · trivial
    · omega

def strip (ds : List Digit) : Nat → List Digit
  | 0 => ds
  | k+1 =>
    let result := divide ds
    if result.2 = 0 then strip result.1 k else ds

def inRange (ds : List Digit) : Bool :=
  (ds.drop 16).all (fun d => d.val == 0) &&
    decide ((ds[15]?.getD 0).val < 2147483648)

def fromLimbs (u : Units) : Option Units :=
  if inRange (strip u.limbs u.scale.val) then some u else none

def zero (s : Fin 29) : Units := ⟨List.replicate 19 0,by simp,s⟩
def one : Units := ⟨1 :: List.replicate 18 0,by simp,0⟩

theorem zero_ok (s : Fin 29) : fromLimbs (zero s) = some (zero s) := by
  have fixed (k : Nat) : strip (List.replicate 19 0) k = List.replicate 19 0 := by
    induction k with
    | zero => rfl
    | succ k ih =>
      have empty : divide (List.replicate 19 0) = (List.replicate 19 0,0) := rfl
      simp only [strip,empty,↓reduceIte,ih]
  have fits : inRange (List.replicate 19 0) = true := rfl
  simp only [fromLimbs,zero,fixed,fits,↓reduceIte]

theorem one_ok : fromLimbs one = some one := by rfl

def normalized (s : Fin 29) (op : Op) : Option Five :=
  match op with
  | .retire _ => do
    let z ← fromLimbs (zero s)
    let absent ← fromLimbs (zero 0)
    let present ← fromLimbs one
    return ⟨z,z,z,present,absent⟩
  | _ => convert copy s s op.values

theorem retirement (s : Fin 29) (a : FundedKey.Asset) :
    let out : Five := ⟨zero s,zero s,zero s,one,zero 0⟩
    normalized s (.retire a) = some out ∧ expected s (.retire a) = some out := by
  have z (k : Fin 29) : normalize k (Quantity.raw ⟨0,0⟩) = some (zero k) :=
    FundedUnits.exact_iff.mpr ⟨rfl,by simp [EffectSelection.amount,Quantity.raw,
      show QuantityWords.units (zero k) = 0 from rfl]⟩
  have o : normalize 0 (Quantity.raw ⟨1,0⟩) = some one :=
    FundedUnits.exact_iff.mpr ⟨rfl,rfl⟩
  simp [normalized,zero_ok,one_ok,expected,convert,lifecycle,Op.values,z,o]

theorem five {t : Tape} {e : Effect} (mem : e ∈ t) (bound : Bounded e) :
    let s := common t e.asset
    ∃ u, normalized s e.op = some u ∧ expected s e.op = some u := by
  obtain ⟨u,run,ok⟩ := copies mem bound
  cases kind : e.op <;> rw [kind] at run ok
  · exact ⟨u,run,ok⟩
  · exact ⟨u,run,ok⟩
  · exact ⟨u,run,ok⟩
  · exact ⟨_,retirement _ _⟩

open FundedIntervals (Table)
open FundedDictionary (locate)
open FundedKey (encode)
open EffectExecution (Entry)

/-- Same row construction using the digit-copy branch and the explicit
retirement arrays in place of scalar normalization. -/
def derive (t : Tape) (tab : Table) (e : Effect) : Option Entry := do
  if e.asset ≠ e.op.ports.2.asset then none else
    let v ← normalized (common t e.asset) e.op
    let p ← locate tab (encode e.op.ports.1)
    let r ← locate tab (encode e.op.ports.2)
    return ⟨StatementBinding.name e.asset.token.toList,e.op.kind,v.amount,
      ⟨p,v.before₀,v.after₀⟩,⟨r,v.before₁,v.after₁⟩⟩

theorem derive_eq {t : Tape} {e : Effect} (tab : Table) (mem : e ∈ t) (bound : Bounded e) :
    derive t tab e = FundedTape.derive t tab e := by
  obtain ⟨u,run,ok⟩ := five mem bound
  rw [derive,run,← ok]
  simp only [FundedTape.derive,expected,convert,Option.bind_eq_bind,Option.bind_assoc,
    Option.pure_def,Option.bind_some]
  cases e.op <;> rfl

def entries (t : Tape) (tab : Table) : Nat → Tape → Option (List Entry)
  | _, [] => some []
  | n, e :: es => do
    if e.ordinal.toNat ≠ n then none else
      let u ← derive t tab e
      if !EffectExecution.check u then none else
        let us ← entries t tab (n+1) es
        return u :: us

def prepare (t : Tape) (lim : FundedTape.Limits) : Option FundedTape.Result := do
  let tab ← FundedDictionary.build (FundedTape.keys t) lim.maxKeys lim.maxSteps
  let us ← entries t tab 0 t
  return ⟨tab,us⟩

theorem entries_eq {t es : Tape} (tab : Table) (n : Nat) (sub : es ⊆ t)
    (bound : ∀ e ∈ t, Bounded e) :
    entries t tab n es = FundedTape.entries t tab n es := by
  induction es generalizing n with
  | nil => rfl
  | cons e es ih =>
    have hit : e ∈ t := sub List.mem_cons_self
    have more : es ⊆ t := fun _ h => sub (List.mem_cons_of_mem e h)
    simp only [entries,FundedTape.entries,derive_eq tab hit (bound e hit),ih _ more]

/-- Conversion preserves both successful preparations and refusals,
including failures of the key, ordinal and arithmetic checks. -/
theorem prepare_eq {t : Tape} (lim : FundedTape.Limits) (bound : ∀ e ∈ t, Bounded e) :
    prepare t lim = FundedTape.prepare t lim := by
  simp only [prepare,FundedTape.prepare,entries_eq _ _ (List.Subset.refl t) bound]

end Fastpq.Security.FundedDecimal
