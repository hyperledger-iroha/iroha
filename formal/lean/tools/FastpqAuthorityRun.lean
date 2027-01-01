import FastpqAuthorityOutcome

/-! Project the ordinary call using arbitrary responses at fee, witness
and parser entry. The parser's success status and compact bytes are
unrestricted. Every suitable comparison mapping is covered. -/
namespace Fastpq.Security.AuthorityNative
open GuardSave (CPU)
open WideStack (Stack)
open NoritoProof (Bytes)
open DeployService (Locations)
set_option maxRecDepth 21000
set_option maxHeartbeats 1040000

def Run (disk : Stack) (s cache f : Nat) (a : CPU) (sigp tx : UInt64) (k sig : Bytes)
    (post : CPU → UInt64 → Prop) : Prop :=
  ∃ b, Entry.run s a = some b ∧ Entry.Called s (f+560) a b ∧
    ∀ c, Prefix.Fee s f sigp tx b c →
      ∃ d, Entry.resume s c = some d ∧ Entry.Bound s c d ∧ Prefix.Called s f sigp tx a d ∧
        ∀ e wp, Witness s f sigp tx d e wp k →
          ∃ g, Bridge.Path s f e g ∧ Bridge.Called s f e g wp tx ∧
            ∀ u, Parser s f sigp tx g u →
              Parsed s f sigp tx a u k ∧ Outcome disk s cache f sigp tx k sig u post

/-- A single successful sequence, with one consistent choice at each call. -/
def Success (disk : Stack) (s cache f : Nat) (a : CPU) (sigp tx : UInt64) (k sig : Bytes)
    (post : CPU → UInt64 → Prop) : Prop :=
  ∃ d e wp g u v m w z, Prefix.Path s f sigp tx a d ∧ Prefix.Called s f sigp tx a d ∧
    Witness s f sigp tx d e wp k ∧ Bridge.Path s f e g ∧ Bridge.Called s f e g wp tx ∧
    Parser s f sigp tx g u ∧ Parsed s f sigp tx a u k ∧ Gate.Valid u ∧ Storage f u ∧
    Gate.run s u = some v ∧ Gate.Called s u v ∧ Mapping cache u m ∧
    Compare.run s cache m v = some w ∧ Compare.Returned s cache m u v w ∧
    (w.reg 0).toUInt32 = 0 ∧ Decode.resume s w = some z ∧ Decode.Returned w z ∧
    PayloadNative.Start disk s cache f z (Gate.pointer u) sigp tx k sig ∧ post z (Gate.pointer u)

theorem run {disk : Stack} {s cache f : Nat} {a : CPU} {sigp tx : UInt64} {sig k : Bytes}
    {post : CPU → UInt64 → Prop} (ok : Checked disk) (loc : Locations s cache)
    (x : Initial disk s cache f a sigp tx sig)
    (next : ∀ e kp, PayloadNative.Start disk s cache f e kp sigp tx k sig → post e kp) :
    Run disk s cache f a sigp tx k sig post := by
  obtain ⟨b,first,entry⟩ := Entry.invoked (p:=f+560) ok.entry x.image x.pc x.sp x.fits
  refine ⟨b,first,entry,?_⟩
  intro c fee
  obtain ⟨d,go,bound,arg⟩ := Prefix.proceed ok.entry x.image x.x1 x.fits x.away
    x.descApart x.sigApart entry fee
  refine ⟨d,go,bound,arg,?_⟩
  intro e wp w
  have img := (arg.keep.trans w.keep).image x.image
  obtain ⟨g,path,parse⟩ := Bridge.invoked ok.auth ok.decode img x.fits x.away (w.input x arg)
  refine ⟨g,path,parse,?_⟩
  intro u parser
  have p := parser.parsed x arg w parse
  exact ⟨p,outcome ok loc x p next⟩

#print axioms run
end Fastpq.Security.AuthorityNative
