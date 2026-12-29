import FastpqBundleCall

/-! The enumerator, its slice step and Vec<u8> dereference.
The provider is linked separately from the development bundle.
The two page relocations refer to the overflow panic location. -/
namespace Fastpq.Security.IteratorImage
open Link
set_option maxHeartbeats 1600000
set_option maxRecDepth 16384

def sliceName := "__RNvXs2J_NtNtCs3bJEMBXHbwl_4core5slice4iterINtB6_4IterINtNtCs8Hh7wWMBHrQ_5alloc3vec3VechEENtNtNtNtBa_4iter6traits8iterator8Iterator4nextCs2jGxQmq4UoL_12aho_corasick"
def nextName := "__RNvXs_NtNtNtCs3bJEMBXHbwl_4core4iter8adapters9enumerateINtB4_9EnumerateINtNtNtBa_5slice4iter4IterINtNtCs8Hh7wWMBHrQ_5alloc3vec3VechEEENtNtNtB8_6traits8iterator8Iterator4nextCs2jGxQmq4UoL_12aho_corasick"
def derefName := "__RNvXs8_NtCs8Hh7wWMBHrQ_5alloc3vecINtB5_3VechENtNtNtCs3bJEMBXHbwl_4core3ops5deref5Deref5derefCs1BUIRUbcsnM_10num_bigint"
def panicName := "__RNvNtNtCs3bJEMBXHbwl_4core9panicking11panic_const24panic_const_add_overflow"

def sliceObject : List Nat := [0xd10083ff,0xf90003e0,0xf9400008,0xf90007e8,0xf9400408,0xf9000be8,0x14000001,0xf94007e8,0xf9400be9,0xeb090108,0x540000e0,0x14000001,0xf94003e9,0xf94007e8,0x91006108,0xf9000128,0x14000003,0xf9000fff,0x14000007,0xf94007e8,0xf9000fe8,0x14000001,0xf9400fe0,0x910083ff,0xd65f03c0,0x17fffffd]
def sliceText : List Nat := [0xd10083ff,0xf90003e0,0xf9400008,0xf90007e8,0xf9400408,0xf9000be8,0x14000001,0xf94007e8,0xf9400be9,0xeb090108,0x540000e0,0x14000001,0xf94003e9,0xf94007e8,0x91006108,0xf9000128,0x14000003,0xf9000fff,0x14000007,0xf94007e8,0xf9000fe8,0x14000001,0xf9400fe0,0x910083ff,0xd65f03c0,0x17fffffd]
def nextObject : List Nat := [0xd10143ff,0xa9047bfd,0x910103fd,0xf9000fe0,0x94000000,0xf81f83a0,0xf85f83a8,0xf1000108,0x9a9f07e8,0x37000048,0x1400000e,0xf9400fe8,0xf85f83a9,0xf81f03a9,0xf85f03a9,0xf90003e9,0xf9400909,0xf90007e9,0xf9400909,0x91000528,0xf9000be8,0xeb090108,0x54000223,0x14000008,0xf90017ff,0x14000001,0xf94013e0,0xf94017e1,0xa9447bfd,0x910143ff,0xd65f03c0,0xf94003e8,0xf94007e9,0xf9400bea,0xf9400feb,0xf900096a,0xf90013e9,0xf90017e8,0x17fffff4,0x90000000,0x91000000,0x94000000]
def nextText : List Nat := [0xd10143ff,0xa9047bfd,0x910103fd,0xf9000fe0,0x97ffffe2,0xf81f83a0,0xf85f83a8,0xf1000108,0x9a9f07e8,0x37000048,0x1400000e,0xf9400fe8,0xf85f83a9,0xf81f03a9,0xf85f03a9,0xf90003e9,0xf9400909,0xf90007e9,0xf9400909,0x91000528,0xf9000be8,0xeb090108,0x54000223,0x14000008,0xf90017ff,0x14000001,0xf94013e0,0xf94017e1,0xa9447bfd,0x910143ff,0xd65f03c0,0xf94003e8,0xf94007e9,0xf9400bea,0xf9400feb,0xf900096a,0xf90013e9,0xf90017e8,0x17fffff4,0x90000020,0x91000000,0x94000005]
def derefObject : List Nat := [0xaa0003e8,0xf9400500,0xf9400901,0xd65f03c0]
def derefText : List Nat := [0xaa0003e8,0xf9400500,0xf9400901,0xd65f03c0]

def patched (base site flags w : Nat) : Option Nat := do
  let i := flags % 2^24
  match flags / 2^24 with
  | 0x2d =>
    guard (w = 0x94000000)
    let dest ← [(43,1456),(36,1744)].lookup i
    return encode (base+site) dest
  | 0x3d =>
    guard (i = 1 ∧ w = 0x90000000 ∧ (base+site)/4096 ≤ 4)
    let delta := 4 - (base+site)/4096
    return w + (delta%4)*2^29 + (delta/4)*32
  | 0x4c =>
    guard (i = 1 ∧ w = 0x91000000)
    return w + (16384%4096)*1024
  | _ => none

def records : List (Nat × Nat) :=
  [(1692,0x2d000024),(1688,0x4c000001),(1684,0x3d000001),(1544,0x2d00002b)]

def linkNext :=
  nextObject.zipIdx.mapM fun (w,i) =>
    match records.lookup (1528+4*i) with
    | none => some w
    | some f => patched 1560 (4*i) f w

theorem relocated :
    linkNext = some nextText ∧ sliceObject = sliceText ∧ derefObject = derefText := by
  exact ⟨rfl,rfl,rfl⟩

def code := sliceText ++ nextText ++ derefText

theorem total : code.length = 72 ∧
    code.take 26 = sliceText ∧ (code.drop 26).take 42 = nextText ∧
    code.drop 68 = derefText := by exact ⟨rfl,rfl,rfl,rfl⟩

theorem targets (slide : Int) :
    landing (1576+slide) (code[30]!) = 1456+slide ∧
    landing (1724+slide) (code[67]!) = 1744+slide := by
  change landing (1576+slide) 0x97ffffe2 = 1456+slide ∧
    landing (1724+slide) 0x94000005 = 1744+slide
  simp [landing]
  <;> omega

def fetch (offset pc : Nat) : Option Nat := do
  guard (offset+1456 ≤ pc ∧ pc < offset+1744 ∧ pc%4 = 0)
  code[(pc-(offset+1456))/4]?

theorem read (offset i : Nat) (aligned : offset%4096 = 0) (hi : i < 72) :
    fetch offset (offset+1456+4*i) = code[i]? := by
  have range : offset+1456 ≤ offset+1456+4*i ∧ offset+1456+4*i < offset+1744 ∧
      (offset+1456+4*i)%4 = 0 := by omega
  unfold fetch
  simp only [guard,range,and_self,↓reduceIte,bind,pure,Option.bind_some]
  rw [show (offset+1456+4*i-(offset+1456))/4 = i by omega]

end Fastpq.Security.IteratorImage
