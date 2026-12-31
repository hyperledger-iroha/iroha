import FastpqDeployDalekWords
import FastpqDeployGuardWords
import FastpqGuardControl

/-! Call and SP projections of both Dalek diagnostic subgraphs.
A linked call retains the current frame. The final branch of ctEq
discards its frame before entering blackBox. The back edge in powLast
does not revisit the prologue. This bounds stack reservations, not the
addresses of arbitrary indirect data accesses. -/
namespace Fastpq.Security.DeployDalekGraph
open GuardControl (invokes target address validLiteral localJump)
set_option maxRecDepth 48000
set_option maxHeartbeats 3000000

inductive Fn where
  | times | pack | blackBox | twice | powLast | pow | ctEq | sqrtRatio
  | step1 | decompress | smallOrder
  deriving DecidableEq, Repr

def all : List Fn := [.times,.pack,.blackBox,.twice,.powLast,.pow,.ctEq,.sqrtRatio,
  .step1,.decompress,.smallOrder]

def entry : Fn → Nat
  | .times => DeployDalekWords.timesEntry
  | .pack => DeployDalekWords.packEntry
  | .blackBox => DeployWords.blackBoxEntry
  | .twice => DeployDalekWords.twiceEntry
  | .powLast => DeployDalekWords.powLastEntry
  | .pow => DeployDalekWords.powEntry
  | .ctEq => DeployDalekWords.ctEqEntry
  | .sqrtRatio => DeployDalekWords.sqrtRatioEntry
  | .step1 => DeployWords.step1Entry
  | .decompress => DeployWords.decompressEntry
  | .smallOrder => DeployWords.smallOrderEntry

def code : Fn → List Nat
  | .times => DeployDalekWords.times
  | .pack => DeployDalekWords.pack
  | .blackBox => DeployWords.blackBox
  | .twice => DeployDalekWords.twice
  | .powLast => DeployDalekWords.powLast
  | .pow => DeployDalekWords.pow
  | .ctEq => DeployDalekWords.ctEq
  | .sqrtRatio => DeployDalekWords.sqrtRatio
  | .step1 => DeployWords.step1
  | .decompress => DeployWords.decompress
  | .smallOrder => DeployWords.smallOrder

def calls : Fn → List (Nat × Fn)
  | .pow => [(262,.times),(266,.times),(354,.times),(358,.powLast),(362,.times),
      (366,.powLast),(370,.times),(374,.powLast),(378,.times),(382,.powLast),
      (386,.times),(390,.powLast),(394,.times),(398,.powLast),(402,.times),
      (406,.powLast),(410,.times)]
  | .ctEq => [(6,.pack),(9,.pack),(14,.blackBox),(20,.blackBox),(26,.blackBox),
      (32,.blackBox),(39,.blackBox),(45,.blackBox),(51,.blackBox),(58,.blackBox),
      (64,.blackBox),(70,.blackBox),(76,.blackBox),(83,.blackBox),(89,.blackBox),
      (95,.blackBox),(101,.blackBox),(107,.blackBox),(114,.blackBox),(120,.blackBox),
      (126,.blackBox),(132,.blackBox),(138,.blackBox),(144,.blackBox),(151,.blackBox),
      (157,.blackBox),(163,.blackBox),(169,.blackBox),(175,.blackBox),(181,.blackBox),
      (187,.blackBox),(194,.blackBox),(200,.blackBox),(206,.blackBox)]
  | .sqrtRatio => [(99,.times),(187,.times),(191,.times),(195,.times),(198,.pow),
      (202,.powLast),(206,.times),(210,.times),(304,.times),(307,.ctEq),
      (336,.ctEq),(346,.times),(349,.ctEq),(354,.times),(356,.blackBox),
      (394,.blackBox),(429,.blackBox)]
  | .step1 => [(131,.times),(142,.sqrtRatio)]
  | .decompress => [(9,.step1),(14,.blackBox),(62,.times)]
  | .smallOrder => [(23,.twice),(38,.times),(42,.times),(46,.times),(59,.twice),
      (73,.times),(77,.times),(81,.times),(94,.twice),(99,.times),
      (103,.times),(107,.times),(111,.times),(130,.times),(134,.times),
      (137,.ctEq),(142,.times),(146,.times),(149,.ctEq),(151,.blackBox)]
  | _ => []

