import FastpqDispatchAdmission

/-! The block verifier retains signature results only if it can reserve
the entire vector. The prepared owners and gate records come from the
block reader. The receipt cursor counts signed inputs, including sealed
reveals, and the consumer empties the vector before freezing admission.

This projection starts at the successful block validation branch. It
uses membership for the covered-address search and the canonical signed
bytes for each prepared identity. TODO: refine the sorted address table,
identity memo and allocation outcome to the host. Step S validity of the
selected transfer comes independently from charged authentication. -/

-- Rust: crates/iroha_core/src/block.rs::fn validate_with_profile<'state>(
-- Rust: crates/iroha_core/src/block.rs::fn prepare_external_transactions_and_digests<'b>(
-- Rust: crates/iroha_core/src/block.rs::pub(crate) struct VerifiedSignature(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn block_input_identities(
-- Rust: crates/iroha_core/src/tx.rs::fn from_inputs(inputs: Vec<GatedInput<'b>>) -> Self {
-- Rust: crates/iroha_core/src/state.rs::pub(crate) fn retain_network_signatures(
-- Rust: crates/iroha_core/src/state.rs::pub(crate) fn take_network_signatures(
-- Rust: crates/iroha_core/src/state/output_network.rs::pub(super) fn execute_network_sources(
namespace Fastpq.Security.DispatchRetention
open BlockReader (Block Slot borrow ordinal Aligned measured)
open DispatchFreeze (Context Receipt)
open DispatchValidation (Mode Decision Approved refuse)
open DispatchAdmission (Selected position ticketAt result)
open DispatchNetwork (Borrow)
open DispatchReceipt (key fits)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 1500000
set_option maxRecDepth 8192
noncomputable section

abbrev Signed := UInt64 × Bytes

/-- Membership in the vector of addresses whose length check succeeded. -/
def covers (b : Block) (ptr : UInt64) : Bool :=
  b.gates.any (fun g => g.1 == ptr && g.2.isSome)

/-- Each prepared row has the borrowed bytes at that signed ordinal.
The two absent branches correspond to the two option propagations in
the verifier's filter_map. -/
def issue (b : Block) (row : Option UInt64 × Signed) : Option Receipt := do
  let owner ← row.1
  if covers b owner then return key row.2.2 else none

def collect (b : Block) :=
  (b.owners.zip (b.slots.filterMap borrow)).filterMap (issue b)

theorem covered {b : Block} (aligned : Aligned b) {a : Signed}
    (member : a ∈ b.slots.filterMap borrow) : covers b a.1 = true := by
  unfold covers
  rw [aligned.1]
  exact List.any_eq_true.mpr ⟨measured a,List.mem_map.mpr ⟨a,member,rfl⟩,
    by simp [measured]⟩

theorem issued {b : Block} {xs : List Signed} (all : ∀ a ∈ xs, covers b a.1 = true) :
    ((xs.map fun a => some a.1).zip xs).filterMap (issue b) = xs.map (fun a => key a.2) := by
  induction xs with
  | nil => rfl
  | cons a xs ih =>
    have present := all a (by simp)
    have later := ih (fun x h => all x (by simp [h]))
    simp only [List.map_cons,List.zip_cons_cons,List.filterMap_cons,later]
    simp [issue,present]

theorem complete {b : Block} (aligned : Aligned b) :
    collect b = (b.slots.filterMap borrow).map (fun a => key a.2) := by
  unfold collect
  rw [aligned.2.1]
  exact issued (fun _ h => covered aligned h)

/-- The newly constructed StateBlock starts empty. A failed reservation
does not install a partial vector, even if some entries would fit. -/
def retain (b : Block) (genesis reserve : Bool) (previous : List Receipt) :=
  if !genesis && reserve then collect b else previous

def take (stored : List Receipt) : List Receipt × List Receipt := (stored,[])

def load (b : Block) (base : Context) (reserve : Bool) : Context :=
  { base with receipts := (take (retain b base.isGenesis reserve [])).1 }

theorem consumed (b : Block) (genesis reserve : Bool) (previous : List Receipt) :
    let stored := retain b genesis reserve previous
    (take stored).1 = (if !genesis && reserve then collect b else previous) ∧
    take (take stored).2 = ([],[]) := by
  exact ⟨rfl,rfl⟩

theorem count {b : Block} (aligned : Aligned b) (base : Context) (reserve : Bool) :
    (load b base reserve).receipts.length =
      if !base.isGenesis && reserve then b.owners.length else 0 := by
  have h := (consumed b base.isGenesis reserve []).1
  change (take (retain b base.isGenesis reserve [])).1.length = _
  rw [h,complete aligned,aligned.2.1]
  split <;> simp

theorem receipt {b : Block} (aligned : Aligned b) {i : Nat} {s : Slot}
    (found : b.slots[i]? = some s) {a : Signed} (signed : borrow s = some a)
    (base : Context) (reserve : Bool) :
    (load b base reserve).receipts[ordinal b i]? =
      if !base.isGenesis && reserve then some (key a.2) else none := by
  have h := (consumed b base.isGenesis reserve []).1
  have hit : (b.slots.filterMap borrow)[ordinal b i]? = some a :=
    BlockReader.filtered_at found signed
  change (take (retain b base.isGenesis reserve [])).1[ordinal b i]? = _
  rw [h,complete aligned]
  split <;> simp [hit]

/-- A retained ticket only needs the envelope traversal. A fresh check
only needs the payload traversal. A failure of the unused traversal
cannot change the selected result. -/
def expected (kept : Bool) (m : Mode) (raw : Bytes) : Decision :=
  if kept then
    if fits m.receipt raw then .reused else
      match m.receipt.stream with
      | .ok () => .reused
      | .error err => refuse err
  else
    match m.payload with
    | .ok () => .verified
    | .error err => refuse err

variable {b : Block} {d : Evidence} {c : PaymentInput.Context} {raw : Bytes} {x : Borrow}

theorem response (good : Approved c raw d x.envelope) (base : Context) (m : Mode) (kept : Bool)
    (actual : ticketAt base b d = if kept then some (key raw) else none) :
    result base b c d m raw x = expected kept m raw := by
  unfold result
  rw [actual]
  cases kept with
  | true =>
    have facts := good.2.2.2.2 m (some (key raw))
    cases fit : fits m.receipt raw with
    | true =>
      simpa only [expected,fit,↓reduceIte] using
        facts.2.1.mpr ⟨rfl,.inr (.inl fit),.inl rfl⟩
    | false =>
      cases status : m.receipt.stream with
      | ok u =>
        cases u
        simpa only [expected,fit,status,Bool.false_eq_true,↓reduceIte] using
          facts.2.1.mpr ⟨rfl,.inr (.inr status),.inl rfl⟩
      | error err =>
        simpa only [expected,fit,status,Bool.false_eq_true,↓reduceIte] using
          facts.2.2.2 _ err rfl fit status
  | false =>
    have facts := good.2.2.2.2 m none
    cases status : m.payload with
    | error err =>
      simpa only [expected,status,Bool.false_eq_true,↓reduceIte] using
        facts.2.2.1 err (.inl rfl) (by simp) status
    | ok u =>
      cases u
      have accepted := facts.1.mpr ⟨.inl rfl,.inr status⟩
      have fresh := mt facts.2.1.mp (by simp)
      simp only [expected,status,Bool.false_eq_true,↓reduceIte]
      generalize DispatchValidation.check _ _ _ _ _ _ = answer at accepted fresh ⊢
      cases answer <;> simp [DispatchValidation.passed] at accepted fresh ⊢

def Retained (c : PaymentInput.Context) (d : Evidence) (raw : Bytes) (b : Block) (x : Borrow) :=
  ∀ (base : Context) (reserve : Bool),
    let kept := !base.isGenesis && reserve
    let loaded := load b base reserve
    loaded.receipts.length = (if kept then b.owners.length else 0) ∧
    ticketAt loaded b d = (if kept then some (key raw) else none) ∧
    take (take loaded.receipts).2 = ([],[]) ∧
    ∀ m, result loaded b c d m raw x = expected kept m raw

theorem retained {src}
    (admission : BlockReader.admitted c.origin c.text raw d c.request src)
    (material : c.origin.material d.block.hash = some b)
    (found : b.slots[position d]? = some (DispatchAdmission.slot x raw))
    (selected : Selected c d raw b x) : Retained c d raw b x := by
  obtain ⟨other,_,same,aligned,_⟩ := (BlockReader.binding_iff ..).mp admission.1
  have eq : other = b := Option.some.inj (same.symm.trans material)
  subst other
  intro base reserve kept loaded
  have hit : ticketAt loaded b d = (if kept then some (key raw) else none) :=
    receipt aligned found (a := (x.ptr,raw)) rfl base reserve
  exact ⟨count aligned base reserve,hit,rfl,fun m => response selected.1 loaded m kept hit⟩

#print axioms covered
#print axioms issued
#print axioms complete
#print axioms consumed
#print axioms count
#print axioms receipt
#print axioms response
#print axioms retained
end
end Fastpq.Security.DispatchRetention
