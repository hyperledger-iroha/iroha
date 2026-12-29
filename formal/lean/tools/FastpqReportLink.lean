import Fastpq.Security.ReportPayment

/-! Link the two work-tuple helpers from the original object text and
Mach-O relocation records. Resolve the imported symbol with the same
object and bundle tables as the entry wrappers. Read all 90 words back
through the byte decoder used by the instruction proof. -/

namespace Fastpq.Security.ReportLink
open Link Link.TextLink
open Link.RelocationBytes (obj exe Records record field resolve)
set_option maxRecDepth 16384
set_option maxHeartbeats 6400000

inductive Tuple where
  | pair | triple
  deriving Repr

def base : Tuple → Nat
  | .pair => 3773984
  | .triple => 3774320

def start : Tuple → Nat
  | .pair => 3802820
  | .triple => 3803156

def objectWords : Tuple → List Nat
  | .pair => [0xd10483ff,0xa9106ffc,0xa9117bfd,0x910443fd,0xf90013e8,0xf90017e0,0x79400008,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000048,0x14000012,0xf94017e1,0x9100c3e0,0xf90007e0,0x52800d08,0xaa0803e2,0xf9000fe2,0x94000000,0xf94007e1,0xf9400fe2,0xd101e3a0,0xf9000be0,0x94000000,0xf94013e0,0xf9400be1,0xf9400fe2,0x94000000,0x1400000a,0xf94013e9,0xf94017e8,0xf940050a,0xf9400908,0xf900052a,0xf9000928,0x529fffe8,0x79000128,0x14000001,0xa9517bfd,0xa9506ffc,0x910483ff,0xd65f03c0]
  | .triple => [0xd10503ff,0xa9126ffc,0xa9137bfd,0x9104c3fd,0xf90013e8,0xf90017e0,0x79400008,0x53003d08,0x529fffe9,0x6b090108,0x9a9f07e8,0x37000048,0x14000012,0xf94017e1,0x910143e0,0xf90007e0,0x52800d08,0xaa0803e2,0xf9000fe2,0x94000000,0xf94007e1,0xf9400fe2,0xd101e3a0,0xf9000be0,0x94000000,0xf94013e0,0xf9400be1,0xf9400fe2,0x94000000,0x1400000e,0xf94013e9,0xf94017e8,0x3cc08100,0x3d800fe0,0xf9400d08,0xf90023e8,0x3dc00fe0,0x3c808120,0xf94023e8,0xf9000d28,0x529fffe8,0x79000128,0x14000001,0xa9537bfd,0xa9526ffc,0x910503ff,0xd65f03c0]

def relocations : Records :=
  [(5759064,[132,8,58,0,169,117,0,45]),
   (5759072,[116,8,58,0,169,117,0,45]),
   (5759080,[96,8,58,0,169,117,0,45]),
   (5759112,[52,7,58,0,169,117,0,45]),
   (5759120,[36,7,58,0,169,117,0,45]),
   (5759128,[16,7,58,0,169,117,0,45])]

def source (t : Tuple) := (objectWords t).flatMap LoadedImage.little

def table : Option Sites :=
  relocations.mapM fun row => do
    let index := (row.1 - obj.rel) / 8
    guard (index < obj.nrel ∧ row.1 = obj.rel + 8*index)
    let bs ← record relocations row.1 8
    let pos := field bs 0
    let flags := field bs 4
    guard (pos < 2^31 ∧ pos % 4 = 0 ∧ pos + 4 ≤ obj.textSize ∧ flags / 2^24 = 0x2d)
    let (none,dest) ← resolve obj exe (flags % 2^24) | none
    return (pos,dest)

def sites (t : Tuple) := table.map (sparse (start t) (source t).length)
def copies : Sites := [(112,3924864),(96,3924864),(76,3924864)]

theorem resolved (t : Tuple) : sites t = some copies := by cases t <;> rfl

theorem valid_input (t : Tuple) : valid (base t) (source t) copies = true := by
  cases t <;> rfl

def load (t : Tuple) := (sites t).bind (link (base t) (source t))

theorem relocated (t : Tuple) : load t = some (ReportTry.bytes (base t)) := by
  rw [load,resolved,Option.bind_some,(link_ok (valid_input t)).1,source,output_words]
  cases t <;> rfl

theorem fetched (t : Tuple) : (load t).bind ReportTry.read = some (ReportTry.body (base t)) := by
  rw [relocated,Option.bind_some,ReportTry.fetched]

theorem patch_target (t : Tuple) (shift : Int) (off : Nat) (mem : (off,3924864) ∈ copies) :
    let word := Link.encode (base t + off) 3924864
    readWord (source t) off = some 0x94000000 ∧
      (load t).bind (fun bs => readWord bs off) = some word ∧
      landing (((base t + off : Nat) : Int) + shift) word = 3924864 + shift := by
  have h := patch_correct (valid_input t) mem shift
  rw [load,resolved,Option.bind_some,(link_ok (valid_input t)).1,Option.bind_some]
  exact ⟨h.1,h.2.1,h.2.2.2.2.2.2.2⟩

theorem call (r : Native.Abi.Relation) (t : Tuple) :
    ReportCode.called r (match t with | .pair => 895 | .triple => 960) = some (base t) := by
  cases r <;> cases t <;> rfl

theorem loaded_actions (t : Tuple) :
    ((load t).bind ReportTry.read).bind ReportTry.actions =
      ReportTry.actions (ReportTry.body (base t)) := by
  rw [fetched,Option.bind_some]

end Fastpq.Security.ReportLink