def localSize : Fn → Nat
  | .times | .blackBox | .powLast => 16
  | .pack => 0
  | .twice => 192
  | .pow => 816
  | .ctEq => 96
  | .sqrtRatio => 528
  | .step1 => 304
  | .decompress => 176
  | .smallOrder => 736

def budget : Fn → Nat
  | .pow => 832
  | .ctEq => 112
  | .sqrtRatio => 1360
  | .step1 => 1664
  | .decompress => 1840
  | .smallOrder => 928
  | k => localSize k

def changes : Fn → List (Nat × Int)
  | .times => [(0,16),(126,-16)]
  | .pack => []
  | .blackBox => [(0,16),(3,-16)]
  | .twice => [(0,192),(443,-192)]
  | .powLast => [(0,16),(88,-16)]
  | .pow => [(0,48),(4,768),(416,-768),(419,-48)]
  | .ctEq => [(0,96),(212,-96)]
  | .sqrtRatio => [(0,96),(7,432),(437,-432),(443,-96)]
  | .step1 => [(0,304),(163,-304)]
  | .decompress => [(0,176),(81,-176)]
  | .smallOrder => [(0,48),(4,688),(154,-688),(157,-48)]

/-- Signed amounts below entry SP. Pre-indexed STP and post-indexed
LDP use signed seven-bit offsets scaled by eight. -/
def change (w : Nat) : Int :=
  let k := w/1024%4096
  let f := w/2^22
  if w/32%32 != 31 then 0
  else if f = 0x344 ∧ w%32 = 31 then k
  else if f = 0x244 ∧ w%32 = 31 then -(k : Int)
  else if f = 0xa9800000/2^22 ∨ f = 0xa8c00000/2^22 then
    let off := w/32768%128
    if off < 64 then -((off*8 : Nat) : Int) else (128-off : Nat)*8
  else 0

def allocations (ws : List Nat) := ws.zipIdx.filterMap fun (w,i) =>
  if change w = 0 then none else some (i,change w)

def depth (f : Fn) (i : Nat) :=
  (((changes f).filter (fun t => t.1 < i)).map Prod.snd).sum

theorem frames (f : Fn) : allocations (code f) = changes f := by
  cases f <;> decide +kernel

theorem atWord (f : Fn) (i : Nat) :
    (((allocations (code f)).filter (fun t => t.1 < i)).map Prod.snd).sum = depth f i := by
  rw [frames]; rfl

theorem within (f : Fn) (i : Nat) :
    0 ≤ depth f i ∧ depth f i % 16 = 0 ∧ depth f i ≤ (localSize f : Int) := by
  cases f <;> simp only [depth,changes,localSize,List.filter_cons,List.filter_nil,decide_eq_true_eq]
  all_goals repeat' first | split | simp only [List.map_cons,List.map_nil,List.sum_cons,List.sum_nil]
  all_goals first | decide | omega

def mapped (f : Fn) := (calls f).map fun t => (t.1,entry t.2)

theorem direct (f : Fn) : invokes (entry f) (code f) = mapped f := by
  cases f <;> decide +kernel

theorem sizes : (all.map fun f => (code f).length).sum = 2249 ∧
    (all.map fun f => (calls f).length).sum = 93 := by decide +kernel

theorem destinations (slide : Nat) (f : Fn) :
    invokes (slide+entry f) (code f) = (calls f).map fun t => (t.1,slide+entry t.2) := by
  have h : entry f ≥ 2^28 := by cases f <;> decide
  have eq := congrArg (List.map (fun t : Nat × Nat => (t.1,slide+t.2))) (direct f)
  simp only [invokes,mapped,List.map_map,Function.comp_def] at eq
  rw [invokes,← eq]
  apply List.map_congr_left
  intro i _
  rw [Nat.add_assoc,GuardControl.shifted _ _ _ (by omega)]

