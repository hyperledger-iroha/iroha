import FastpqAuthorityPrefix
import FastpqAuthorityBridge
import FastpqAuthorityBinding

/-! Ordinary admission entry with the transaction's signature slice
and the resolved comparison slot. No key-helper response, witness or
other transaction fields are specified at this boundary. -/
namespace Fastpq.Security.AuthorityNative
open GuardSave (CPU set)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)

structure Initial (disk : Stack) (s cache f : Nat) (a : CPU) (sigp tx : UInt64)
    (sig : Bytes) : Prop where
  image : DeployConsumer.Image disk a.mem (f+560-64-528-1216) s
  ready : DeployAdmission.Ready disk a.mem s cache
  pc : a.pc = s+0x105bc3b3c
  sp : a.sp = f+1056
  frame : DeployNative.Frame (f+560-64-528) s cache
    (set (set a.reg 1 sigp) 2 (f+920).toUInt64)
  fits : f+1056 < 2^64
  away : f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f-512
  x1 : a.reg 1 = tx
  sigFits : tx.toNat+456+16 ≤ 2^64
  descApart : tx.toNat+456+16 ≤ f-512 ∨ f+1056 ≤ tx.toNat+456
  sigApart : sigp.toNat+64 ≤ f-512 ∨ f+1056 ≤ sigp.toNat
  sigDesc : get a.mem (tx.toNat+456) 16 = writeLE 8 sigp.toNat ++ writeLE 8 64
  signature : get a.mem sigp.toNat 64 = sig
  slot : get a.mem (s+0x117e8c4e8) 8 = writeLE 8 (DispatchMemcmpLink.entry cache)

theorem Initial.borrow {disk m t : Stack} {s cache f : Nat} {a : CPU}
    {sigp tx : UInt64} {sig : Bytes} (x : Initial disk s cache f a sigp tx sig)
    (outside : ∀ i, i < f ∨ f+1056 ≤ i → t i = m i) :
    Prefix.Borrow s f sigp tx m t :=
  Prefix.Borrow.of_outside x.away x.descApart x.sigApart outside

#print axioms Initial.borrow
end Fastpq.Security.AuthorityNative
