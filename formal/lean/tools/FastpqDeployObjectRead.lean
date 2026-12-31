import FastpqDeployObjectSymbols
import FastpqDeployRelink
import FastpqDeployVerifyImage

/-! Recover instructions and relocation records from the Graviola member.
The reader takes no word list, symbol addresses or relocation rows as
input. The capture condition is separate from the reader. -/
namespace Fastpq.Security.DeployObject
open WideStack (Stack get)
open NoritoProof (Bytes)
open DecoderRefinement (little)
open DeployFile (Regions encode)
set_option maxRecDepth 40000
set_option maxHeartbeats 2400000

abbrev Row := Nat × Nat
abbrev Body := List Nat × List Row

def words (m : Stack) (start count : Nat) :=
  (List.range count).map fun i => little (get m (start + 4*i) 4)

theorem words_eq {m : Stack} {ws : List Nat} {p : Nat}
    (h : get m p (encode ws).length = encode ws) (width : ∀ w ∈ ws, w < 2^32) :
    words m p ws.length = ws := by
  unfold words
  apply List.ext_getElem
  · simp
  intro i _ hi
  rw [List.getElem_map,List.getElem_range,
    DeployFile.slice h _ _ (by rw [DeployFile.width];omega),
    DeployFile.extraction ws i hi,DeployFile.decode _ (width _ (List.getElem_mem hi))]

def pairs (bs : Bytes) (n : Nat) : List Row :=
  (List.range n).map fun i => (field bs (i*8),field bs (i*8+4))

def valid (size : Nat) (r : Row) :=
  r.1 % 4 = 0 ∧ r.1 + 4 ≤ size ∧ r.1 < 2^31 ∧
    (r.2 / 2^24 = 0x2d ∨ r.2 / 2^24 = 0x3d ∨ r.2 / 2^24 = 0x4c)

instance (size : Nat) (r : Row) : Decidable (valid size r) := by
  unfold valid
  infer_instance

def selectRows (first last : Nat) (rs : List Row) : List Row :=
  rs.filter fun r => decide (r.1 < last ∧ first < r.1 + 4)

/-- With aligned endpoints, every overlapping four-byte patch lies
entirely inside the selected function. The filter keeps file order. -/
theorem complete {first last size : Nat} {rs : List Row}
    (a : first % 4 = 0) (b : last % 4 = 0)
    (validRows : rs.all (fun r => decide (valid size r)) = true) (r : Row) :
    r ∈ selectRows first last rs ↔ r ∈ rs ∧ first ≤ r.1 ∧ r.1+4 ≤ last := by
  rw [selectRows,List.mem_filter,decide_eq_true_eq]
  apply and_congr_right
  intro mem
  have good := (of_decide_eq_true (List.all_eq_true.mp validRows r mem)).1
  omega

def table (m : Stack) (x : Layout) := pairs (get m x.reloc (8*x.count)) x.count

def read (n : Nat) (m : Stack) : Option Body := do
  guard (808 ≤ n)
  let x ← parse n (get m 0 808)
  let (first,last) ← range m x
  guard (references.all fun s => (lookup m x s).isSome)
  let rs := table m x
  guard (rs.all fun r => decide (valid x.code.size r))
  return (words m (x.code.off + (first - x.code.addr)) ((last-first)/4),
    selectRows first last rs)