def jumps : Fn → List (Nat × Nat × Nat)
  | .powLast => [(84,0x54000001,5)]
  | .ctEq => [(213,0x14000000,6568)]
  | .decompress => [(11,0x34000008,76),(75,0x14000000,77)]
  | _ => []

theorem branches (f : Fn) :
    ((code f).zipIdx.filterMap fun (w,i) => localJump i w) = jumps f := by
  cases f <;> decide +kernel

theorem balanced (f : Fn) : depth f ((code f).length-1) = 0 ∧
    (code f).getLast? = some (if f = .ctEq then 0x140018d3 else 0xd65f03c0) := by
  cases f <;> decide +kernel

theorem tail (slide : Nat) :
    target (slide+entry .ctEq+4*213) (code .ctEq)[213]! = slide+entry .blackBox ∧
    depth .ctEq 213 = 0 := by
  rw [Nat.add_assoc,GuardControl.shifted _ _ _ (by decide)]
  exact ⟨rfl,rfl⟩

theorem localDepths :
    depth .decompress 11 = depth .decompress 76 ∧ depth .decompress 75 = depth .decompress 77 ∧
    depth .powLast 84 = depth .powLast 5 ∧ depth .powLast 5 = 16 := by decide

def literalSites : List (Fn × Nat × Nat × Nat) :=
  [(.decompress,22,16,DeployWords.dalekBiasEntry),
   (.smallOrder,116,1,DeployWords.dalekUnitEntry),
   (.step1,127,1,DeployWords.dalekCurveEntry),
   (.step1,133,16,DeployWords.oneEntry),
   (.step1,146,1,DeployWords.dalekIdentityEntry),
   (.sqrtRatio,341,1,DeployDalekWords.sqrtM1Entry)]

def pages (f : Fn) := (code f).zipIdx.filterMap fun (w,i) =>
  if w &&& 0x9f000000 == 0x90000000 then some i else none

theorem references (f : Fn) :
    pages f = (literalSites.filter fun t => t.1 = f).map fun t => t.2.1 := by
  cases f <;> decide +kernel

theorem checkedLiterals :
    literalSites.all (fun (f,i,k,a) => validLiteral (entry f) (code f) i k a) = true := by
  decide +kernel

theorem relocated {slide : Nat} (aligned : slide%4096 = 0) (f : Fn) (i k a : Nat)
    (site : (f,i,k,a) ∈ literalSites) :
    address slide (entry f) (code f) i k = slide+a := by
  have h : validLiteral (entry f) (code f) i k a = true :=
    List.all_eq_true.mp checkedLiterals (f,i,k,a) site
  have addr := beq_iff_eq.mp (Bool.and_eq_true _ _ |>.mp h).2
  rw [← addr]
  simp only [address]
  omega

def callOK (f : Fn) (s : Nat × Fn) : Bool :=
  decide (depth f s.1 = (localSize f : Int) ∧ s.1+1 < (code f).length ∧
    localSize f + budget s.2 ≤ budget f)

theorem enough (f : Fn) : (calls f).all (callOK f) = true := by
  cases f <;> decide +kernel

theorem edge {f g : Fn} {i : Nat} (h : (i,g) ∈ calls f) :
    depth f i = (localSize f : Int) ∧ i+1 < (code f).length ∧
    localSize f + budget g ≤ budget f := by
  exact of_decide_eq_true (List.all_eq_true.mp (enough f) (i,g) h)

theorem unique {f g : Fn} (eq : entry f = entry g) : f = g := by
  cases f <;> cases g <;> first | rfl | contradiction

