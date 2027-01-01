import FastpqManifestCodec

/-! Emit the same 264 frames as FastpqManifestOracle.rs. Exercise the
production bounds and ordered scan on the generated sparse inventory.
Trees of 0 to 65 leaves reach two full groups of 32 and a rest. -/
namespace Fastpq.Security.ManifestReplay
open SourceAdmission (Hash Source Entry Leaf)
open ManifestCodec
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)

def hash := HashWriter.new PaymentDigest.payment
def block : Source := ⟨hash [7],0xa101020300000405⟩

def makeEntry (i : Nat) : Entry :=
  ⟨hash (writeLE 4 i),if i % 3 = 0 then .protocolPurpose else .executionCall,
    if i % 4 < 2 then none else some ((2^32-1-i).toUInt32,hash [81]),
    (2^64-1-i).toUInt64⟩

def makeLeaf (n : Nat) (e : Entry) : Leaf :=
  ⟨block,n.toUInt32,(2*n).toUInt32,(n+1).toUInt32,e,Vector.replicate 32 n.toUInt8,
    19000000,Vector.replicate 32 65,Vector.replicate 32 32⟩

def line (name : String) (i : Nat) (bs : Bytes) :=
  IO.println s!"{name}\t{i}\t{PaymentDigest.hex bs}"

def run : IO Unit := do
  let mut es := []
  let mut ls := []
  for n in List.range 66 do
    let some bs := SourceManifest.build codec block es ls
      | throw (IO.userError s!"refused tree of size {n}")
    line "complete" n bs
    let a := makeEntry (2*n)
    let b := makeEntry (2*n+1)
    let l := makeLeaf n a
    line "entry" (2*n) (entry a)
    line "leaf" n (leaf l)
    line "entry" (2*n+1) (entry b)
    es := es ++ [a,b]
    ls := ls ++ [l]

#eval run
end Fastpq.Security.ManifestReplay
