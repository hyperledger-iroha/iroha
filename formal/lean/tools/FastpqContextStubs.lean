import FastpqScalarLink

/-! Lazy symbol pointers in the pinned Mach-O crypto test.
TODO: derive dynamic loader transitions and the actual library bodies. -/
namespace Fastpq.Security.ContextStubs
open ScalarLink (Valid)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000

def bzero : List Nat := [0xd0003af0,0xf9406e10,0xd61f0200]
def memcpy : List Nat := [0xd0003af0,0xf9412210,0xd61f0200]
def zeroHelper : List Nat := [0x18000050,0x17ffffa8,0x000002a1]
def copyHelper : List Nat := [0x18000050,0x17ffff21,0x000005af]
def common : List Nat := [0xd0003b71,0x91302231,0xa9bf47f0,0x90003af0,0xf9426e10,0xd61f0200]
def zeroRecord : List Nat := [115,216,1,17,64,95,98,122,101,114,111,0,144,0]
def copyRecord : List Nat := [115,192,4,17,64,95,109,101,109,99,112,121,0,144,0]

def dataBase := 0x1018a4000
def zeroPC := 0x101146b00
def copyPC := 0x101146d1c
def helper := 0x1011470b8

/-- SET_SEGMENT_AND_OFFSET_ULEB (segment 3), library ordinal 1,
symbol with flags zero, DO_BIND, DONE. Both offsets use two bytes.
The lazy pointer section starts at the base of segment 3. -/
def decode (record : List Nat) : Option (Nat × List Nat) := do
  let 0x73::lo::hi::0x11::0x40::tail := record | none
  guard (128 ≤ lo ∧ lo < 256 ∧ 0 < hi ∧ hi < 128)
  let name := tail.takeWhile (· != 0)
  guard (tail.drop name.length = [0,0x90,0])
  return (dataBase + (lo%128+128*hi),name)

theorem bindings :
    decode zeroRecord = some (dataBase+216,"_bzero".toList.map Char.toNat) ∧
    decode copyRecord = some (dataBase+576,"_memcpy".toList.map Char.toNat) := by
  exact ⟨rfl,rfl⟩

def stub (pc : Nat) (ws : List Nat) : Option Nat := do
  let [adrp,ldr,0xd61f0200] := ws | none
  guard (adrp%32 = 16 ∧ adrp/2^24%32 = 16 ∧ adrp/2^31 = 1 ∧ adrp/32%2^19 < 2^18)
  guard (ldr/2^22 = 0x3e5 ∧ ldr%1024 = 528)
  let page := (pc/4096+adrp/2^29%4+4*(adrp/32%2^19))*4096
  return page + (ldr/1024%4096)*8

theorem slots {slide : Nat} (v : Valid slide) :
    stub (slide+zeroPC) bzero = some (slide+dataBase+216) ∧
    stub (slide+copyPC) memcpy = some (slide+dataBase+576) := by
  have al := v.1
  change some (((slide+zeroPC)/4096+2+4*471)*4096+216) = _ ∧
    some (((slide+copyPC)/4096+2+4*471)*4096+576) = _
  unfold zeroPC copyPC dataBase
  constructor <;> congr 1 <;> omega

def literal (pc : Nat) (ws : List Nat) : Option (Nat × Nat) := do
  let [0x18000050,b,offset] := ws | none
  guard (b/2^26 = 5 ∧ b%2^26 ≥ 2^25)
  return (pc+4+4*(b%2^26)-2^28,offset)

theorem helpers (slide : Nat) :
    literal (slide+0x101147214) zeroHelper = some (slide+helper,0x2a1) ∧
    literal (slide+0x101147430) copyHelper = some (slide+helper,0x5af) := by
  constructor
  · rw [← show slide+0x101147214+4+4*(0x17ffffa8%2^26)-2^28 = slide+helper by unfold helper; omega]
    rfl
  · rw [← show slide+0x101147430+4+4*(0x17ffff21%2^26)-2^28 = slide+helper by unfold helper; omega]
    rfl

def binder (pc : Nat) (ws : List Nat) : Option (Nat × Nat) := do
  let [p,a,0xa9bf47f0,q,l,b] := ws | none
  guard (p = 0xd0003b71 ∧ a = 0x91302231)
  let addr ← stub (pc+12) [q,l,b]
  return (ScalarLink.address pc p a,addr)

theorem resolver {slide : Nat} (v : Valid slide) :
    binder (slide+helper) common = some (slide+0x1018b5c08,slide+0x1018a34d8) := by
  have al := v.1
  change some ((slide+helper)/4096*4096+1902*4096+3080,
    ((slide+helper+12)/4096+0+4*471)*4096+1240) = _
  unfold helper
  congr 2 <;> omega

/-- The first use follows the rebased helper pointer. Its LDR literal
chooses the record in LC_DYLD_INFO_ONLY. The shared entry pushes that
offset and the address of the image-private word. The final BR uses
the pointer in the dyld_stub_binder slot. Subsequent uses load the
resolved address from the same symbol slot. -/
structure Import (slide pc : Nat) (code : List Nat) (initial : Nat)
    (body : List Nat) (offset : Nat) (record : List Nat) (symbol : String) : Prop where
  destination : stub (slide+pc) code =
    (decode record).map (fun pair => slide+pair.1)
  name : (decode record).map Prod.snd = some (symbol.toList.map Char.toNat)
  first : literal (slide+initial) body = some (slide+helper,offset)
  shared : binder (slide+helper) common = some (slide+0x1018b5c08,slide+0x1018a34d8)
  inFile : offset+record.length ≤ 3176
  inMemory : slide+dataBase+576+8 ≤ 2^64 ∧ slide+0x1018b5c08+8 ≤ 2^64

def Imports (slide : Nat) :=
  Import slide zeroPC bzero 0x101147214 zeroHelper 0x2a1 zeroRecord "_bzero" ∧
  Import slide copyPC memcpy 0x101147430 copyHelper 0x5af copyRecord "_memcpy"

theorem imports {slide : Nat} (v : Valid slide) (data : slide+dataBase+0x80000 ≤ 2^64) :
    Imports slide := by
  have room : slide+dataBase+576+8 ≤ 2^64 ∧ slide+0x1018b5c08+8 ≤ 2^64 := by
    unfold dataBase at *; omega
  refine ⟨⟨?_,?_,(helpers slide).1,resolver v,by decide,room⟩,
          ⟨?_,?_,(helpers slide).2,resolver v,by decide,room⟩⟩
  · rw [(slots v).1,bindings.1,Option.map_some,Nat.add_assoc]
  · rw [bindings.1];rfl
  · rw [(slots v).2,bindings.2,Option.map_some,Nat.add_assoc]
  · rw [bindings.2];rfl

end Fastpq.Security.ContextStubs
