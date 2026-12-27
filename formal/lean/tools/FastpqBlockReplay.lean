import Fastpq.Security.BlockReader

/-! Enumerate the two height vectors for the Rust block replay. -/
namespace Fastpq.Security.BlockReplay
open PaymentOrigin (Index membership)
open SourceAdmission (Hash)

def tag (v : Nat) : Hash := Vector.replicate 32 v.toUInt8

def fixture (n : UInt64) (mask : Nat) : Index :=
  ⟨if n == 0 then none else some ⟨n,([1,2,3].filter (fun i => mask.testBit (i-1))).map tag⟩,
    [(tag 1,2),(tag 2,4),(tag 3,5),(tag 4,1),(tag 5,18446744073709551614)]⟩

def row : Nat → BlockReader.Row
  | 0 => .external (tag 1)
  | 1 => .reveal (tag 2) (tag 3)
  | 2 => .other (tag 4)
  | _ => .other (tag 5)

def render (n : UInt64) (undo : Bool) (mask i j k : Nat) : String :=
  let hs := BlockReader.vectors (membership (fixture n mask) undo) ([i,j,k].map row)
  let values := [n.toNat,undo.toNat,mask,i,j,k] ++ (hs.1 ++ hs.2).map (fun h => (h.getD 0).toNat)
  String.intercalate " " (values.map toString)

end Fastpq.Security.BlockReplay

def main : IO Unit := do
  for n in ([0,1,4,18446744073709551615] : List UInt64) do
    for undo in [false,true] do
      for mask in [:8] do
        for i in [:4] do
          for j in [:4] do
            for k in [:4] do
              IO.println (Fastpq.Security.BlockReplay.render n undo mask i j k)
