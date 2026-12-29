import FastpqFundedIntervals
import FastpqPortKey

/-! Build the two directional maps from the same canonical balance keys.
All ports of the entry participate in allocation, including supply and
lifecycle keys. Only a canonical balance key for the selected incarnation
can be decoded as a holding. The allocation order uses full byte strings.
TODO: relate the sorted key projection to both unstable sorts and the
per-row immutable indices in the compiled preparer. -/
namespace Fastpq.Security.FundedDictionary
open FundedIntervals (Table Valid place placed)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open GrantLookup (Key)
open TransferPolicy (Asset)
set_option maxHeartbeats 1200000
set_option maxRecDepth 12288

def scan (count cap : Nat) (t : Table) : List Bytes → Option Table
  | [] => some t
  | k :: ks => (place t k (FundedLeaf.base k) count cap).bind fun u => scan count cap u ks

theorem scanned {count cap t rows out} (ok : Valid t) (pass : scan count cap t rows = some out) :
    Valid out ∧ (∀ k, (out.path k).isSome = true ↔ k ∈ rows ∨ (t.path k).isSome = true) ∧
    (∀ k p, t.path k = some p → out.path k = some p) := by
  induction rows generalizing t with
  | nil =>
    cases pass
    exact ⟨ok,by simp,fun _ _ e => e⟩
  | cons k ks ih =>
    obtain ⟨next,h,rest⟩ := Option.bind_eq_some_iff.mp pass
    obtain ⟨valid,keys,old⟩ := placed ok h
    obtain ⟨final,members,stable⟩ := ih valid rest
    refine ⟨final,fun x => ?_,fun x p e => stable x p (old x p e)⟩
    rw [members,keys,List.mem_cons]
    exact or_left_comm.trans or_assoc.symm

/-- Equal keys receive only one assignment. Their ordinal, operation and
leg tie breakers cannot change the order among distinct byte strings. -/
def ordered (rows : List Bytes) := (rows.mergeSort (fun a b => decide (a ≤ b))).eraseDups

def build (rows : List Bytes) (maxKeys maxSteps : Nat) : Option Table :=
  let keys := ordered rows
  if keys.length ≤ maxKeys then scan keys.length maxSteps FundedIntervals.empty keys else none

theorem built {rows maxKeys maxSteps t} (pass : build rows maxKeys maxSteps = some t) :
    Valid t ∧ ∀ k, (t.path k).isSome = true ↔ k ∈ rows := by
  simp only [build] at pass
  split at pass
  · obtain ⟨valid,keys,_⟩ := scanned FundedIntervals.initial pass
    exact ⟨valid,fun k => by simp [keys,ordered,FundedIntervals.empty]⟩
  · contradiction

def locate (t : Table) (raw : Bytes) := (t.path raw).map Nat.toUInt32

theorem inverse {t : Table} (ok : Valid t) (k : Bytes) (p : UInt32) :
    locate t k = some p ↔ t.raw p.toNat = some k := by
  constructor
  · intro hit
    obtain ⟨n,h,rfl⟩ := Option.map_eq_some_iff.mp hit
    have raw := (ok.inverse _ _).mp h
    obtain ⟨lo,hi,_⟩ := ok.extent _ _ raw
    have fit : n < 2^32 := Nat.lt_succ_of_le (Nat.le_trans lo hi)
    rw [Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt fit]
    exact raw
  · intro hit
    rw [locate,(ok.inverse _ _).mpr hit]
    simp [Nat.toUInt32]

/-- Full keys that share a base still have disjoint final paths. -/
theorem disjoint {t : Table} (ok : Valid t) {a b p}
    (ha : locate t a = some p) (hb : locate t b = some p) : a = b :=
  Option.some.inj (((inverse ok _ _).mp ha).symm.trans ((inverse ok _ _).mp hb))

def read (i : Hash) (raw : Bytes) : Option Key :=
  let k := (PortKey.read raw).2
  if PortKey.encode i k = raw then some k else none

theorem read_iff {i raw k} : read i raw = some k ↔ raw = PortKey.encode i k := by
  constructor
  · simp only [read]
    split
    · rename_i e
      intro h
      exact e.symm.trans (congrArg (PortKey.encode i) (Option.some.inj h))
    · simp
  · rintro rfl
    simp [read,PortKey.recover]

def dictionary (t : Table) (i : Hash) (p : UInt32) :=
  ((t.raw p.toNat).bind (read i)).map Key.project

def commitment (t : Table) (p : UInt32) (u : QuantityWords.Units) :=
  FundedLeaf.commit ((t.raw p.toNat).getD []) u

theorem resolved {t : Table} (ok : Valid t) {i k p}
    (hit : locate t (PortKey.encode i k) = some p) :
    dictionary t i p = some k.project ∧
    ∀ u, commitment t p u = FundedLeaf.commit (PortKey.encode i k) u := by
  have bytes := (inverse ok _ _).mp hit
  simp [dictionary,commitment,bytes,read_iff.mpr (rfl : PortKey.encode i k = _)]

theorem canonical {t : Table} (ok : Valid t) {i a p}
    (hit : dictionary t i p = some a) :
    ∃ k, k.project = a ∧ locate t (PortKey.encode i k) = some p := by
  obtain ⟨k,h,rfl⟩ := Option.map_eq_some_iff.mp hit
  obtain ⟨raw,r,hk⟩ := Option.bind_eq_some_iff.mp h
  exact ⟨k,rfl,(inverse ok _ _).mpr (by rw [← read_iff.mp hk];exact r)⟩

theorem unique {t : Table} (ok : Valid t) {i a p q}
    (left : dictionary t i p = some a) (right : dictionary t i q = some a) : p = q := by
  obtain ⟨k,e,h⟩ := canonical ok left
  obtain ⟨l,f,g⟩ := canonical ok right
  cases GrantLookup.key_eq.mp (e.trans f.symm)
  exact Option.some.inj (h.symm.trans g)

/-- One map lookup suffices for both participants in a self-transfer. -/
theorem member {rows maxKeys maxSteps t i k}
    (pass : build rows maxKeys maxSteps = some t) (mem : PortKey.encode i k ∈ rows) :
    ∃ p, dictionary t i p = some k.project ∧
      ∀ u, commitment t p u = FundedLeaf.commit (PortKey.encode i k) u := by
  obtain ⟨ok,keys⟩ := built pass
  obtain ⟨n,h⟩ := Option.isSome_iff_exists.mp ((keys _).mpr mem)
  exact ⟨n.toUInt32,resolved ok (i := i) (k := k) (by simp [locate,h])⟩
end Fastpq.Security.FundedDictionary