theorem closed (slide : Nat) (f g : Fn) (i : Nat) :
    (i,slide+entry g) ∈ invokes (slide+entry f) (code f) ↔ (i,g) ∈ calls f := by
  rw [destinations,List.mem_map]
  constructor
  · rintro ⟨⟨j,k⟩,h,e⟩
    simp only [Prod.mk.injEq,Nat.add_left_cancel_iff] at e
    have a := unique e.2
    rw [← e.1,← a]
    exact h
  · exact fun h => ⟨(i,g),h,rfl⟩

theorem noExternal (slide : Nat) (f : Fn) (i dst : Nat)
    (branch : (i,dst) ∈ invokes (slide+entry f) (code f)) :
    ∃ g, (i,g) ∈ calls f ∧ dst = slide+entry g := by
  rw [destinations,List.mem_map] at branch
  obtain ⟨⟨j,g⟩,h,e⟩ := branch
  simp only [Prod.mk.injEq] at e
  exact ⟨g,by rw [← e.1];exact h,e.2.symm⟩

theorem validator (slide : Nat) :
    target (slide+DeployWords.validateEntry+4*31) DeployWords.validate[31]! =
      slide+entry .decompress ∧
    target (slide+DeployWords.validateEntry+4*54) DeployWords.validate[54]! =
      slide+entry .smallOrder := by
  simp only [Nat.add_assoc,GuardControl.shifted _ _ _ (by decide :
    DeployWords.validateEntry+4*31 ≥ 2^28),GuardControl.shifted _ _ _ (by decide :
    DeployWords.validateEntry+4*54 ≥ 2^28)]
  exact ⟨rfl,rfl⟩

/-- At an instruction boundary one local frame is active, possibly
partially allocated. A BL pushes the active depth, whereas the tail
transfer enters blackBox with no remaining ctEq reservation. -/
inductive Usage : Fn → Nat → Prop where
  | atPc (f : Fn) (i : Nat) (pos : i < (code f).length) : Usage f (depth f i).toNat
  | call {f g : Fn} {i n : Nat} (site : (i,g) ∈ calls f) (below : Usage g n) :
      Usage f ((depth f i).toNat + n)
  | tail {n : Nat} (below : Usage .blackBox n) : Usage .ctEq ((depth .ctEq 213).toNat + n)

theorem room (f : Fn) : localSize f ≤ budget f ∧ budget f ≤ 1840 := by
  cases f <;> decide

theorem bound {f : Fn} {n : Nat} (h : Usage f n) : n%16 = 0 ∧ n ≤ budget f := by
  induction h with
  | atPc f i _ =>
    have := within f i
    have le := room f
    omega
  | @call f g i n site _ ih =>
    have := edge site
    have aligned := within f i
    omega
  | tail _ ih =>
    have release := (tail 0).2
    have b : budget .blackBox ≤ budget .ctEq := by decide
    omega

theorem reserved {sp n : Nat} {f : Fn} (h : Usage f n) (space : 2176 ≤ sp) :
    n ≤ 1840 ∧ 336 ≤ sp-n ∧ sp-2176 ≤ sp-n ∧ (sp-n)%16 = sp%16 := by
  have a := bound h
  have b := room f
  omega

theorem peaks : Usage .decompress 1840 ∧ Usage .smallOrder 928 := by
  have a : Usage .times 16 := .atPc .times 1 (by decide)
  have b : Usage .pow 832 := .call (i:=262) (by decide) a
  have c : Usage .sqrtRatio 1360 := .call (i:=198) (by decide) b
  have d : Usage .step1 1664 := .call (i:=142) (by decide) c
  have e : Usage .twice 192 := .atPc .twice 1 (by decide)
  exact ⟨.call (i:=9) (by decide) d,.call (i:=23) (by decide) e⟩

/-- W1 is loaded immediately before every call of powLast. No
instruction of the loop body writes X1 or W1 before SUBS. -/
def counts : List (Fn × Nat × Nat) :=
  [(.pow,358,5),(.pow,366,10),(.pow,374,20),(.pow,382,10),(.pow,390,50),
    (.pow,398,100),(.pow,406,50),(.sqrtRatio,202,2)]

