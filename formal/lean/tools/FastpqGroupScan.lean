import FastpqGroupBase

/-! Both reads of the fixed-base table in the linked Graviola kernel.
X20 holds the magnitude. X14 advances 96 bytes between rows. Every row
executes six paired loads and twelve selects, including when X20 is zero. -/
namespace Fastpq.Security.GroupScan
open GroupText (text constants)
set_option maxRecDepth 16384
set_option maxHeartbeats 800000

def initial : List Nat := [
  0xd2800020,0xaa1f03e1,0xaa1f03e2,0xaa1f03e3,0xd2800024,0xaa1f03e5,
  0xaa1f03e6,0xaa1f03e7,0xaa1f03e8,0xaa1f03e9,0xaa1f03ea,0xaa1f03eb]

/-- LDP X12, X13, [X14, #16j] and the two CSELs keep the previous
registers on NE. The source and destination indices of each move agree. -/
def pairCode (j : Nat) : List Nat :=
  [0xa9400000 + 2*j*32768 + 13*1024 + 14*32 + 12,
   0x9a801000 + 12*65536 + 2*j*32 + 2*j,
   0x9a801000 + 13*65536 + (2*j+1)*32 + 2*j+1]

def rowCode (i : Nat) : List Nat :=
  [0xf100029f + (i+1)*1024] ++ (List.range 6).flatMap pairCode ++
    if i = 7 then [] else [0x910001ce + 96*1024]

def code := initial ++ (List.range 8).flatMap rowCode

theorem sites :
    (text.drop 198).take 171 = code ∧
    (text.drop 627).take 171 = code ∧ code.length = 171 := by
  exact ⟨rfl,rfl,rfl⟩

abbrev Pair := Nat × Nat
abbrev Field := Pair × Pair
abbrev Registers := Field × Field × Field

def one : Field := ((1,0),(0,0))
def zero : Field := ((0,0),(0,0))
def identity : Registers := (one,one,zero)

def pair (ws : List Nat) (i : Nat) : Pair :=
  (ws[i]?.getD 0,ws[i+1]?.getD 0)

def read (ws : List Nat) (i : Nat) : Registers :=
  let p := 12*i
  ((pair ws p, pair ws (p+2)), (pair ws (p+4), pair ws (p+6)),
    (pair ws (p+8), pair ws (p+10)))

def csel (ne : Bool) (before after : Pair) : Pair :=
  (if ne then before.1 else after.1, if ne then before.2 else after.2)

def visit (ws : List Nat) (magnitude : Nat) (r : Registers) (i : Nat) : Registers :=
  let ne := decide (magnitude ≠ i+1)
  let t := read ws i
  ((csel ne r.1.1 t.1.1,csel ne r.1.2 t.1.2),
   (csel ne r.2.1.1 t.2.1.1,csel ne r.2.1.2 t.2.1.2),
   (csel ne r.2.2.1 t.2.2.1,csel ne r.2.2.2 t.2.2.2))

theorem registerStep (ws : List Nat) (magnitude : Nat) (r : Registers) (i : Nat) :
    visit ws magnitude r i = if magnitude = i+1 then read ws i else r := by
  by_cases h : magnitude = i+1 <;> simp [visit,h,csel]

def scan (ws : List Nat) (magnitude n : Nat) :=
  (List.range n).foldl (visit ws magnitude) identity

theorem rows (ws : List Nat) (magnitude n : Nat) : scan ws magnitude n =
    if 0 < magnitude ∧ magnitude ≤ n then read ws (magnitude-1) else identity := by
  induction n with
  | zero => simp [scan]; omega
  | succ n ih =>
    rw [scan,List.range_succ,List.foldl_append,List.foldl_cons,List.foldl_nil,registerStep,
      ← scan,ih]
    by_cases h : magnitude = n+1
    · simp [h]
    · have same : magnitude ≤ n+1 ↔ magnitude ≤ n := by omega
      simp only [same,h,↓reduceIte]

def unpack (x : Field) :=
  x.1.1 + 2^64*(x.1.2 + 2^64*(x.2.1 + 2^64*x.2.2))

def triple (r : Registers) : GroupBase.Triple :=
  ⟨unpack r.1,unpack r.2.1,unpack r.2.2⟩

theorem row (i : Nat) : triple (read constants i) = GroupBase.row i := by rfl

theorem bounds (i j : Nat) (hi : i < 8) (hj : j < 6) :
    12*i+2*j+1 < constants.length ∧
    96*i+16*j+16 ≤ 768 ∧ (96*i+16*j)%16 = 0 := by
  rw [GroupBase.checked.1]
  omega

end Fastpq.Security.GroupScan
