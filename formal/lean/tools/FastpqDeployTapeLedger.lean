import FastpqDeployTapeCombined

/-! Locate the completed custody row of a selected effect in the charged
snapshot. The pointer, length, charge and owner come from the 56 bytes
following the displaced effects charge. The row and its last quantity
fit in the very allocation returned for that tape.
TODO: derive the physical writes of each charge from the production
decoder and prove that they survive until the pool check. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct EffectCustody {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::ledger.push_reserved(effect.custody);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::custody.parser = None;
namespace Fastpq.Security.DeployTapeLedger
open DeployTapeAllocate (state Issued Supply fields filled)
open DeployTapeSnapshot (node heap)
open DeployTapeStorage (same view)
open DeployTapeHeader (atByte)
open DeployTapeHeap (regions)
open DeployTapeDigitPool (Requests)
open DeployTapeBorrow (Selected)
open DeployArchiveRead (Full Tape)
open DeployContext (read64)
set_option maxHeartbeats 800000
set_option maxRecDepth 16384
noncomputable section

variable {r : Full} {lim : DeployArchiveRecord.Limits} {u : Supply}
  {x : Requests} {i j : Nat} {t : Tape} {l : SourceAdmission.Leaf}
  {v : DeployView.Calls} {env : DeployCredit.Environment} {e : DeployPrepare.Entry}

def address (m : Nat → Nat) (e : DeployPrepare.Entry) (j : Nat) :=
  m (e.effects+184)+1168*j

theorem ledger (g : Issued u r lim) (h : DeployTapeUnified.Ready (regions (state g) r) x)
    (hit : Selected (state g) r x i t l v env e) :
    let m := (node (state g) r x).m
    m (e.effects+184) = (u.ledgers i).backing.base ∧
    m (e.effects+192) = m (e.effects+16) ∧
    m (e.effects+192) = l.count.toNat ∧
    m (e.effects+208) = 1168*t.effects.length ∧
    m (e.effects+216) = (u.ledgers i).owner ∧
    m (e.effects+224) = t.effects.length := by
  obtain ⟨_,_,tail⟩ := DeployTapeAllocate.nested g hit.tape
  have shared := DeployTapeSnapshot.tape h hit.tape
  have row : same (atByte (view (heap (state g) r x) e.effects) 176)
      (filled (u.ledgers i)) 56 := by
    rw [hit.effects]
    exact fun j lt => (shared (176+j) (by omega)).trans (tail j lt)
  have load (off : Nat) (bound : off+8 ≤ 56) :
      (node (state g) r x).m (e.effects+(176+off)) = read64 (filled (u.ledgers i)) off := by
    rw [DeployTapeSnapshot.words h,← DeployTapeStorage.views]
    exact DeployTapeAllocate.word row bound
  obtain ⟨_,ptr,n,_,amount,owner,cap⟩ := fields (g.nested i t hit.tape).2
  have len := (load 16 (by decide)).trans n
  exact ⟨(load 8 (by decide)).trans ptr,len.trans hit.size.symm,len.trans hit.count,
    (load 32 (by decide)).trans amount,(load 40 (by decide)).trans owner,
    (load 48 (by decide)).trans cap⟩

theorem located (g : Issued u r lim) (h : DeployTapeUnified.Ready (regions (state g) r) x)
    (hit : Selected (state g) r x i t l v env e) {item : FundedTape.Effect}
    (row : t.effects[j]? = some item) (k : Fin 5) :
    let m := (node (state g) r x).m
    let p := address m e j
    let cell := p + (1048 + 24*k.val)
    j < m (e.effects+192) ∧
    p = (u.ledgers i).backing.base + 1168*j ∧
    cell % 8 = 0 ∧ p ≤ cell ∧ cell+24 ≤ p+1168 ∧
    p+1168 ≤ (u.ledgers i).backing.base + m (e.effects+208) ∧
    (u.ledgers i).backing.base + m (e.effects+208) ≤ 2^64 := by
  obtain ⟨ptr,eq,_,size,_,_⟩ := ledger g h hit
  have fits := (u.ledgers i).backing.fits
  change (u.ledgers i).backing.base + 1168*(u.ledgers i).backing.capacity ≤ 2^64 at fits
  rw [DeployTapeAllocate.count (g.nested i t hit.tape).2] at fits
  have align := (u.ledgers i).backing.aligned
  have index := (List.getElem?_eq_some_iff.mp row).choose
  simp only [address,ptr,eq,hit.size,size]
  refine ⟨index,True.intro,?_,?_,?_,?_,fits⟩
  all_goals omega

#print axioms ledger
#print axioms located
end
end Fastpq.Security.DeployTapeLedger
