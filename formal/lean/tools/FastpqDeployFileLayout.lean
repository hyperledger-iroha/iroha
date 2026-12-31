import FastpqDeployMach
import FastpqDeployDalekGraph
import FastpqWideStack

/-! Retained file ranges of the deployed validator. Instructions occupy
four little-endian bytes. The section and segment give independent
translations from virtual addresses to file offsets. -/
namespace Fastpq.Security.DeployFile
open DeployMach (image header fileSize Section)
open DeployWords DeployDalekWords
open DecoderRefinement (writeLE little)
open NoritoProof (Bytes)
open WideStack (Stack get put)
set_option maxRecDepth 32000
set_option maxHeartbeats 2200000

def routines : List (Nat × List Nat) :=
  [(sqrtRatioEntry,DeployDalekWords.sqrtRatio),
   (powEntry,DeployDalekWords.pow),
   (powLastEntry,DeployDalekWords.powLast),
   (packEntry,DeployDalekWords.pack),
   (ctEqEntry,DeployDalekWords.ctEq),
   (timesEntry,DeployDalekWords.times),
   (decompressEntry,DeployWords.decompress),
   (smallOrderEntry,DeployWords.smallOrder),
   (blackBoxEntry,DeployWords.blackBox),
   (step1Entry,DeployWords.step1),
   (twiceEntry,DeployDalekWords.twice),
   (validateEntry,DeployWords.validate),
   (strictEntry,DeployWords.strict),
   (canonicalEntry,DeployWords.canonical),
   (rootEntry,DeployWords.root),
   (fromBytesEntry,DeployWords.fromBytes),
   (pow58Entry,DeployWords.pow58),
   (squareNEntry,DeployWords.squareN),
   (toBytesEntry,DeployWords.toBytes),
   (productEntry,DeployWords.product)]

def constants : List (Nat × Bytes) :=
  [(oneEntry,DeployWords.one),
   (weightsEntry,DeployWords.weights),
   (dalekBiasEntry,DeployWords.dalekBias),
   (sqrtM1Entry,DeployDalekWords.sqrtM1),
   (dalekUnitEntry,DeployWords.dalekUnit),
   (dalekIdentityEntry,DeployWords.dalekIdentity),
   (dalekCurveEntry,DeployWords.dalekCurve),
   (negativeEntry,DeployWords.negative),
   (zeroEntry,DeployWords.zero),
   (slopeEntry,DeployWords.slope),
   (unitEntry,DeployWords.unit),
   (curveEntry,DeployWords.curve),
   (differenceEntry,DeployWords.difference),
   (coefficientEntry,DeployWords.coefficient),
   (correctionEntry,DeployWords.correction)]

theorem listed (f : DeployDalekGraph.Fn) :
    (DeployDalekGraph.entry f,DeployDalekGraph.code f) ∈ routines := by
  cases f <;> decide

def encode (ws : List Nat) := ws.flatMap (writeLE 4)

theorem width (ws : List Nat) : (encode ws).length = 4*ws.length := by
  induction ws with
  | nil => rfl
  | cons a t ih =>
    change (writeLE 4 a ++ encode t).length = _
    rw [List.length_append,ih,List.length_cons,show (writeLE 4 a).length = 4 from rfl]
    omega

theorem decode (x : Nat) (h : x < 2^32) : little (writeLE 4 x) = x := by
  simp only [writeLE,little,Nat.toUInt8,UInt8.toNat_ofNat']
  omega

def within (s : Section) (p n : Nat) := s.vm ≤ p ∧ p+n ≤ s.vm+s.size
  deriving Decidable

def pos (s : Section) (p : Nat) := s.off+(p-s.vm)

def validWord (r : Nat × List Nat) : Bool :=
  decide (within image.code r.1 (4*r.2.length) ∧ r.1%4 = 0) &&
    r.2.all (fun w => decide (w < 2^32))

theorem sizes : routines.length = 20 ∧ (routines.map (·.2.length)).sum = 3524 ∧
    constants.length = 15 ∧ (constants.map (·.2.length)).sum = 504 := by decide

theorem codeRanges : routines.all validWord = true := by decide
theorem literalRanges :
    constants.all (fun r => decide (within image.constants r.1 r.2.length)) = true := by decide

theorem codeFacts {p : Nat} {ws : List Nat} (h : (p,ws) ∈ routines) :
    within image.code p (4*ws.length) ∧ p%4 = 0 ∧ ∀ w ∈ ws, w < 2^32 := by
  obtain ⟨h₁,h₂⟩ := Bool.and_eq_true_iff.mp (List.all_eq_true.mp codeRanges _ h)
  obtain ⟨inside,al⟩ := of_decide_eq_true h₁
  exact ⟨inside,al,fun w hw => of_decide_eq_true (List.all_eq_true.mp h₂ w hw)⟩

theorem literalFacts {p : Nat} {bs : Bytes} (h : (p,bs) ∈ constants) :
    within image.constants p bs.length :=
  of_decide_eq_true (List.all_eq_true.mp literalRanges _ h)

abbrev Regions := List (Nat × Bytes)
def records : Regions :=
  (0,header) :: ((routines.map fun r => (pos image.code r.1,encode r.2)) ++
    constants.map fun r => (pos image.constants r.1,r.2))

def ordered : Nat → Regions → Bool
  | _,[] => true
  | lo,(p,b)::rest => decide (lo ≤ p ∧ p+b.length ≤ fileSize) && ordered (p+b.length) rest

theorem separated : ordered 0 records = true := by decide
#print axioms listed
#print axioms width
#print axioms decode
#print axioms sizes
#print axioms codeRanges
#print axioms literalRanges
#print axioms codeFacts
#print axioms literalFacts
#print axioms separated
end Fastpq.Security.DeployFile
