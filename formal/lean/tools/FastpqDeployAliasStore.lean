import FastpqDeployPlanKeys

/-! SNS storage projection at a fixed read snapshot. The supplied hash
function returns the original 32 bytes. No collision or injectivity claim
about it is needed. Prefix scans preserve input order, including malformed
keys. A local decode refusal retains its reason in the store. The routing
projection can succeed only if every read it needs was completed.
TODO: derive the selector hash, ordered storage view and per-read decode
results from the native World and the current Norito resource context. -/

-- Rust: crates/iroha_data_model/src/sns/mod.rs::pub fn record_storage_lookup(selector: &NameSelectorV1) -> impl AsRef<str> + use<> {
-- Rust: crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(
-- Rust: crates/iroha_core/src/sns.rs::fn decode_record_for_selector(
-- Rust: crates/iroha_core/src/sns.rs::pub fn resolve_active_account_alias(
namespace Fastpq.Security.DeployAliasStore
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric
open Routing (Alias Selector Lease)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
set_option maxHeartbeats 1100000
set_option maxRecDepth 16384

def digit (i : Nat) : Char := Char.ofNat (if i < 10 then 48+i else 87+i)
def pair (b : UInt8) := [digit (b.toNat/16),digit (b.toNat%16)]
def hex (bs : Bytes) := String.ofList (bs.flatMap pair)
def stem (suffix : Nat) := "sns/records/" ++ toString suffix ++ "/"
def key (suffix : Nat) (h : Hash) := stem suffix ++ hex h.toList
def accountKey := key 0x1001
def spaceKey := key 0x1003
def under (p : String) := (stem 0x1003).toList.isPrefixOf p.toList

theorem decimal : stem 0x1001 = "sns/records/4097/" ∧ stem 0x1003 = "sns/records/4099/" :=
  by decide

theorem under_iff (p : String) : under p = true ↔ ∃ t, p = stem 0x1003 ++ t := by
  rw [under,List.isPrefixOf_iff_prefix]
  constructor
  · rintro ⟨t,eq⟩
    exact ⟨String.ofList t,String.toList_inj.mp (by rw [String.toList_append,String.toList_ofList,eq])⟩
  · rintro ⟨t,rfl⟩
    exact ⟨t.toList,String.toList_append.symm⟩

theorem digit_eq {a b : Nat} (ha : a < 16) (hb : b < 16) (eq : digit a = digit b) : a = b := by
  have all : ∀ x y : Fin 16, digit x.val = digit y.val → x.val = y.val := by decide
  exact all ⟨a,ha⟩ ⟨b,hb⟩ eq

private theorem hex_eq {xs ys : Bytes} (h : xs.flatMap pair = ys.flatMap pair) : xs = ys := by
  induction xs generalizing ys with
  | nil => cases ys <;> simp_all [pair]
  | cons a xs ih =>
    cases ys with
    | nil => simp [pair] at h
    | cons b ys =>
      simp only [List.flatMap_cons,pair,List.cons_append,List.nil_append,List.cons.injEq] at h
      have ha := a.toNat_lt
      have hb := b.toNat_lt
      have q := digit_eq (a := a.toNat/16) (b := b.toNat/16) (by omega) (by omega) h.1
      have r := digit_eq (a := a.toNat%16) (b := b.toNat%16) (by omega) (by omega) h.2.1
      have eq : a = b := UInt8.toNat_inj.mp (by omega)
      rw [eq,ih h.2.2]

theorem key_eq {i : Nat} {h k : Hash} : key i h = key i k ↔ h = k := by
  constructor
  · intro eq
    have e := String.toList_inj.mpr eq
    simp only [key,hex,String.toList_append,String.toList_ofList] at e
    exact Vector.toList_inj.mp (hex_eq (List.append_cancel_left e))
  · exact fun h => congrArg _ h

/-- Lossless equality atom for the routing layer's Nat-valued hash. -/
def atom (h : Hash) := StatementBinding.name h.toList

theorem atom_eq {a b : Hash} : atom a = atom b ↔ a = b :=
  ⟨fun h => Vector.toList_inj.mp (StatementBinding.name_eq h),congrArg atom⟩

def unpack : Nat → Nat → Bytes
  | 0,_ => []
  | n+1,m => (m-1).toUInt8 :: unpack n ((m-1)/256)

private theorem decode (bs : Bytes) : unpack bs.length (StatementBinding.name bs) = bs := by
  induction bs with
  | nil => rfl
  | cons x xs ih =>
    rw [List.length_cons,StatementBinding.name,unpack]
    have bound := x.toNat_lt
    have head : (x.toNat + 1 + 256 * StatementBinding.name xs - 1).toUInt8 = x := by
      apply UInt8.toNat_inj.mp
      rw [Nat.toUInt8,UInt8.toNat_ofNat']
      omega
    rw [head,show (x.toNat + 1 + 256 * StatementBinding.name xs - 1) / 256 =
      StatementBinding.name xs by omega,ih]

theorem roundtrip (h : Hash) : unpack 32 (atom h) = h.toList := by
  simpa only [Vector.length_toList,atom] using decode h.toList

structure Record where
  version : UInt8
  suffix : UInt16
  label : String
  nameHash : Hash
  owner : AccountId
  tombstoned : Bool
  frozenUntil : Option UInt64
  expires : UInt64
  graceEnds : UInt64
  redemptionEnds : UInt64
  numericId : Option (Option UInt64)

def Record.selector (r : Record) : Selector := ⟨r.version.toNat,r.suffix.toNat,r.label⟩

def Record.lease (r : Record) : Lease :=
  ⟨r.selector,atom r.nameHash,r.owner,r.tombstoned,r.frozenUntil.map UInt64.toNat,
    r.expires.toNat,r.graceEnds.toNat,r.redemptionEnds.toNat,
    r.numericId.map fun m => m.map fun i => ⟨i.toNat⟩⟩

inductive Read where
  | deferred (reason : Nat)
  | malformed
  | record (r : Record)

def Read.complete : Read → Bool
  | .deferred _ => false
  | _ => true

def Read.value : Read → Option Lease
  | .record r => some r.lease
  | _ => none

structure Store where
  hash : Selector → Hash
  rows : List (String × Read)

def completed (x : Store) : Bool := x.rows.all fun p => p.2.complete
def Completed (x : Store) : Prop := completed x = true

def account (x : Store) (n : Nat) :=
  (x.rows.lookup (stem 0x1001 ++ hex (unpack 32 n))).map Read.value

/-- No string normalization is applied to the stored path. In particular
an alternate spelling of the same hex bytes fails the identity check. -/
def slot (p : String × Read) : Nat × Option Lease :=
  match p.2 with
  | .record r => if p.1 = spaceKey r.nameHash then (atom r.nameHash,some r.lease) else (0,none)
  | _ => (0,none)

def spaces (x : Store) := (x.rows.filter fun p => under p.1).map slot

def install (s : Routing.State) (x : Store) : Routing.State :=
  {s with
    selectorHash := fun sel => atom (x.hash sel)
    accountLease := account x
    spaceLeases := spaces x}

def world (w : W) (x : Store) : W :=
  {w with fam := {w.fam with routing := install w.fam.routing x}}

theorem account_read (s : Routing.State) (x : Store) (sel : Selector) :
    (install s x).accountLease ((install s x).selectorHash sel) =
      (x.rows.lookup (accountKey (x.hash sel))).map Read.value := by
  simp only [install,account,roundtrip,accountKey,key]

def ValidSpace (x : Store) (p : String × Read) : Prop :=
  ∃ r, p.2 = .record r ∧ r.selector.label.utf8ByteSize ≤ 255 ∧
    r.selector.suffix = 0x1003 ∧ r.nameHash = x.hash r.selector ∧
    p.1 = spaceKey (x.hash r.selector)

def Accepted (s : Routing.State) (p : Nat × Option Lease) : Prop :=
  ∃ r, p.2 = some r ∧ r.selector.label.utf8ByteSize ≤ 255 ∧ r.selector.suffix = 0x1003 ∧
    r.nameHash = s.selectorHash r.selector ∧ p.1 = r.nameHash

theorem exact_slot (s : Routing.State) (x : Store) (p : String × Read) :
    Accepted (install s x) (slot p) ↔ ValidSpace x p := by
  rcases p with ⟨k,_|_|r⟩
  · simp [Accepted,slot,ValidSpace]
  · simp [Accepted,slot,ValidSpace]
  · by_cases h : k = spaceKey r.nameHash
    · simp only [Accepted,slot,h,↓reduceIte,Option.some.injEq,ValidSpace,Read.record.injEq]
      constructor
      · rintro ⟨_,rfl,len,suffix,hash,_⟩
        have eq : r.nameHash = x.hash r.selector := atom_eq.mp hash
        exact ⟨r,rfl,len,suffix,eq,by rw [eq]⟩
      · rintro ⟨_,rfl,len,suffix,hash,_⟩
        exact ⟨r.lease,rfl,len,suffix,atom_eq.mpr hash,rfl⟩
    · simp only [Accepted,slot,h,↓reduceIte,reduceCtorEq,false_and,exists_false,ValidSpace,
        Read.record.injEq,false_iff]
      rintro ⟨_,rfl,_,_,eq,path⟩
      exact h (by rw [eq];exact path)

private theorem bound {r : Except Err α} {f : α → Except Err β} {x : β} :
    (r >>= f) = .ok x ↔ ∃ y, r = .ok y ∧ f y = .ok x := by
  cases r <;> simp [Bind.bind,Except.bind]

private theorem each {xs : List α} {init out : β} {P : α → Prop}
    {f : α → β → Except Err (ForInStep β)} (ok : forIn xs init f = .ok out)
    (step : ∀ p b z, f p b = .ok z → P p ∧ z = .yield z.value) :
    ∀ p ∈ xs, P p := by
  induction xs generalizing init with
  | nil => simp
  | cons a as ih =>
    rw [List.forIn_cons] at ok
    obtain ⟨z,go,next⟩ := bound.mp ok
    have yes := step a init z go
    cases z with
    | done => cases yes.2
    | yield s => exact List.forall_mem_cons.mpr ⟨yes.1,ih next⟩

private theorem scanned {s : Routing.State} {id ans} (ok : Routing.spaceAlias s id = .ok ans) :
    ∀ p ∈ s.spaceLeases, Accepted s p := by
  unfold Routing.spaceAlias at ok
  obtain ⟨_,_,next⟩ := bound.mp ok
  obtain ⟨_,run,_⟩ := bound.mp next
  refine each run ?_
  rintro ⟨n,raw⟩ b z pass
  obtain ⟨r,read,next⟩ := bound.mp pass
  obtain ⟨_,len,next⟩ := bound.mp next
  obtain ⟨_,identity,tail⟩ := bound.mp next
  constructor
  · have get : raw = some r := by
      cases raw <;> cases read
      rfl
    refine ⟨r,get,?_,?_⟩
    · simp [check] at len
      exact len
    · simp [check] at identity
      exact identity
  · simp only [bind,Except.bind,pure,Except.pure] at tail
    repeat' first | split at tail | contradiction | cases tail; rfl

def Scanned (x : Store) := ∀ p ∈ x.rows, under p.1 = true → ValidSpace x p

theorem checked {s : Routing.State} {x : Store} {id ans}
    (ok : Routing.spaceAlias (install s x) id = .ok ans) : Scanned x := by
  intro p mem start
  exact (exact_slot s x p).mp
    (scanned ok (slot p) (List.mem_map.mpr ⟨p,List.mem_filter.mpr ⟨mem,start⟩,rfl⟩))

def ValidAccount (x : Store) (sel : Selector) :=
  x.rows.lookup (accountKey (x.hash sel)) = none ∨
    ∃ r, x.rows.lookup (accountKey (x.hash sel)) = some (.record r) ∧
      r.selector = sel ∧ r.nameHash = x.hash sel

def select (s : Routing.State) (a : Alias) (ds : String) : Except Err Selector := do
  let label ← Routing.segment s a.label true
  let domain ← a.domain.mapM fun d => Routing.segment s d false
  let space ← Routing.segment s ds false
  return ⟨1,0x1001,label ++ "@" ++ (domain.map (· ++ ".")).getD "" ++ space⟩

def probe (s : Routing.State) (l : Ledger) (a : Alias) (sel : Selector) :
    Except Err (Option AccountId) := do
  let nameHash := s.selectorHash sel
  let some raw := s.accountLease nameHash | return none
  let r ← lookup raw .malformed
  check (r.selector == sel && r.nameHash == nameHash)
  if r.active s.nowMs && s.indexedOwner a == some r.owner && s.rekeyOwner a == some r.owner &&
    l.account r.owner then return some r.owner
  return none

theorem account_iff (s : Routing.State) (x : Store) (l : Ledger) (a : Alias) (sel : Selector) :
    (∃ ans, probe (install s x) l a sel = .ok ans) ↔ ValidAccount x sel := by
  unfold probe ValidAccount
  simp only [account_read]
  cases h : x.rows.lookup (accountKey (x.hash sel)) with
  | none => exact ⟨fun _ => .inl rfl,fun _ => ⟨none,rfl⟩⟩
  | some read =>
    cases read with
    | malformed | deferred => simp [Read.value,lookup,bind,Except.bind]
    | record r =>
      simp only [Option.map_some,Read.value,lookup,Option.elim,check,bind,Except.bind,
        Record.lease,install,Bool.and_eq_true,beq_iff_eq,atom_eq,
        reduceCtorEq,false_or,Option.some.injEq,Read.record.injEq]
      by_cases yes : r.selector = sel ∧ r.nameHash = x.hash sel
      · simp only [yes.1,yes.2,and_self,↓reduceIte]
        constructor
        · exact fun _ => ⟨r,rfl,yes⟩
        · intro _
          split <;> exact ⟨_,rfl⟩
      · simp only [yes,↓reduceIte,reduceCtorEq,exists_false,false_iff]
        rintro ⟨_,rfl,a,b⟩
        exact yes ⟨a,b⟩

theorem route (s : Routing.State) (l : Ledger) (a : Alias) :
    Routing.activeAlias s l a = (do
      let some ds ← Routing.spaceAlias s a.space | return none
      let sel ← select s a ds
      probe s l a sel) := by
  unfold Routing.activeAlias select probe
  cases Routing.spaceAlias s a.space with
  | error => rfl
  | ok res =>
    cases res with
    | none => rfl
    | some ds =>
      simp only [bind,Except.bind,pure,Except.pure]
      repeat' first | rfl | split

/-- A successful routing query cannot rely on a deferred data space
record or on a deferred account record at its selected key. -/
theorem active {s : Routing.State} {x : Store} {l : Ledger} {a : Alias} {ans}
    (ok : Routing.activeAlias (install s x) l a = .ok ans) :
    Scanned x ∧ (Routing.spaceAlias (install s x) a.space = .ok none ∧ ans = none ∨
      ∃ ds sel, Routing.spaceAlias (install s x) a.space = .ok (some ds) ∧
        select (install s x) a ds = .ok sel ∧ ValidAccount x sel) := by
  rw [route] at ok
  obtain ⟨ds,got,next⟩ := bound.mp ok
  refine ⟨checked got,?_⟩
  cases ds with
  | none => cases next; exact .inl ⟨got,rfl⟩
  | some d =>
    obtain ⟨sel,render,found⟩ := bound.mp next
    exact .inr ⟨d,sel,got,render,(account_iff ..).mp ⟨ans,found⟩⟩

#print axioms decimal
#print axioms under_iff
#print axioms key_eq
#print axioms atom_eq
#print axioms roundtrip
#print axioms account_read
#print axioms exact_slot
#print axioms checked
#print axioms account_iff
#print axioms route
#print axioms active
end Fastpq.Security.DeployAliasStore
