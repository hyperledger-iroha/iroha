import FastpqDeployValidatorInputs
import FastpqDeployRootSites
import FastpqDeployStrictPrepare

/-! For every valid input to the two deployed root call sites, use the
candidate and square produced by each prefix to calculate the two fields
required at word 448. The intervening operations use the field model. -/
namespace Fastpq.Security.DeployValidatorFactors
open StrictField (Fp)
open GuardSave (Bank CPU set)
open NoritoProof (Bytes)
open WideStack (Stack get)
open GuardCarry (sub add double)
open GuardConstants (zero unit curve negative difference slope)
open GuardField (once)
open DeployValidatorFrames (Layout enter)
open DeployStrictPrepare (operand Before)
open DeployValidatorReturn (finish Success)
open DeployRootSites (Site input)
open DeployStrictOperand (Roots decideRoot)
local notation "mul" => GuardProduct.run
set_option maxHeartbeats 180000
set_option maxRecDepth 16384

structure Input (sp slide : Nat) (k : Site) (x : Fp) where
  state : CPU
  pos : state.pc = DeployRootSites.pc k slide
  stk : state.sp = sp
  fp : state.reg 29 = (sp+800).toUInt64
  arg : GuardPre.read state.mem (sp+input k) = some x

abbrev Sites (sp slide : Nat) := (k : Site) → (x : Fp) → Input sp slide k x

def place (s : Stack) (r : Bank) (sp slide : Nat) : Sites sp slide := fun k x =>
  ⟨⟨sp,DeployRootSites.pc k slide,set r 29 (sp+800).toUInt64,
    GuardPre.write s (sp+input k) x⟩,rfl,rfl,rfl,GuardPre.stored ..⟩

variable {sp slide : Nat}

def probe (g : Sites sp slide) (k : Site) (x : Fp) : Option (Option Fp) :=
  (DeployRootSites.run k slide (g k x).state).bind fun t =>
    (GuardPre.read t.mem (sp-224)).bind fun c =>
      (GuardPre.read t.mem (sp-224+40)).map (decideRoot x c)

theorem result (l : Layout sp slide) (g : Sites sp slide) (k : Site) (x : Fp) :
    probe g k x = some (GuardField.probe x) := by
  let a := g k x
  obtain ⟨t,h,_,_,_,_,_,_,c,y,_⟩ := DeployRootSites.executed k a.state sp slide x a.pos a.stk
    a.fp l.low l.strict.room l.strict.code.1 a.arg
  rw [probe,h,Option.bind_some,c,Option.bind_some,y,Option.map_some]
  rfl

def factors (up wp e : Fp) : Fp × Fp :=
  let v := add up (once (double e))
  (sub (mul up wp) (mul (mul slope e) v),v)

def combine (p : Fp × Fp) := operand p.1 p.2

theorem recombine (up wp e : Fp) :
    combine (factors up wp e) = GuardPowerMember.finalInput up wp e := rfl

abbrev Out := Option (Option (Fp × Fp))

def choose (u e : Fp) (a : Option (Option Fp)) (b : Unit → Option (Option Fp)) : Out :=
  a.bind fun r => match r with
    | none => some none
    | some ru => (b ()).map fun rp =>
      rp.map fun t => factors (GuardPowerMember.liftX u e t) (double ru) e

def erase (o : Out) := o.map (Option.map combine)

theorem projected (u e : Fp) (a b : Option Fp) :
    erase (choose u e (some a) (fun _ => some b)) =
      DeployStrictOperand.via u e (some a) (fun _ => some b) := by
  cases a with
  | none => rfl
  | some ru => cases b with
    | none => rfl
    | some rp =>
      simp only [erase,choose,DeployStrictOperand.via,DeployStrictOperand.select,
        Option.bind_some,Option.map_some,recombine]

