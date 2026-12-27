import Fastpq.Security.NoritoScopeTrace

/-! Decode the maximum linked q77 layout emitted by the Rust DTOs.
Use executable natural-number limbs in place of noncomputable algebraic
field elements. The frame, prefixes, vector and field readers, digest,
index, and omitted-fiber tag are those used by the proof. -/

open Fastpq.Security Fastpq.Security.NoritoProof

private abbrev Fp := Nat × Nat × Nat × Nat
private def p := 18446744069414584321
private def limb := (Codec.number 8).restrict (fun x => x < p)
private def fp := limb.pair (limb.pair (limb.pair limb))
private def count (n : Nat) : Codec Nat where
  put _ := []
  read bs := some (n,bs)
  valid x := x == n
  inverse x h r := by rw [beq_iff_eq.mp h]; rfl

private def rawRow := Codec.sequence (count 301) limb
private def rawFiber := Codec.sequence fiberCount fp

private def wire :=
  let columns := (fp.array 301 (0,0,0,0)).field
  let halves := (fp.array 2 (0,0,0,0)).field
  let answers := columns.pair (columns.pair halves)
  let opened := index.field.pair rawRow.field
  let paired := index.field.pair (fp.field.pair (fp.field.pair fp.field))
  let grouped := index.field.pair rawFiber.field
  let fri := grouped.vector.field.pair digest.vector.field
  let roots := digest.field.pair (digest.field.pair digest.vector.field)
  let openings := opened.vector.field.pair paired.vector.field
  let siblings := digest.vector.field.pair digest.vector.field
  let last := fri.vector.field.pair (fp.array 128 (0,0,0,0)).field
  roots.pair (answers.field.pair (openings.pair (siblings.pair last)))

private def fixtureDigest (k : Nat) := DecoderRefinement.little
  ((List.range 32).map fun j => (k+3*j).toUInt8)
private def value (k : Nat) : Fp := (k,0,p-1,17)

private def maximal : List Nat :=
  let odd := fun i : Nat => ((List.range 7).countP (fun k => i.testBit k)) % 2 == 1
  let all := List.range 128
  let chosen := ((all.filter odd) ++ (all.filter (fun i => !(odd i)))).take 77
  (chosen.map (fun i => (i + 128*i + 16384*i + 2097152*i) % 8388608)).mergeSort

private def expected : Bytes :=
  let qs := maximal
  let roots := (fixtureDigest 0,fixtureDigest 1,(List.range' 2 6).map fixtureDigest)
  let answers := (fun i : Fin 301 => value i.val,fun i : Fin 301 => value (1000+i.val),
    fun i : Fin 2 => value (2000+i.val))
  let opened := qs.map (fun i => (i,List.range' i 301))
  let paired := qs.map (fun i => (i,value i,value (i+1),value (i+2)))
  let siblings := ((List.range' 11 1283).map fixtureDigest,(List.range' 12 1283).map fixtureDigest)
  let specs : List (Nat × Nat × Nat × Nat) :=
    [(524288,16,975,20),(32768,16,667,21),(4096,8,436,22),(512,8,205,23),(128,4,51,24)]
  let rounds := specs.map fun (size,arity,width,seed) =>
    let groups := (qs.map (· % size)).mergeSort
    (groups.map (fun i => (i,(List.range' (i+1) (arity-1)).map value)),
      (List.range' seed width).map fixtureDigest)
  wire.put (roots,answers,(opened,paired),siblings,rounds,fun i => value (9000+i.val))

private def usage : NoritoScope.Usage := ⟨1283,500044,6182,1360572,6⟩

example : NoritoScope.total (NoritoScope.maximumTrace NoritoScope.native64) = usage :=
  NoritoScope.maximum_usage

open NoritoScope in
example : (summarize native64.span
    (fixed 77 (fieldWidth 4 + fieldWidth 2408) native64.row 4)).bytes = 373296 := by
  rw [uniform_usage]
  decide +kernel

def main (args : List String) : IO Unit := do
  let [path,counts] := args | throw (IO.userError "expected a proof and Rust usage record")
  unless (← IO.FS.readFile counts) == s!"{usage.bytes} {usage.elements}" do
    throw (IO.userError "Rust allocation charge or element count differs from the proved trace")
  let raw := (← IO.FS.readBinFile path).data.toList
  unless raw.length == 500084 do throw (IO.userError "expected a maximum frame")
  let body := raw.drop 40
  unless raw.take 40 == header body do throw (IO.userError "header, schema or CRC differs")
  unless body == expected do throw (IO.userError "compact fixture bytes differ")
  let some d := wire.finish body | throw (IO.userError "Lean rejected the compact fields")
  unless wire.valid d && wire.put d == body do throw (IO.userError "invalid canonical re-encoding")
  unless (wire.finish (31 :: body.drop 1)).isNone do throw (IO.userError "short root")
  unless lengthReader 3 [128,128,128,1] == none do throw (IO.userError "oversized prefix")
  unless fp.finish (DecoderRefinement.writeLE 8 p ++ List.replicate 24 0) == none do
    throw (IO.userError "noncanonical limb")
  unless rawFiber.finish [4,0] == none do throw (IO.userError "short fiber")
  IO.println s!"Matched {usage.bytes} charged bytes, {usage.elements} elements and depth {usage.depth}."
  IO.println "Matched 500084 Rust bytes, 40-byte header, CRC64, ten fields, re-encoding and three malformed cases."
