import Sumeragi.CertificateBitmap
import Sumeragi.CommitInstall

/-! Operations for the recognized normal MIR of Core::signer_keys, its iterator
closures, both index conversions and the configuration and committee lookups. -/
namespace Sumeragi.CompiledSignerKeys
open CertificateBitmap (Bytes)

inductive Slot where
  | ready (members : List Nat)
  | pendingBoundary

abbrev Window := UInt64 → Option Slot

def readyAt (window : Window) (height : UInt64) : Option (List Nat) :=
  (window height).bind fun | .ready members => some members | .pendingBoundary => none

def widthOK (n : Nat) (bs : Bytes) : Bool :=
  if bs.length != (n + 7) / 8 then false else
    match bs.getLast? with
    | none => true
    | some last => if n % 8 == 0 then true else last.toNat >>> (n % 8) == 0

def selectedBit (byte : UInt8) (i : Nat) : Bool := ((byte.toNat >>> i) &&& 1) == 1

def positions (bs : Bytes) : List Nat :=
  (List.range bs.length).flatMap fun j =>
    ((List.range 8).filter (selectedBit bs[j]!)).map fun bit =>
      min (2^32 - 1) (min (2^32 - 1) (j * 8) + bit)

def keysOf (members : List Nat) (bs : Bytes) : Option (List Nat) :=
  if widthOK members.length bs then (positions bs).mapM (fun i => members[i]?) else none

def run (window : Window) (height : UInt64) (bs : Bytes) : List Nat :=
  (((readyAt window height).bind (keysOf · bs)).map (List.map id)).getD []

end Sumeragi.CompiledSignerKeys
