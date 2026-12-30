import Iroha.Isi.Asset.FiContext

/-! Owner/direct and delegated waterfall admission. The holdings fold adds each global wallet
and each retained seller-indexed reserve using checked canonical arithmetic at each addition. -/
namespace Iroha.Isi.Asset.Fi

def BeneficialHoldings (w : World Observation) (p : Policy) : Option Nat :=
  p.accounts.foldlM (init := 0) fun total a => do
    let total ← checkedAdd total (w.ledger.amount ⟨a,p.asset,.global⟩)
    (w.fam.sellerIndex a).foldlM (init := total) fun total key => do
      let e ← w.fam.escrows.find? (·.key == key)
      if e.asset == p.asset && e.remaining != 0 then
        checkedAdd total (w.ledger.amount ⟨e.custody,p.asset,.global⟩)
      else pure total

def excess (w : World Observation) (p : Policy) : Option Nat := do
  let cap ← p.holdingLimit
  let total ← BeneficialHoldings w p
  if cap < total then checkedSub total cap else pure 0

structure Capture where
  i : Offramp
  link : Link
  policy : Policy
  fi : Eligibility
  att : Attestation
  incarnation : Nat
  authority : AccountId
  controller : Option Controller
  deriving Inhabited

def capture (a : AccountId) (i : Offramp) (ctx : Option Controller) (s : Observation) : Capture :=
  let k := (i.asset,i.wallet)
  let l := (value (s.links k)).getD default
  ⟨i,l,(value (member s.toState k)).getD default,(value (s.fi (i.asset,l.fi))).getD default,
    (value (s.att (i.asset,i.wallet,l.fi,l.ref))).getD default,(s.incarnation i.asset).getD 0,
    a,if a = i.wallet then none else ctx⟩

def activeLinkChecks (i : Offramp) (s : Observation) : Checks :=
  let k := (i.asset,i.wallet)
  let lr := s.links k
  let l := (value lr).getD default
  let fk := (i.asset,l.fi)
  let f := s.fi fk
  let ak := (i.asset,i.wallet,l.fi,l.ref)
  let att := s.att ak
  [(validRow lr (fun x => linkShape x && x.key == k),.policy),
   (lr.isSome,.policy), (l.enabled && l.rev == i.linkRev,.policy),
   (validRow f (fiValid fk),.policy), (f.isSome,.policy),
   (validRow att (attValid ak),.policy), (att.isSome,.policy),
   ((value f).any (fun v => v.enabled && v.rev == l.fiRev) &&
    (value att).any (fun v => v.enabled && v.rev == l.attRev),.policy)]

def controllerChecks (a : AccountId) (i : Offramp) (ctx : Option Controller)
    (w : World Observation) (c : Capture) : Checks :=
  if a = i.wallet then [] else
  [(ctx.isSome,.policy),
   (ctx.any (fun f => c.link.waterfall && c.link.controller == some f.address &&
     f.subject == a && w.fam.subjectForAddress f.address == f.subject &&
     (w.fam.addressSpace f.address).isSome &&
     !w.fam.handshakeDeferred && observedSubject w f.address false == some a),.policy),
   (c.policy.holdingLimit.isSome,.policy),
   ((excess w c.policy).any (i.amount ≤ ·),.policy)]

def admissionChecks (a : AccountId) (i : Offramp) (ctx : Option Controller)
    (w : World Observation) : Checks :=
  let s := w.fam
  let c := capture a i ctx s
  activeLinkChecks i s ++ memberChecks s.toState (i.asset,i.wallet) ++
  [(c.policy.rev == i.policyRev,.policy)] ++ controllerChecks a i ctx w c ++
  [((s.incarnation i.asset).isSome,.policy), (incarnationValid c.incarnation,.policy),
   -- Capture re-reads the same FI and attestation on the unchanged overlay.
   (fits (s.policyFrameSize c.policy) s.ceiling && (s.policyHash c.policy).isSome,.policy),
   (fits (s.offRampFrameSize i) s.ceiling && (s.instructionHash i).isSome,.policy),
   (s.purposeEncodes i c.link a,.policy)]

def admit (a : AccountId) (i : Offramp) (ctx : Option Controller) : Prog Observation Capture := do
  let w ← view
  checkAll (admissionChecks a i ctx w)
  pure (capture a i ctx w.fam)

theorem admit_ok (a i ctx) (w w' : World Observation) (c : Capture) :
    (admit a i ctx).run w = .ok (c,w') ↔ passed (admissionChecks a i ctx w) = true ∧
    c = capture a i ctx w.fam ∧ w' = w := by
  isi_ok [admit,checkAll_ok]

theorem admit_within (a i ctx) (c : Effects) : (admit a i ctx).Within c := by
  unfold admit
  effects [checkAll_within]

theorem admit_authority {a i ctx w w' c} (h : (admit a i ctx).run w = .ok (c,w')) :
    a = i.wallet ∨ ∃ f, ctx = some f ∧ c.link.controller = some f.address ∧
      c.link.waterfall = true ∧ f.subject = a ∧ observedSubject w f.address false = some a := by
  obtain ⟨g,rc,rw'⟩ := (admit_ok ..).mp h
  subst c
  by_cases ha : a = i.wallet
  · exact Or.inl ha
  · right
    cases ctx with
    | none => simp [passed,admissionChecks,controllerChecks,ha] at g
    | some f =>
      refine ⟨f,rfl,?_⟩
      simp [passed,admissionChecks,controllerChecks,ha] at g
      grind

theorem admit_waterfall_bound {a i ctx w w' c} (h : (admit a i ctx).run w = .ok (c,w'))
    (delegated : a ≠ i.wallet) : ∃ n, excess w c.policy = some n ∧ i.amount ≤ n := by
  obtain ⟨g,rc,_⟩ := (admit_ok ..).mp h
  subst c
  cases he : excess w (capture a i ctx w.fam).policy with
  | none => simp [passed,admissionChecks,controllerChecks,delegated,he] at g
  | some n =>
    simp [passed,admissionChecks,controllerChecks,delegated,he] at g
    exact ⟨n,rfl,by grind⟩

end Iroha.Isi.Asset.Fi
