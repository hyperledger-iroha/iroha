import Iroha.Isi.Custody.EscrowTypes
import Iroha.Isi.Asset.NumericState

/-! Typed transcript identities. Only the canonical Norito frames, block-header hash
and cryptographic hash are parameters; the tagged byte preimages and fallback order
match the movement owner. -/
namespace Iroha.Isi.Custody.EscrowNumeric
open Iroha.Isi.Asset

abbrev Bytes := List UInt8
abbrev EncodedLeg := AssetKey × AssetKey × Nat

structure Codec where
  encFunding : Escrow.Id → AssetKey → AssetKey → Nat → Option Bytes
  encRetained : Escrow.Id → AssetKey → AssetKey → Nat → Nat → Escrow.Status → Option Bytes
  encAuthority : AccountId → Option Bytes
  encLegs : List EncodedLeg → Option Bytes
  hash : Bytes → Nat
  headerHash : Nat
  currentEntrypoint : Option Nat

structure Identity where
  codec : Codec
  binding : Bytes

def littleEndian (count n : Nat) : Bytes :=
  (List.range count).map (fun i => ((n / 256^i) % 256).toUInt8)

def digestBytes (n : Nat) : Bytes := (littleEndian 32 n).reverse

def slotIdentity (c : Codec) (fragments : Nat) : Nat :=
  let max64 := 2^64-1
  c.hash ("iroha:direct-execution:v1".toUTF8.data.toList ++ [0] ++ digestBytes c.headerHash ++
    littleEndian 8 (min fragments max64) ++ littleEndian 8 (c.currentEntrypoint.getD max64))

def frame (bs : Bytes) : Bytes := littleEndian 8 (min bs.length (2^64-1)) ++ bs

def callIdentity (i : Identity) (tag : String) (a : AccountId) (legs : List EncodedLeg) (w : Numeric.W) :
    Except Err Nat := do
  check (!i.binding.isEmpty)
  if let some h := w.fam.callHash then return h
  let auth ← lookup (i.codec.encAuthority a) .malformed
  let data ← lookup (i.codec.encLegs legs) .malformed
  let direct := slotIdentity i.codec w.fam.transcript.fragments
  return i.codec.hash ("iroha:numeric-movement-context:v1".toUTF8.data.toList ++ [0] ++
    digestBytes direct ++ [tag.toUTF8.data.toList,i.binding,auth,data].flatMap frame)

theorem transaction_identity {i : Identity} {w : Numeric.W} {h a tag legs}
    (binding : i.binding.isEmpty = false) (hc : w.fam.callHash = some h) :
    callIdentity i tag a legs w = .ok h := by
  simp [callIdentity,binding,hc,check,Bind.bind,Except.bind,pure,Except.pure]

end Iroha.Isi.Custody.EscrowNumeric