def field (g : Sites sp slide) (y : Fp) : Out :=
  let y2 := once y
  let delta := sub unit y2
  if GuardCompare.run delta zero then some none else
  if GuardCompare.run y zero then some none else
  let u := mul difference delta
  let v := mul negative (add unit (mul curve y2))
  choose u (sub unit y) (probe g .first u) (fun _ => probe g .second v)

def plan (g : Sites sp slide) (key : Bytes) : Out :=
  if width : key.length = 32 then
    if GuardCanonical.run key then field g (GuardRead.run key width) else some none
  else some none

theorem fields (l : Layout sp slide) (g : Sites sp slide) (f : Roots) (y : Fp) :
    erase (field g y) = DeployStrictOperand.field slide f y := by
  simp only [field,DeployStrictOperand.field,DeployStrictOperand.roots,result l,
    DeployStrictOperand.result slide f l.strict.code.1]
  split
  · rfl
  · split
    · rfl
    · exact projected ..

theorem agrees (l : Layout sp slide) (g : Sites sp slide) (f : Roots) (key : Bytes) :
    erase (plan g key) = DeployStrictOperand.prepare slide f key := by
  unfold plan DeployStrictOperand.prepare
  split
  · split
    · exact fields l g f _
    · rfl
  · rfl

theorem pair {o : Out} {x : Fp} (h : erase o = some (some x)) :
    ∃ p, o = some (some p) ∧ combine p = x := by
  obtain ⟨a,rfl,eq⟩ := Option.map_eq_some_iff.mp h
  obtain ⟨p,rfl,e⟩ := Option.map_eq_some_iff.mp eq
  exact ⟨p,rfl,e⟩

def run (slide : Nat) (s : CPU) := (DeployStrictPrepare.run slide s).bind (finish slide)

def Segment (key : Bytes) (s : Stack) (r : Bank) (g : Sites sp slide) :=
  ∃ a p, enter s sp slide r = some a ∧ get a.mem (a.reg 0).toNat 32 = key ∧
    plan g key = some (some p) ∧ (∃ t, Before a t sp slide p.1 p.2) ∧
    ∀ t, Before a t sp slide p.1 p.2 →
      ∃ u, run slide t = some u ∧ Success s sp r u ∧ get u.mem (r 0).toNat 32 = key

theorem segment {key : Bytes} {s : Stack} {r : Bank} {f : Roots}
    (l : Layout sp slide) (g : Sites sp slide)
    (h : DeployValidatorKey.Calls key s sp slide r f) : Segment key s r g := by
  obtain ⟨a,x,entered,_,_,_,bytes,got,_,all⟩ := h
  obtain ⟨p,planEq,px⟩ := pair ((agrees l g f key).trans got)
  refine ⟨a,p,entered,bytes,planEq,DeployStrictPrepare.possible ..,?_⟩
  intro t start
  obtain ⟨v,exec,cut⟩ := DeployStrictPrepare.executed a t sp slide _ _ l start
  have need : DeployValidatorFrames.Cut a v sp slide x := px ▸ cut
  obtain ⟨u,ret,out,kept⟩ := all v need
  exact ⟨u,by rw [run,exec,Option.bind_some,ret],out,kept⟩

open AuthenticatedExecution (Evidence)

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    (∀ m b, SignatureRoute.verify m b e.key (SignatureRoute.message d) e.signature = true) ∧
    ∀ s sp slide r, Layout sp slide → DeployPackSites.Mapped slide s →
      DeployValidatorKey.Loaded e.key s sp r → ∀ g : Sites sp slide, Segment e.key s r g

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Verified raw d := by
  obtain ⟨e,w,p,s,k,a,ok,calls⟩ := DeployValidatorKey.verified h
  exact ⟨e,w,p,s,k,a,ok,fun m sp slide r l lit loaded g =>
    segment l g (calls m sp slide r (DeployValidatorInputs.roots m r l) l lit loaded)⟩

#print axioms result
#print axioms projected
#print axioms fields
#print axioms agrees
#print axioms pair
#print axioms segment
#print axioms verified
end Fastpq.Security.DeployValidatorFactors
