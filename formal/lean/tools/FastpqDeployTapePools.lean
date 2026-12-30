import FastpqDeployTapeDeposit

/-! Construct the archive reader's pool observations from the original
ledger charges and a single mounted word reader. The free list of nested
owner identities in the generic recovery theorem is no longer supplied
by the caller. The completed linked check reads only present charges.
TODO: derive the pool object and the lifetime of its Arc from the host. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct EffectCustody {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn belongs_to(&self, pool: &AllocationBudget) -> bool {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::impl FundedRecord
-- Rust: crates/iroha_allocation/src/lib.rs::impl AllocationCharge {
namespace Fastpq.Security.DeployTapePools
open DeployTapeAllocate (Supply Issued)
open DeployTapeDeposit (Outputs charges reader)
open DeployTapeDigitGrant (Lease)
open DeployTapeCells (Charges)
open DeployArchiveRead (Full Tape Media recover)
open DeployArchiveRecord (Owners TapeOwners Context Limits)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 820000

abbrev Reader := Nat → Nat

def pool (m : Reader) (w : Lease) := m (w.owner+8)
def collect (m : Reader) (xs : Charges) :=
  (List.finRange 5).filterMap (fun k => (xs k).map (pool m))
def nested (u : Supply) (os : Outputs) (m : Reader) (i : Nat) (t : Tape) :=
  t.effects.zipIdx.flatMap fun p => collect m (charges u os i p.2 p.1)
def inside (u : Supply) (os : Outputs) (m : Reader) (i : Nat) (t : Tape) : TapeOwners :=
  ⟨m ((u.effects i).owner+8),m ((u.ledgers i).owner+8),nested u os m i t⟩

variable {u : Supply} {r : Full} {lim : Limits} {os : Outputs}
  {i j : Nat} {t : Tape} {item : FundedTape.Effect}
  {k : Fin 5} {w : Lease} {xs : Charges} {m : Reader}

theorem included {p : Nat} :
    p ∈ collect m xs ↔ ∃ a b, xs a = some b ∧ pool m b = p := by
  rw [collect,List.mem_filterMap]
  constructor
  · rintro ⟨a,_,found⟩
    exact ⟨a,Option.map_eq_some_iff.mp found⟩
  · rintro ⟨a,b,h,rfl⟩
    exact ⟨a,List.mem_finRange a,by rw [h];rfl⟩

theorem present (row : t.effects[j]? = some item) (has : charges u os i j item k = some w) :
    pool m w ∈ nested u os m i t :=
  List.mem_flatMap.mpr ⟨(item,j),List.mk_mem_zipIdx_iff_getElem?.mpr row,
    included.mpr ⟨k,w,has,rfl⟩⟩

theorem counted {p : Nat} :
    p ∈ nested u os m i t ↔
    ∃ j e k w, t.effects[j]? = some e ∧ charges u os i j e k = some w ∧ pool m w = p := by
  constructor
  · intro h
    obtain ⟨⟨e,j⟩,row,found⟩ := List.mem_flatMap.mp h
    obtain ⟨a,b,has,eq⟩ := included.mp found
    exact ⟨j,e,a,b,List.mk_mem_zipIdx_iff_getElem?.mp row,has,eq⟩
  · rintro ⟨j,e,k,w,row,has,rfl⟩
    exact present row has

noncomputable section

def owners (g : Issued u r lim) (os : Outputs) : Owners :=
  let m := reader g os
  ⟨m (u.entries.owner+8),m (u.leaves.owner+8),m (u.tapes.owner+8),
   r.tapes.zipIdx.map (fun p => inside u os m p.2 p.1)⟩

def media (g : Issued u r lim) (os : Outputs) (raw : Bytes) (stable : Bool) : Media :=
  ⟨raw,owners g os,stable⟩

def root (m : Reader) (budget : Nat) := m (m budget+8)
def context {P : Type} (c : Context P) (m : Reader) (budget : Nat) :=
  {c with pool := root m budget}

variable {P : Type} [DecidableEq P] {c : Context P} {budget : Nat}
  {raw : Bytes} {stable : Bool} {g : Issued u r lim}

def Recovered (c : Context P) (g : Issued u r lim) (os : Outputs)
    (budget : Nat) (raw : Bytes) (stable : Bool) :=
  recover (context c (reader g os) budget) lim (media g os raw stable) = some r

theorem member (ok : Recovered c g os budget raw stable) (found : r.tapes[i]? = some t) :
    let rd := reader g os
    rd ((u.effects i).owner+8) = root rd budget ∧
    rd ((u.ledgers i).owner+8) = root rd budget ∧
    ∀ p ∈ nested u os rd i t, p = root rd budget := by
  have granted := (DeployArchiveRead.accepted.mp ok).owned
  have all := (DeployArchiveRecord.belongs_iff.mp granted).2.2.2.2
  have mem : inside u os (reader g os) i t ∈ (owners g os).inner :=
    List.mem_map.mpr ⟨(t,i),List.mk_mem_zipIdx_iff_getElem?.mpr found,rfl⟩
  exact all _ mem

theorem matchesPool (ok : Recovered c g os budget raw stable) (found : r.tapes[i]? = some t)
    (row : t.effects[j]? = some item) (has : charges u os i j item k = some w) :
    reader g os (w.owner+8) = root (reader g os) budget :=
  (member ok found).2.2 _ (present row has)

#print axioms included
#print axioms present
#print axioms counted
#print axioms member
#print axioms matchesPool
end
end Fastpq.Security.DeployTapePools
