import FastpqPlanObject
import FastpqHeapReceipt

/-! Fill the separate vector temporaries used by the seven constructors
and the five index clones. Read every retained descriptor through the
relocated producer and decoder projections. The placement hypothesis is
unchanged. It supplies no observations about the resulting memory. -/
namespace Fastpq.Security.PlanEntry
open BodyArguments (proofSlot entrySP)
open HeapBridge (dst src Placed located)
open HeapPlan (Address Initialized)
open ReturnBytes (Memory)
open DecodedHeap (Request header)
open ProofArrays (DeepProof)
set_option maxRecDepth 16384
set_option maxHeartbeats 3000000

def temp (q : Request) := {q with slot := PlanMoves.origin q.slot}

def tape (m : Memory) (a : Address) (d : DeepProof) :=
  HeapWrite.store m ((src a d).map temp)

def inputs (m : Memory) (a : Address) (d : DeepProof) :=
  PlanMoves.produce (tape m a d)

def build (m : Memory) (a : Address) (d : DeepProof) :=
  DecodeMoves.execute DecodeMoves.allMoves (inputs m a d)

theorem lower (a : Address) (d : DeepProof) (ok : Placed a d)
    (q : Request) (mem : q ∈ src a d) : 0x1400 ≤ q.slot := by
  obtain ⟨r,hr,rfl⟩ := List.mem_map.mp mem
  change 0x1400 ≤ HeapBridge.origin r.slot
  rcases located a d ok.1 r hr with high | ⟨t,ht,e⟩
  · simp only [HeapBridge.origin,high,↓reduceIte]
    unfold entrySP at high
    omega
  · rw [e]
    have checked : (DecodedRecipe.proof ++ DecodedRecipe.plans).all
        (fun b => decide (0x1400 ≤ HeapBridge.origin (proofSlot+b.field.offset))) = true := by
      decide +kernel
    exact of_decide_eq_true (List.all_eq_true.mp checked t ht)

/-- Translating the low-address group downwards preserves its internal
spacing and increases the distance to every other descriptor. -/
theorem separated (a : Address) (d : DeepProof) (ok : Placed a d) :
    ((src a d).map temp).Pairwise HeapWrite.Separate := by
  apply List.pairwise_map.mpr
  apply List.Pairwise.imp_of_mem _ ok.2.1
  intro x y hx hy apart
  have lx := lower a d ok x hx
  have ly := lower a d ok y hy
  simp only [temp,HeapWrite.Separate,ReturnBytes.Apart,PlanMoves.origin] at apart ⊢
  split <;> split <;> omega