def callers (f : Fn) := (calls f).filterMap fun (i,g) => if g = .powLast then some i else none

theorem loops (f : Fn) :
    callers f = (counts.filter fun c => c.1 = f).map fun c => c.2.1 := by
  cases f <;> decide +kernel

theorem countSites :
    counts.all (fun (f,i,n) => (code f)[i-1]? == some (0x52800001+32*n) &&
      0 < n && n < 2^32) = true ∧
    ((code .powLast).drop 5 |>.take 78).all (fun w => w%32 != 1) = true ∧
    ((code .powLast).drop 83).take 2 = [0x71000421,0x54fff621] := by
  decide +kernel

def dec32 (n : Nat) := (n+2^32-1)%2^32

/-- Evaluate SUBS and B.NE to the first fall-through. Return the
executed iteration count and the continuation word. -/
def repeatBody : Nat → Nat → Option (Nat × Nat)
  | 0,_ => none
  | fuel+1,n =>
    let m := dec32 n
    if m = 0 then some (1,85)
    else (repeatBody fuel m).map fun r => (r.1+1,r.2)

theorem counted (n : Nat) (pos : 0 < n) (hi : n < 2^32) :
    repeatBody n n = some (n,85) := by
  induction n with
  | zero => omega
  | succ n ih =>
    have k : dec32 (n+1) = n := by unfold dec32;omega
    rw [repeatBody,k]
    by_cases z : n = 0
    · subst n;rfl
    · simp only [z,↓reduceIte,ih (by omega) (by omega),Option.map_some]

theorem loop {f : Fn} {i n : Nat} (site : (f,i,n) ∈ counts) :
    (code f)[i-1]? = some (0x52800001+32*n) ∧ repeatBody n n = some (n,85) := by
  have fact := List.all_eq_true.mp countSites.1 (f,i,n) site
  simp only [Bool.and_eq_true,beq_iff_eq,decide_eq_true_eq] at fact
  exact ⟨fact.1.1,counted _ fact.1.2 fact.2⟩

/-- The last data byte is in the curve constant. A bound on that
address suffices for all instruction, link, and literal windows. -/
def limit := DeployWords.dalekCurveEntry+40

theorem codeBound (f : Fn) : entry f + 4*(code f).length < limit ∧ entry f%4 = 0 := by
  cases f <;> decide +kernel

theorem instruction {slide i : Nat} (f : Fn) (valid : slide+limit ≤ 2^64)
    (aligned : slide%4096 = 0) (h : i < (code f).length) :
    slide+entry f+4*i+4 < 2^64 ∧ (slide+entry f+4*i)%4 = 0 := by
  have := codeBound f
  omega

theorem literalLimit {slide : Nat} (valid : slide+limit ≤ 2^64) (aligned : slide%4096 = 0)
    {f : Fn} {i k a : Nat} (site : (f,i,k,a) ∈ literalSites) :
    address slide (entry f) (code f) i k + (if k = 16 then 16 else 40) ≤ 2^64 := by
  rw [relocated aligned f i k a site]
  have allSites : literalSites.all (fun (_,_,s,u) => decide (u+(if s=16 then 16 else 40) ≤ limit)) =
      true := by decide
  have h : a+(if k=16 then 16 else 40) ≤ limit :=
    of_decide_eq_true (List.all_eq_true.mp allSites (f,i,k,a) site)
  omega

#print axioms sizes
#print axioms frames
#print axioms within
#print axioms destinations
#print axioms branches
#print axioms balanced
#print axioms localDepths
#print axioms tail
#print axioms references
#print axioms relocated
#print axioms closed
#print axioms noExternal
#print axioms validator
#print axioms bound
#print axioms reserved
#print axioms peaks
#print axioms instruction
#print axioms literalLimit
#print axioms loops
#print axioms loop
end Fastpq.Security.DeployDalekGraph
