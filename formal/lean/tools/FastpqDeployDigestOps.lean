import FastpqDeployNegateService

/-! Typed operations for the optimized Graviola SHA-512 call. A row
retains the integer operands and successor labels of its MIR block.
Fixed local names, casts, storage markers and unwind kinds are part
of the external block grammar. -/
namespace Fastpq.Security.DeployDigest

inductive Op where
  | start
  | feed
  | consume
  | cleanup
  | used
  | multiple
  | fast
  | jump
  | lead
  | full
  | cut
  | trail
  | stop
  | take
  | endPtr
  | rangeFail
  | inRange
  | rest
  | bitLength
  | select
  | chunks
  | zip
  | advance
  | invalid
  | swap
  | output
  | pad
  | compress
  | two
  | one
  | nextTag
  | copyOut
  | empty
  | invoke
  | increment
  | saveCount
  deriving Repr, DecidableEq

structure Block where
  op : Op
  values : List Nat
  edges : List Nat
  deriving Repr, DecidableEq

abbrev Graph := List Block

end Fastpq.Security.DeployDigest
