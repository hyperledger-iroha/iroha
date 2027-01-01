import FastpqCarriedBinding

/-! Splice the binding trace into the ordinary caller. The fee helper
must also keep the borrowed transaction and key. The compact parser
may still return arbitrary status, length and bytes. -/
namespace Fastpq.Security.CarriedNative
open GuardSave (CPU)
open WideStack (Stack)
open NoritoProof (Bytes)
open AuthorityNative (Initial)
set_option maxHeartbeats 940000
set_option maxRecDepth 21000

def After (disk : Stack) (s cache f : Nat) (a : CPU) (sigp tx wp : UInt64) (k sig : Bytes)
    (post : CPU → UInt64 → Prop) (e : CPU) : Prop :=
  ∃ g, AuthorityNative.Bridge.Path s f e g ∧ AuthorityNative.Bridge.Called s f e g wp tx ∧
    ∀ u, AuthorityNative.Parser s f sigp tx g u →
      AuthorityNative.Parsed s f sigp tx a u k ∧ AuthorityNative.Outcome disk s cache f sigp tx k sig u post

def Run (disk : Stack) (s cache f : Nat) (a : CPU) (sigp tx wp : UInt64) (k sig : Bytes)
    (post : CPU → UInt64 → Prop) : Prop :=
  ∃ b, AuthorityNative.Entry.run s a = some b ∧ AuthorityNative.Entry.Called s (f+560) a b ∧
    ∀ c, AuthorityNative.Prefix.Fee s f sigp tx b c → Stable tx wp b.mem c.mem →
      ∃ d, AuthorityNative.Entry.resume s c = some d ∧ AuthorityNative.Entry.Bound s c d ∧
        AuthorityNative.Prefix.Called s f sigp tx a d ∧ Layout f d.mem tx wp k ∧
        ∃ y, Invoke s f sigp tx wp d y ∧ Arguments s f tx wp k y ∧
          ∀ u, Answer s f sigp tx wp y u →
            Outcome s f sigp tx wp k d u (After disk s cache f a sigp tx wp k sig post)

theorem run {disk : Stack} {s cache f : Nat} {a : CPU} {sigp tx wp : UInt64} {sig k : Bytes}
    {post : CPU → UInt64 → Prop} (ok : Checked disk) (x : Initial disk s cache f a sigp tx sig)
    (l : Layout f a.mem tx wp k) (nz : ∃ v ∈ k, v ≠ 0)
    (old : AuthorityNative.Run disk s cache f a sigp tx k sig post) :
    Run disk s cache f a sigp tx wp k sig post := by
  obtain ⟨b,start,first,next⟩ := old
  refine ⟨b,start,first,?_⟩
  intro c fee stable
  obtain ⟨d,back,bound,arg,more⟩ := next c fee
  have before : Layout f b.mem tx wp k := l.beyond fun i sep => first.outside i (by omega)
  have here : Layout f d.mem tx wp k := by rw [bound.mem];exact before.moved stable
  exact ⟨d,back,bound,arg,here,binding ok x arg here nz
    (post:=After disk s cache f a sigp tx wp k sig post) (fun e w => more e wp w)⟩

#print axioms run
end Fastpq.Security.CarriedNative
