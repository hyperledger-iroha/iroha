import Iroha.Isi.Account.CodeDeploySubject

/-! An expired raw target is cleared, while only a live compare-and-set target is deactivated.
Both operations run their own authority checks. Trigger permission removal is visible to the
subsequent activation and final alias grant check. -/
namespace Iroha.Isi.Account.Deploy

def setAlias (who : AccountId) (addr : Nat) (name : Option ContractAlias.Name) (expiry : Option Nat) :
    Prog State Unit := (ContractAlias.exec who addr name expiry).lift aliasLens

def SetsAlias (who : AccountId) (addr : Nat) (name : Option ContractAlias.Name) (expiry : Option Nat) :
    World State → World State → Prop :=
  Along aliasLens fun w t => ContractAlias.Guards w who addr name expiry ∧
    t = {w with fam := ContractAlias.afterState w.fam addr name expiry}

theorem setAlias_ok (who addr name expiry w t) :
    (setAlias who addr name expiry).run w = .ok ((),t) ↔ SetsAlias who addr name expiry w t :=
  lift_iff _ _ _ (ContractAlias.ok_iff who addr name expiry) w t

def clearRaw (who : AccountId) : Option Nat → Prog State Unit
  | none => pure ()
  | some old => setAlias who old none none

def Cleared (who : AccountId) (raw : Option Nat) (w t : World State) : Prop :=
  match raw with
  | none => t = w
  | some old => SetsAlias who old none none w t

theorem clear_ok (who raw w t) : (clearRaw who raw).run w = .ok ((),t) ↔ Cleared who raw w t := by
  cases raw <;> simp only [clearRaw,Cleared,pure_ok_iff,setAlias_ok,true_and]

def stopPrevious (who : AccountId) : Option Nat → Prog State Unit
  | none => pure ()
  | some old => do
    let w ← view
    let b ← expect (w.fam.activation.core.binding.bindings old) .policy
    (Instance.Deactivate.exec who old b.lifecycle.revision).lift instanceLens

def Stopped (who : AccountId) (old : Option Nat) (w t : World State) : Prop :=
  match old with
  | none => t = w
  | some addr => ∃ b, w.fam.activation.core.binding.bindings addr = some b ∧
    Along instanceLens (fun x y => ∃ row, x.fam.binding.bindings addr = some row ∧
      (Instance.Deactivate.guards who addr b.lifecycle.revision row x).all Prod.fst ∧
      y = Instance.Deactivate.after addr row x) w t

theorem stop_ok (who old w t) : (stopPrevious who old).run w = .ok ((),t) ↔ Stopped who old w t := by
  cases old with
  | none => simp [stopPrevious,Stopped,eq_comm]
  | some addr =>
    have hd (rev : Nat) := lift_iff instanceLens _ _ (Instance.Deactivate.ok_iff who addr rev)
    isi_ok [stopPrevious,Stopped,hd]

def launch (e : Environment) (who : AccountId) (i : Input) : Prog State Unit :=
  (Activation.authorized e.callbacks who i.addr i.hash false false).lift activationLens

def Launched (e : Environment) (who : AccountId) (i : Input) :=
  Along activationLens (Activation.Admitted e.callbacks who i.addr i.hash false false)

theorem launch_ok (e who i w t) : (launch e who i).run w = .ok ((),t) ↔ Launched e who i w t :=
  lift_iff _ _ _ (Activation.authorized_ok e.callbacks who i.addr i.hash false false) w t

def rotate (e : Environment) (who : AccountId) (i : Input) (p : Prepared) : Prog State Unit := do
  clearRaw who p.raw
  stopPrevious who i.previous
  launch e who i
  setAlias who i.addr (some i.name) i.expiry

def Rotated (e : Environment) (who : AccountId) (i : Input) (p : Prepared) (w t : World State) : Prop :=
  ∃ clear stop active, Cleared who p.raw w clear ∧ Stopped who i.previous clear stop ∧
    Launched e who i stop active ∧ SetsAlias who i.addr (some i.name) i.expiry active t

theorem rotate_ok (e who i p w t) : (rotate e who i p).run w = .ok ((),t) ↔ Rotated e who i p w t := by
  have hc (a raw) (u : Unit) (x y : World State) :
      (clearRaw a raw).run x = .ok (u,y) ↔ Cleared a raw x y := clear_ok ..
  have hs (a old) (u : Unit) (x y : World State) :
      (stopPrevious a old).run x = .ok (u,y) ↔ Stopped a old x y := stop_ok ..
  have hl (env a v) (u : Unit) (x y : World State) :
      (launch env a v).run x = .ok (u,y) ↔ Launched env a v x y := launch_ok ..
  isi_ok [rotate,Rotated,hc,hs,hl,setAlias_ok]

theorem setAlias_within (who addr name expiry) : (setAlias who addr name expiry).Within bounds :=
  fits ((ContractAlias.within who addr name expiry).lift aliasLens) rfl rfl rfl

theorem clear_within (who raw) : (clearRaw who raw).Within bounds := by
  cases raw <;> unfold clearRaw <;> effects [setAlias_within]

theorem stop_within (who old) : (stopPrevious who old).Within bounds := by
  cases old with
  | none => unfold stopPrevious; effects
  | some addr =>
    have hd (rev : Nat) := fits ((Instance.Deactivate.within who addr rev).lift instanceLens) rfl rfl rfl
    unfold stopPrevious
    effects [hd]

theorem launch_within (e who i) : (launch e who i).Within bounds :=
  fits ((Activation.authorized_within e.callbacks who i.addr i.hash false false).lift activationLens) rfl rfl rfl

theorem rotate_within (e who i p) : (rotate e who i p).Within bounds := by
  unfold rotate
  effects [clear_within,stop_within,launch_within,setAlias_within]

end Iroha.Isi.Account.Deploy
