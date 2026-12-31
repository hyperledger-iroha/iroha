import FastpqDeployTapeOverlay

/-! The linked conversion borrows the five quantities at their addresses
in the owned operation. Read the operation and all common fields from
one image. The proof uses the actual non-contiguous ranges it reads.
In particular the padding between sign and scale is unconstrained. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs::impl<'a> From<&'a FastpqExecutionEffectV1> for FastpqExecutionEffectRefV1<'a> {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
namespace Fastpq.Security.DeployTapeUnified
open DeployTapeStorage (Region Memory Separate same view)
open DeployTapeMagnitude (active amount body)
open DeployTapeOverlay (material memory bytes)
open DeployTapePayload (source projected original)
open DeployTapeDigitPool (Requests Live)
open DeployTapeSlots (find quantity)
open DeployTapePrefix (base)
open DeployTapeConcrete (layout)
open DeployTapeHeap (regions State)
open DeployArchiveRead (Full Tape Media)
open DeployContext (read read64)
open FundedTape (Effect)
set_option maxHeartbeats 650000
set_option maxRecDepth 16384

structure Ready (rs : List Region) (x : Requests) : Prop where
  ok : Separate rs
  whole : DeployTapeLocations.Whole rs
  live : Live rs x
  valid : ∀ a, EffectQuantity.Valid (quantity layout rs a)

variable {rs : List Region} {x : Requests} {a j : Nat} {xs : List Effect} {e : Effect}
  {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {file : Media} {s : State} {r : Full}

theorem prepare (ok : Separate (regions s r)) (live : Live (regions s r) x)
    (read : DeployArchiveRead.recover c lim file = some r) : Ready (regions s r) x :=
  ⟨ok,DeployTapeLocations.heap s r,live,DeployTapeAmounts.all read s⟩

theorem loaded (h : Ready rs x) (m : Memory) (onA : active rs a = true) :
    let q := quantity layout rs a
    let b := bytes rs x m
    amount b a = some q ∧ body b a = some (EffectQuantity.body q) ∧
      (material rs x m).quantity a = q := by
  obtain ⟨v,c⟩ := DeployTapeOverlay.numeric h.ok h.whole h.live m onA (h.valid a)
  refine ⟨v,c,?_⟩
  change (amount (bytes rs x m) a).getD _ = _
  rw [v]
  rfl

theorem activeSlot (h : Ready rs x)
    (mem : DeployTapeLoop.buffer a xs ∈ rs) (hit : xs[j]? = some e)
    {k : Nat} (slot : k < 5) (someValues : base e.op < 440) :
    let off := base e.op + 40*k
    let addr := a+512*j+off
    active rs addr = true ∧ quantity layout rs addr = DeployTapeEncode.quantity e.op off := by
  have endPos := (DeployTapePrefix.bounded slot someValues).2
  have atSlot := DeployTapeSlots.offset h.ok.1 mem hit (base e.op+40*k) (by omega)
  have pos := DeployTapeOverlay.inside slot someValues
  simp only [active,quantity,atSlot,show base e.op+40*k < 440 by omega,
    ↓reduceIte,pos,decide_true,layout,and_self]

theorem decode (h : Ready rs x) (m : Memory)
    (mem : DeployTapeLoop.buffer a xs ∈ rs) (hit : xs[j]? = some e) :
    let s := material rs x m
    read64 (source s (a+512*j)) 0 ≤ 4 ∧ original s (a+512*j) = e.op := by
  apply DeployTapePrefix.recover (x := bytes rs x m)
    (q := fun b => (amount (bytes rs x m) b).getD ⟨0,0⟩) (op := e.op) (a := a+512*j)
  · exact DeployTapeOverlay.header h.ok h.whole h.live m mem hit
  · intro k lt pos
    obtain ⟨onA,same⟩ := activeSlot h mem hit lt pos
    exact (loaded h m onA).2.2.trans same

theorem common (h : Ready rs x) (m : Memory)
    (mem : DeployTapeLoop.buffer a xs ∈ rs) (hit : xs[j]? = some e) :
    let row := source (material rs x m) (a+512*j)
    read row 504 4 = e.ordinal.toNat ∧ DeployTapeLoop.hash row 440 = e.authority ∧
      DeployTapeLoop.hash row 472 = e.purpose := by
  refine ⟨DeployContext.readWritten _ _ _ _ ?_ e.ordinal.toNat_lt,
    DeployTapeLoop.loaded ?_,DeployTapeLoop.loaded ?_⟩
  all_goals
    intro i hi
    simp only [source,material,DeployTapeOverlay.read,DeployTapeEncode.fromBytes]
    rw [DeployTapeOverlay.ordinary h.ok h.whole h.live m mem hit (by omega) (.inr (by omega)),
      DeployTapeSlots.suffix layout m h.ok.1 mem hit _ (by omega) (by omega)]
    simp only [DeployTapeLoop.body,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

theorem element (h : Ready rs x) (m : Memory)
    (mem : DeployTapeLoop.buffer a xs ∈ rs) (hit : xs[j]? = some e) :
    let s := material rs x m
    read64 (source s (a+512*j)) 0 ≤ 4 ∧ projected s (a+512*j) = e ∧
      DeployTapeLoop.borrow (memory rs x m) (a+512*j) = some e := by
  let s := material rs x m
  have good := decode h m mem hit
  have bound := (DeployTapeStorage.addressable h.ok mem hit 511 (by decide)).1
  have fits : a+512*j+512 ≤ 2^64 := by omega
  obtain ⟨ord,auth,purpose⟩ := common h m mem hit
  have row : projected s (a+512*j) = e := by
    simp only [projected,DeployTapePayload.operation s _ good.1 fits,good.2,
      DeployTapePayload.build,ord,auth,purpose,UInt32.ofNat_toNat,s]
  exact ⟨good.1,row,(DeployTapePayload.correspondence s _ good.1 fits).trans (congrArg some row)⟩

theorem scan (h : Ready rs x) (m : Memory)
    (mem : DeployTapeLoop.buffer a xs ∈ rs) (journal : EffectJournal.Journal) :
    DeployTapeLoop.scan (memory rs x m) a xs.length 0 journal =
      EffectJournal.scan EffectWire.frame journal xs := by
  apply DeployTapeLoop.scanned
  intro i item hit
  have fit := (DeployTapeStorage.addressable h.ok mem hit 0 (by decide)).1
  rw [Nat.add_zero] at fit
  rw [Nat.zero_add,Nat.mod_eq_of_lt fit]
  exact (element h m mem hit).2.2

theorem digest (h : Ready rs x) (m : Memory) {p : Nat} {t : Tape}
    (head : same (view (memory rs x m) p) (DeployTapeHeader.tape a t) 152)
    (mem : DeployTapeLoop.buffer a t.effects ∈ rs) (pos : 0 < t.effects.length) :
    DeployTapeHeader.digest (memory rs x m) p = DeployArchiveRecord.hashTape t := by
  obtain ⟨_,_,fits,short⟩ := h.ok.2 _ mem
  simp only [DeployTapeLoop.buffer,DeployTapeStorage.array] at fits short
  obtain ⟨base,len,en,src⟩ := DeployTapeHeader.header head (by omega) (by omega)
  simp only [DeployTapeHeader.digest,base,len,DeployTapeHeader.decodedSource src,
    DeployTapeHeader.decodedEntry en,scan h m mem]
  rfl

#print axioms prepare
#print axioms loaded
#print axioms activeSlot
#print axioms decode
#print axioms common
#print axioms element
#print axioms scan
#print axioms digest
end Fastpq.Security.DeployTapeUnified