/-- The entire 89-row __text relocation table, before filtering. -/
def rawTable : Bytes := [
  208,183,0,0,76,0,0,45,204,183,0,0,83,0,0,76,200,183,0,0,83,0,0,61,
  132,183,0,0,76,0,0,45,128,183,0,0,82,0,0,76,124,183,0,0,82,0,0,61,
  0,183,0,0,67,0,0,45,196,182,0,0,71,0,0,45,192,182,0,0,77,0,0,45,
  168,182,0,0,84,0,0,45,128,181,0,0,66,0,0,45,72,181,0,0,69,0,0,45,
  56,181,0,0,70,0,0,45,172,180,0,0,66,0,0,45,160,180,0,0,70,0,0,45,
  144,180,0,0,68,0,0,45,220,102,0,0,79,0,0,76,216,102,0,0,79,0,0,61,
  40,96,0,0,79,0,0,76,36,96,0,0,79,0,0,61,28,91,0,0,80,0,0,45,
  252,90,0,0,72,0,0,45,132,90,0,0,73,0,0,45,116,90,0,0,73,0,0,45,
  100,90,0,0,73,0,0,45,76,90,0,0,19,0,0,76,72,90,0,0,19,0,0,61,
  68,90,0,0,18,0,0,76,64,90,0,0,18,0,0,61,56,90,0,0,17,0,0,76,
  52,90,0,0,17,0,0,61,48,90,0,0,16,0,0,76,44,90,0,0,16,0,0,61,
  120,89,0,0,20,0,0,76,116,89,0,0,20,0,0,61,44,89,0,0,74,0,0,45,
  36,89,0,0,15,0,0,76,32,89,0,0,15,0,0,61,28,89,0,0,14,0,0,76,
  24,89,0,0,14,0,0,61,20,89,0,0,74,0,0,45,12,89,0,0,13,0,0,76,
  8,89,0,0,13,0,0,61,4,89,0,0,12,0,0,76,0,89,0,0,12,0,0,61,
  20,85,0,0,11,0,0,76,16,85,0,0,11,0,0,61,188,47,0,0,78,0,0,76,
  184,47,0,0,78,0,0,61,216,46,0,0,10,0,0,76,212,46,0,0,10,0,0,61,
  184,46,0,0,80,0,0,45,152,46,0,0,72,0,0,45,32,46,0,0,73,0,0,45,
  8,46,0,0,9,0,0,76,4,46,0,0,9,0,0,61,0,46,0,0,8,0,0,76,
  252,45,0,0,8,0,0,61,244,45,0,0,7,0,0,76,240,45,0,0,7,0,0,61,
  236,45,0,0,6,0,0,76,232,45,0,0,6,0,0,61,232,40,0,0,80,0,0,45,
  200,40,0,0,72,0,0,45,80,40,0,0,73,0,0,45,64,40,0,0,73,0,0,45,
  48,40,0,0,73,0,0,45,108,4,0,0,78,0,0,76,104,4,0,0,78,0,0,61,
  60,2,0,0,80,0,0,45,28,2,0,0,72,0,0,45,160,1,0,0,73,0,0,45,
  144,1,0,0,73,0,0,45,128,1,0,0,73,0,0,45,100,1,0,0,5,0,0,76,
  96,1,0,0,5,0,0,61,88,1,0,0,4,0,0,76,84,1,0,0,4,0,0,61,
  72,1,0,0,3,0,0,76,68,1,0,0,3,0,0,61,60,1,0,0,2,0,0,76,
  56,1,0,0,2,0,0,61,240,0,0,0,75,0,0,45,200,0,0,0,37,0,0,45,
  124,0,0,0,75,0,0,45,92,0,0,0,81,0,0,45,68,0,0,0,85,0,0,45,
  44,0,0,0,81,0,0,45,20,0,0,0,85,0,0,45]

def fullRows := pairs rawTable 89
def textBytes := encode DeployRelink.object
def orderBytes := ScalarLink.constantBytes.map Nat.toUInt8
def regions : Regions :=
  (0,prefixBytes) :: (23656,textBytes) :: (48936,DeployVerify.iv) ::
    (49208,orderBytes) :: (51248,rawTable) :: symbolRegions

def check (m : Stack) :=
  regions.all fun (p,b) => get m p b.length == b

theorem widths : DeployRelink.object.length = 5822 ∧
    (∀ w ∈ DeployRelink.object, w < 2^32) := by
  refine ⟨DeployRelink.extent.2.2.2.2.2.2.2.2.1,?_⟩
  have h : DeployRelink.object.all (fun w => decide (w < 2^32)) = true := by decide +kernel
  exact fun w mem => of_decide_eq_true (List.all_eq_true.mp h _ mem)

theorem extracted : rawTable.length = 8*layout.count ∧ fullRows.length = 89 ∧
    fullRows.all (fun r => decide (valid layout.code.size r)) = true ∧
    selectRows 0x5940 0xb438 fullRows = DeployRelink.records := by decide +kernel

