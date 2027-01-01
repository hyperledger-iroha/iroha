import FastpqAuthorityAdmission

/-! Data needed at direct dispatch in addition to the signature descriptor.
Specify the bytes at the borrowed transaction, without prescribing the
output descriptor or any scratch memory. -/
namespace Fastpq.Security.CarriedNative
open WideStack (Stack get)
open NoritoProof (Bytes)
open DeployFlow.Digest (load)
open GuardSave (CPU)
set_option maxHeartbeats 900000
set_option maxRecDepth 18000

structure Layout (f : Nat) (m : Stack) (tx wp : UInt64) (k : Bytes) : Prop where
  apart : tx.toNat+472 ≤ f ∨ f+1056 ≤ tx.toNat
  fit : wp.toNat+32 ≤ 2^64
  outside : wp.toNat+32 ≤ f ∨ f+1056 ≤ wp.toNat
  account : get m (tx.toNat+308) 50 = PaymentDigest.identity k
  bundle : load m (tx.toNat+392) = 0xffffffffffffffff
  tag : m (tx.toNat+416) = 0
  alg : m (tx.toNat+417) = 0
  ptr : load m (tx.toNat+432) = wp
  len : load m (tx.toNat+440) = 32
  bytes : get m wp.toNat 32 = k

structure Stable (tx wp : UInt64) (m n : Stack) : Prop where
  record : ∀ i, tx.toNat ≤ i → i < tx.toNat+472 → n i = m i
  key : ∀ i, wp.toNat ≤ i → i < wp.toNat+32 → n i = m i

variable {f : Nat} {m n : Stack} {tx wp : UInt64} {k : Bytes}

theorem Layout.moved (x : Layout f m tx wp k) (r : Stable tx wp m n) : Layout f n tx wp k := by
  have word (i : Nat) (hi : i+8 ≤ 472) : load n (tx.toNat+i) = load m (tx.toNat+i) := by
    unfold load
    rw [PayloadNative.read (m:=m) (t:=n) (p:=tx.toNat+i) (n:=8)
      (fun j lo top => r.record j (by omega) (by omega))]
  exact ⟨x.apart,x.fit,x.outside,
    (PayloadNative.read fun j lo top => r.record j (by omega) (by omega)).trans x.account,
    (word 392 (by decide)).trans x.bundle,(r.record _ (by omega) (by omega)).trans x.tag,
    (r.record _ (by omega) (by omega)).trans x.alg,(word 432 (by decide)).trans x.ptr,
    (word 440 (by decide)).trans x.len,(PayloadNative.read r.key).trans x.bytes⟩

theorem Layout.beyond (x : Layout f m tx wp k)
    (r : ∀ i, i < f ∨ f+1056 ≤ i → n i = m i) : Layout f n tx wp k := by
  have := x.apart
  have := x.outside
  exact x.moved ⟨fun i lo hi => r i (by omega),fun i lo hi => r i (by omega)⟩

open DeployFlow.Normal in
structure Candidate (f : Nat) (a : CPU) (wp : UInt64) (k : Bytes) : Prop where
  layout : Layout f a.mem (Step.tx a.mem (a.reg 1).toNat) wp k
  record : Step.Clear a.sp (Step.tx a.mem (a.reg 1).toNat).toNat 472
  key : Step.Clear a.sp wp.toNat 32

#print axioms Layout.moved
#print axioms Layout.beyond
end Fastpq.Security.CarriedNative
