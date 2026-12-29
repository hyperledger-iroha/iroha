import FastpqGroupScan
import FastpqGroupLink
import FastpqWideLimbs

/-! Fixed-generator lookups in Graviola 0.4.5. The first lookup reads an
unsigned top digit. The loop subtracts eight from each remaining nibble.
The stack holds the selected precomputed triple starting at SP + 64.
The conditional negation of the third field uses 2^256 - 38, twice the
field modulus, so negative zero remains a valid input to the multiplication. -/
namespace Fastpq.Security.GroupLookup
open IteratorMapping (Process)
open GroupText (entry text constants)
open GroupScan (Registers Field Pair identity scan triple read)
open SignatureInput (prime Point opposite scale scaleBits basePoint affine)
open WideLimbs (sbcs)
set_option maxRecDepth 16384
set_option maxHeartbeats 1400000

def recode : List Nat := [0xf1002014,0xda942694,0xda9f23f5]
def address : List Nat := [0x900037ee,0x912601ce]
def invert : List Nat := [
  0xeb1f02bf,0x9a84000c,0x9a841004,0x9a85002d,0x9a851025,0x9a86004e,0x9a861046,
  0x9a87006f,0x9a871067,0xca150108,0xca150129,0xca15014a,0xca15016b,
  0xd28004a0,0x8a150000,0xeb000108,0xfa1f0129,0xfa1f014a,0xda1f016b]

def stores (loop : Bool) : List Nat :=
  (List.range 6).map fun i =>
    let x := if loop && i < 2 then 12+2*i else 2*i
    0xa9000000 + (8+2*i)*32768 + (x+1)*1024 + 31*32 + x

def start (loop : Bool) := if loop then 622 else 196
def site (loop : Bool) := if loop then 625 else 196

def program (loop : Bool) :=
  (if loop then recode else []) ++ address ++ GroupScan.code ++
    (if loop then invert else []) ++ stores loop

def matchesCode (ws : List Nat) (loop : Bool) : Prop :=
  (ws.drop (start loop)).take (program loop).length = program loop
  deriving Decidable

theorem sites (loop : Bool) : matchesCode text loop := by cases loop <;> rfl

theorem sizes : (program false).length = 179 ∧ (program true).length = 201 := by
  exact ⟨rfl,rfl⟩

/-- SUBS computes x−8 modulo 2^64. CNEG and CSETM both read its C flag. -/
def adjust (digit : Nat) :=
  let t := sbcs digit 8 1
  if t.2 = 0 then ((2^64-t.1)%2^64,2^64-1) else (t.1,0)

def index (loop : Bool) (d : Nat) :=
  if loop then if d < 8 then 8-d else d-8 else d

def negative (loop : Bool) (d : Nat) := loop && decide (d < 8)
def mask (neg : Bool) := if neg then 2^64-1 else 0

theorem digit (d : Nat) (limit : d < 16) :
    adjust d = (index true d,mask (negative true d)) := by
  have cases16 : ∀ i : Fin 16, adjust i.val =
      (index true i.val,mask (negative true i.val)) := by decide +kernel
  exact cases16 ⟨d,limit⟩

/-- X12..X15 receive one of the first two fields. X4..X7 receive the other.
The four EORs and the SUBS, SBCS, SBCS, SBC chain change the third field. -/
def changeSign (cf : Nat) (r : Registers) : Registers :=
  let x := r.2.2
  let a := sbcs (x.1.1 ^^^ cf) (37 &&& cf) 1
  let b := sbcs (x.1.2 ^^^ cf) 0 a.2
  let c := sbcs (x.2.1 ^^^ cf) 0 b.2
  let d := sbcs (x.2.2 ^^^ cf) 0 c.2
  (if cf = 0 then r.1 else r.2.1, if cf ≠ 0 then r.1 else r.2.1, (a.1,b.1),(c.1,d.1))

def selected (i : Nat) := if i = 0 then identity else read constants (i-1)

theorem selection (i : Nat) (bound : i < 9) : scan constants i 8 = selected i := by
  rw [GroupScan.rows,selected]
  by_cases z : i = 0
  · rw [z]; rfl
  · simp [z,show 0 < i by omega,show i ≤ 8 by omega]

def raw (loop : Bool) (ws : List Nat) (d : Nat) :=
  if loop then changeSign (adjust d).2 (scan ws (adjust d).1 8) else scan ws d 8

def fields (neg : Bool) (i : Nat) : GroupBase.Triple :=
  let t := if i = 0 then GroupBase.Triple.mk 1 1 0 else GroupBase.row (i-1)
  if neg then ⟨t.plus,t.minus,2*prime-t.product⟩ else t

def reduced (t : GroupBase.Triple) : GroupBase.Triple :=
  ⟨t.minus,t.plus,t.product%prime⟩

def exactFields (r : Registers) (t : GroupBase.Triple) : Prop :=
  (triple r).minus = t.minus ∧ (triple r).plus = t.plus ∧ (triple r).product = t.product
  deriving Decidable

theorem subtraction (neg : Bool) (i : Nat) (bound : i < 9) :
    triple (changeSign (mask neg) (selected i)) = fields neg i := by
  have all : ∀ s : Bool, ∀ j : Fin 9,
      exactFields (changeSign (mask s) (selected j.val)) (fields s j.val) := by decide +kernel
  have eq (r : Registers) (t : GroupBase.Triple) (h : exactFields r t) : triple r = t := by
    obtain ⟨a,b,c⟩ := h
    change GroupBase.Triple.mk (triple r).minus (triple r).plus (triple r).product = t
    rw [a,b,c]
  exact eq _ _ (all neg ⟨i,bound⟩)