theorem separated : DeployFile.ordered 0 regions = true ∧
    regions.all (fun r => decide (r.1+r.2.length ≤ fileSize)) = true := by
  have len : textBytes.length = 23288 := by rw [textBytes,DeployFile.width,widths.1]
  rw [DeployFile.increasing_iff]
  simp only [regions,DeployFile.ranges,List.map_cons,List.all_cons,len]
  decide +kernel

theorem realized (other : Stack) : check (DeployFile.overlay other regions) = true := by
  apply List.all_eq_true.mpr
  rintro ⟨p,b⟩ h
  exact beq_iff_eq.mpr (DeployFile.exactBytes other separated.1 h).2

structure Raw (m : Stack) : Prop where
  bounds : ∀ item ∈ regions, item.1 + item.2.length ≤ fileSize
  opened : parse fileSize (get m 0 808) = some layout
  interval : range m layout = some (0x5940,0xb438)
  names : ∀ s ∈ references, lookup m layout s = some s.value
  initial : get m 48936 64 = DeployVerify.iv
  modulus : get m 49208 32 = orderBytes
  bytes : get m 23656 23288 = textBytes
  patches : table m layout = fullRows
  selected : ∀ r, r ∈ DeployRelink.records ↔
    r ∈ table m layout ∧ 0x5940 ≤ r.1 ∧ r.1+4 ≤ 0xb438
  readback : read fileSize m = some (DeployRelink.object,DeployRelink.records)

theorem raw {m : Stack} (ok : check m = true) : Raw m := by
  have matchAll : Matches m regions := by
    rintro ⟨p,b⟩ h
    exact eq_of_beq (List.all_eq_true.mp ok _ h)
  have metadata : Matches m symbolRegions := by
    intro r hr
    apply matchAll
    simp only [regions,List.mem_cons]
    exact .inr (.inr (.inr (.inr (.inr hr))))
  have hd : get m 0 prefixBytes.length = prefixBytes :=
    matchAll (0,prefixBytes) (by simp only [regions,List.mem_cons,true_or])
  have text : get m 23656 textBytes.length = textBytes :=
    matchAll (23656,textBytes) (by simp only [regions,List.mem_cons,true_or,or_true])
  have iv := matchAll (48936,DeployVerify.iv) (by simp only [regions,List.mem_cons,true_or,or_true])
  have ord := matchAll (49208,orderBytes) (by simp only [regions,List.mem_cons,true_or,or_true])
  have rows : get m 51248 rawTable.length = rawTable :=
    matchAll (51248,rawTable) (by simp only [regions,List.mem_cons,true_or,or_true])
  have parsed : parse fileSize (get m 0 808) = some layout := by
    rw [show (808:Nat) = prefixBytes.length by decide,hd,opened]
  obtain ⟨func,syms⟩ := located metadata
  have rs : table m layout = fullRows := by
    rw [table,← extracted.1,show layout.reloc = 51248 by rfl,rows]
    rfl
  have good := extracted.2.2.1
  have chosen := extracted.2.2.2
  have cap (r) (hr : r ∈ regions) := of_decide_eq_true (List.all_eq_true.mp separated.2 r hr)
  have body := words_eq text widths.2
  rw [widths.1] at body
  refine ⟨cap,parsed,func,syms,iv,ord,?_,rs,?_,?_⟩
  · have len : textBytes.length = 23288 := by rw [textBytes,DeployFile.width,widths.1]
    exact (congrArg (get m 23656) len.symm).trans text
  · intro r
    rw [rs,← chosen]
    exact complete (by decide) (by decide) good r
  · have all : (references.all fun s => (lookup m layout s).isSome) = true :=
      List.all_eq_true.mpr (fun s mem => by rw [syms _ mem];rfl)
    have n : 808 ≤ fileSize := by decide
    simp only [read,n,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
      Option.bind_some,parsed,func,all,rs,good,chosen]
    exact congrArg (fun ws => some (ws, DeployRelink.records)) body

#print axioms words_eq
#print axioms complete
#print axioms widths
#print axioms extracted
#print axioms separated
#print axioms realized
#print axioms raw
end Fastpq.Security.DeployObject