theorem filled (m : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (q : Request) (mem : q ∈ dst a d) :
    header (tape m a d) (PlanMoves.origin (HeapBridge.origin q.slot)) = some q.header := by
  have fits : ∀ r ∈ (src a d).map temp, HeapWrite.Fits r := by
    intro r hr
    obtain ⟨s,hs,rfl⟩ := List.mem_map.mp hr
    obtain ⟨t,ht,rfl⟩ := List.mem_map.mp hs
    exact (ok.2.2 t ht).2
  exact HeapWrite.header m _ (separated a d ok) fits (temp (HeapBridge.relocate q))
    (List.mem_map.mpr ⟨_,List.mem_map.mpr ⟨q,mem,rfl⟩,rfl⟩)

theorem initialized (m : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (q : Request) (mem : q ∈ dst a d) : Initialized (build m a d) q := by
  have got := PlanObject.retained (tape m a d) q.slot (located a d ok.1 q mem)
  rw [PlanObject.transfers,Option.map_some,filled m a d ok q mem] at got
  exact ⟨(ok.2.2 q mem).1,Option.some.inj got⟩

theorem branch (r : Native.Abi.Relation) (x : DecodeObject.Niche) (m : Memory)
    (a : Address) (d : DeepProof) (ok : Placed a d) :
    DecodeObject.testPC r x (inputs m a d) = DecodeObject.expectedPC (DecodeObject.site r x).code := by
  obtain ⟨q,mem,ptr⟩ := HeapEntry.at_start a d r x
  obtain ⟨v,present⟩ := initialized m a d ok q mem
  rw [build,HeapBridge.restored _ _ (located a d ok.1 q mem),ptr] at present
  obtain ⟨_,_,_,_,stride,_,_,size,_⟩ := v
  exact DecodeObject.success_pc _ _ _ q present stride size

def replay (r : Native.Abi.Relation) (m : Memory) (a : Address) (d : DeepProof) :=
  PlanObject.extracted.bind fun xs =>
    DecodeObject.replayMoves r (DecodeMoves.execute xs (tape m a d))

theorem image (r : Native.Abi.Relation) (m : Memory) (a : Address) (d : DeepProof) :
    replay r m a d = some (build m a d) := by
  rw [replay,PlanObject.transfers,Option.bind_some,DecodeObject.replayMoves,
    DecodeObject.chronological]
  rfl

theorem recovered (r : Native.Abi.Relation) (m : Memory) (a : Address) (d : DeepProof)
    (ok : Placed a d) :
    (replay r m a d).bind (fun b => DecodedHeap.schedule b proofSlot) = some (dst a d) := by
  rw [image,Option.bind_some]
  exact HeapPlan.recovered _ _ _ (HeapBuild.program a d) (initialized m a d ok)

/-- The extra discriminant read in Result::expect tests the first
capacity of the five collected plans, immediately before copy 183. -/
def expectPC (m : Memory) (a : Address) (d : DeepProof) : Option Nat := do
  let xs ← PlanObject.extracted
  let s := DecodeMoves.execute (xs.take 182) (tape m a d)
  let w ← ReportDrop.word s (DecodeMoves.plansSP+0x588)
  let block := PlanObject.window .expect0
  let [0xf9400009,0xd2800008,0xb1000529,0x9a9f1508,0x37000048,j] :=
    block.live.drop 8 | none
  return if (w+1)%2^64 = 0 then block.base+4*14 else block.base+4*(13+j%2^26)

theorem expect_success (m : Memory) (a : Address) (d : DeepProof)
    (ok : Placed a d) : expectPC m a d = some (PlanObject.window .expect27).base := by
  let n := (HeapBuild.dimensions d 0).1
  let q := HeapPlan.atField (HeapPlan.base proofSlot) ⟨520,8,8⟩ (HeapBuild.buffer a 27 n n 8)
  have atRound : (dst a d)[27]? = some q := by rfl
  have mem := List.mem_of_getElem? atRound
  have first := (DecodedHeap.header_iff _ _ _).mp (filled m a d ok q mem) |>.1
  let dstSlot := DecodeMoves.plansSP+0x588
  let srcSlot := PlanMoves.origin (HeapBridge.origin (proofSlot+520))
  have source : DecodeMoves.origin (PlanMoves.moves.take 182).reverse dstSlot 8 =
      some srcSlot := by decide +kernel
  have word : ReportDrop.word
      (DecodeMoves.execute (PlanMoves.moves.take 182) (tape m a d)) dstSlot =
      some q.header.capacity := by
    unfold ReportDrop.word DecodeMoves.execute
    rw [DecodeMoves.load_eq _ (tape m a d) dstSlot srcSlot 8
      (DecodeMoves.origin_ok _ _ _ _ _ source)]
    exact first
  obtain ⟨_,_,_,_,stride,_,_,size,_⟩ := (ok.2.2 q mem).1
  have low := Nat.le_mul_of_pos_right q.header.capacity stride
  unfold DecodedHeap.Request.bytes at size
  have nz : (q.header.capacity+1)%2^64 ≠ 0 := by
    rw [Nat.mod_eq_of_lt (by omega)]
    omega
  unfold dstSlot at word
  simp only [expectPC,PlanObject.transfers,bind,Option.bind_some,word]
  change some (if (q.header.capacity+1)%2^64 = 0 then 0x199824 else 0x199858) = _
  simp only [nz,↓reduceIte]
  rfl

open FieldRealization FixedAirInputs
open HeapReceipt (Ready run frame)

theorem retained (p : NoritoProof.Bytes) (u : Implementation.Submission) (c : PaymentDecision.Frame)
    (a : Address) (owner : ReportDrop.Owners) (v : Verifier.Profile Base Extension)
    (h : StatementVerifier.Program) (log : Oracle.Table) (ready : Ready p u c a owner) {g t}
    (pass : run p u c a owner v h log = some (g,t)) :
    ∃ d m z, NoritoScope.decode u.env (Implementation.wire p u) = some d ∧
      u.bytes = NoritoProof.encode d ∧ d.rowRoot = t.1 ∧
      PaymentDecision.after (frame p u c a g) t = some m ∧ SingleHeap.derive owner m = some g ∧
      DecodedReturn.trace g m = some z ∧ z.requests = dst a d ∧ z.requests.length = 39 ∧
      (∀ q ∈ z.requests, Initialized (build c.memory a d) q) ∧
      (∀ x, DecodeObject.testPC c.context.r x (inputs c.memory a d) =
        DecodeObject.expectedPC (DecodeObject.site c.context.r x).code) ∧
      (replay c.context.r c.memory a d).bind
        (fun b => DecodedHeap.schedule b proofSlot) = some z.requests := by
  obtain ⟨d,m,z,wire,bytes,root,written,start,trace,same,count,_⟩ :=
    HeapReceipt.retained p u c a owner v h log ready pass
  have ok := ready.placement d wire
  refine ⟨d,m,z,wire,bytes,root,written,start,trace,same,count,?_,
    fun x => branch _ x _ _ _ ok,?_⟩
  · rw [same]
    exact initialized _ _ _ ok
  · rw [same]
    exact recovered _ _ _ _ ok

end Fastpq.Security.PlanEntry