def sign (neg : Bool) (p : Point) := if neg then opposite p else p

theorem multiple (neg : Bool) (i : Nat) (bound : i < 9) :
    GroupBase.Represents (reduced (fields neg i)) (sign neg (scale i basePoint)) := by
  have all : ∀ s : Bool, ∀ j : Fin 9, GroupBase.Represents (reduced (fields s j.val))
      (sign s (scaleBits 4 j.val basePoint (affine 0 1))) := by decide +kernel
  rw [scale,GroupBase.prefixBits 249 4 _ _ _ (show i < 2^4 by omega)]
  exact all neg ⟨i,bound⟩


def Valid (loop : Bool) (d : Nat) := d < (if loop then 16 else 9)

theorem magnitude (loop : Bool) (d : Nat) (ok : Valid loop d) : index loop d < 9 := by
  unfold index Valid at *
  cases loop <;> simp at * <;> first | assumption | split <;> omega

theorem values (loop : Bool) (d : Nat) (ok : Valid loop d) :
    triple (raw loop constants d) = fields (negative loop d) (index loop d) := by
  have bound := magnitude loop d ok
  cases loop with
  | true =>
    simp only [raw,↓reduceIte,digit d ok,selection _ bound,subtraction _ _ bound]
  | false =>
    change triple (scan constants d 8) = fields false d
    rw [selection d ok]
    by_cases z : d = 0
    · rw [z]; rfl
    · simp only [selected,fields,z,↓reduceIte,Bool.false_eq_true,GroupScan.row]

/-- Six STPs into the 96-byte buffer, viewed as 64-bit cells at byte offsets. -/
abbrev Stack := Nat → Nat

def store (s : Stack) (r : Registers) : Stack := fun i =>
  match i with
  | 64 => r.1.1.1
  | 72 => r.1.1.2
  | 80 => r.1.2.1
  | 88 => r.1.2.2
  | 96 => r.2.1.1.1
  | 104 => r.2.1.1.2
  | 112 => r.2.1.2.1
  | 120 => r.2.1.2.2
  | 128 => r.2.2.1.1
  | 136 => r.2.2.1.2
  | 144 => r.2.2.2.1
  | 152 => r.2.2.2.2
  | _ => s i

def loaded (s : Stack) : Registers :=
  (((s 64,s 72),(s 80,s 88)), ((s 96,s 104),(s 112,s 120)), ((s 128,s 136),(s 144,s 152)))

theorem stored (s : Stack) (r : Registers) : loaded (store s r) = r ∧
    ∀ i, i < 64 ∨ 160 ≤ i → store s r i = s i := by
  refine ⟨rfl,?_⟩
  intro i h
  unfold store
  split <;> first | rfl | omega

def execute (m : Process) (slide : Nat) (loop : Bool) (d : Nat) (s : Stack) : Option Stack := do
  let ws ← ContextLink.words m (slide+entry) 5546
  guard (matchesCode ws loop)
  let adrp ← ws[site loop]?
  let offset ← ws[site loop+1]?
  let addr := ScalarLink.address (slide+entry+4*site loop) adrp offset
  let data ← GroupLink.limbs m addr
  return store s (raw loop data d)

theorem references {slide : Nat} (v : ScalarLink.Valid slide) (loop : Bool) :
    text[site loop]? = some 0x900037ee ∧ text[site loop+1]? = some 0x912601ce ∧
    ScalarLink.address (slide+entry+4*site loop) 0x900037ee 0x912601ce = slide+GroupText.table := by
  obtain ⟨h0,h1,h2,h3⟩ := GroupReloc.sites
  obtain ⟨u,w,_⟩ := GroupReloc.resolved v
  cases loop
  · exact ⟨h0,h1,u⟩
  · exact ⟨h2,h3,w⟩

theorem fetch {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (loop : Bool) (d : Nat) (s : Stack) :
    execute m slide loop d s = some (store s (raw loop constants d)) := by
  obtain ⟨adrp,offset,addr⟩ := references v loop
  simp only [execute,GroupLink.group h v,bind,Option.bind_some,guard,sites loop,
    ↓reduceIte,pure,adrp,offset,addr,GroupLink.generator h]

def Checked : Prop :=
  ∀ m slide, GroupLink.Mapped m slide → ScalarLink.Valid slide →
  ∀ loop d, Valid loop d → ∀ s,
    ∃ t, execute m slide loop d s = some t ∧
      (∀ i, i < 64 ∨ 160 ≤ i → t i = s i) ∧
      triple (loaded t) = fields (negative loop d) (index loop d) ∧
      GroupBase.Represents (reduced (triple (loaded t)))
        (sign (negative loop d) (scale (index loop d) basePoint))

theorem checked : Checked := by
  intro m slide h v loop d ok s
  obtain ⟨readback,other⟩ := stored s (raw loop constants d)
  refine ⟨_,fetch h v loop d s,other,?_,?_⟩
  · rw [readback,values _ _ ok]
  · rw [readback,values _ _ ok]
    exact multiple _ _ (magnitude _ _ ok)

end Fastpq.Security.GroupLookup
