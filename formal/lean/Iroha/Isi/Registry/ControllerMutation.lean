import Iroha.Isi.Registry.MultisigPersistence

/-! Common admission and candidate selection for the three direct controller mutations.
When a candidate changes the controller, the next work is the native multi-table rekey.
The exact grant checked here belongs to the target's old identity. -/
namespace Iroha.Isi.Registry.ControllerMutation
open Metadata
open MultisigIdentity (AccountSpec Row)

structure State where
  authority : Controller.AuthorityState
  names : MultisigIdentity.Names

def authLens : Lens State Controller.AuthorityState where
  get := State.authority
  put s a := {s with authority := a}
  get_put _ _ := rfl
  put_put _ _ _ := rfl
  put_get _ := rfl

def native (c : MultisigIdentity.Codecs) (w : World State) (target : AccountId) :=
  (MultisigIdentity.lookup c w.fam.names target).getD default

def editSpec (e : ControllerPolicy.Edit) (s : AccountSpec) : AccountSpec :=
  let n := ControllerPolicy.next e ⟨s.members,s.quorum.toNat,s.ttl⟩
  {s with members := n.members, quorum := UInt16.ofNat n.quorum}

def select (c : MultisigIdentity.Codecs) (e : ControllerPolicy.Edit) (w : World State) (target : AccountId) : Row :=
  let r := native c w target
  {r with spec := editSpec e r.spec}

/-- Under Rust's tagged controller constructors a single-key signatory cannot itself have a
valid native multisig record. Absent accounts are treated as leaves by is_multisig. For a
present row, run its actual checks, including errors from decoding or policy/metadata mismatch. -/
def graphChecks (c : MultisigIdentity.Codecs) (s : MultisigIdentity.Names) (l : Ledger)
    (candidate : AccountSpec) : Guards :=
  candidate.members.reverse.flatMap (fun (a,_) =>
    if l.account a && (s.rows (c.stateKey a)).isSome then MultisigIdentity.read c s l a else [])

def checksFor (c : MultisigIdentity.Codecs) (e : ControllerPolicy.Edit) (target : AccountId)
    (w : World State) : Guards :=
  let s := native c w target
  let old : ControllerPolicy.Spec := ⟨s.spec.members,s.spec.quorum.toNat,s.spec.ttl⟩
  let candidate := (select c e w target).spec
  let rd := MultisigIdentity.read c w.fam.names w.ledger target
  [(w.ledger.account target,.notFound)] ++ rd ++ rd ++ rd ++ ControllerPolicy.guards e old ++
    [(candidate.members.all (fun (a,_) => (c.single a).isSome),.policy)] ++
    graphChecks c w.fam.names w.ledger candidate

def prepare (c : MultisigIdentity.Codecs) (e : ControllerPolicy.Edit) (a target : AccountId) :
    Prog State Row := do
  (Controller.check a target).lift authLens
  let w ← view
  checks (checksFor c e target w)
  return select c e w target

def projected (w : World State) : World Controller.AuthorityState := ⟨w.ledger,w.authz,w.fam.authority⟩

theorem auth_ok (a target : AccountId) (w w' : World State) {u : Unit} :
    ((Controller.check a target).lift authLens).run w = .ok (u,w') ↔
      Controller.Authorized (projected w) a target ∧ w' = w := by
  rw [Prog.run_lift]
  cases he : (Controller.check a target).run (projected w) with
  | error err =>
    have hn : ¬ Controller.Authorized (projected w) a target := fun h =>
      by have h' := (Controller.check_ok a target (projected w) (projected w) (u := ())).2 ⟨h,rfl⟩; simp [he] at h'
    change (Controller.check a target).run ⟨w.ledger,w.authz,authLens.get w.fam⟩ = _ at he
    simp [he,hn]
  | ok v =>
    obtain ⟨x,r⟩ := v
    obtain ⟨ha,rfl⟩ := (Controller.check_ok ..).1 he
    cases x; cases u
    change (Controller.check a target).run ⟨w.ledger,w.authz,authLens.get w.fam⟩ = _ at he
    simp only [he,ha,true_and,Except.ok.injEq,Prod.mk.injEq,true_and]; exact eq_comm

theorem prepare_ok (c e a target) (w w' : World State) (r : Row) :
    (prepare c e a target).run w = .ok (r,w') ↔
      Controller.Authorized (projected w) a target ∧ (∀ g ∈ checksFor c e target w, g.1 = true) ∧
      r = select c e w target ∧ w' = w := by
  isi_ok [prepare, auth_ok, checks_ok] <;> grind

theorem within (c e a target) : (prepare c e a target).Within Effects.none := by
  unfold prepare
  effects [Prog.Within.lift,Controller.check_within,checks_within]

theorem different_registered_authority {c e a target w w' r}
    (h : (prepare c e a target).run w = .ok (r,w')) (ng : Controller.genesis w.fam.authority = false)
    (aa : w.ledger.account a = true) (at_ : w.ledger.account target = true) (ne : a ≠ target) :
    w.authz.holds a (Controller.token target) = true :=
  Controller.distinct_live_requires_token
    ((Controller.check_ok a target (projected w) (projected w)).2 ⟨((prepare_ok ..).1 h).1,rfl⟩) ng aa at_ ne

/-- Formal disjointness of single and multisig canonical encodings is sufficient to reduce
the recursive graph check to the single-key roots inspected above. -/
theorem validated_row_cannot_be_single {c s l a} (ok : ∀ g ∈ MultisigIdentity.read c s l a, g.1 = true)
    (tag : ∀ q m, c.single (c.deriveAccount q m) = none) : c.single a = none := by
  obtain ⟨r,_,_,he⟩ := MultisigIdentity.read_binds_controller ok
  rw [← he]; apply tag

end Iroha.Isi.Registry.ControllerMutation
