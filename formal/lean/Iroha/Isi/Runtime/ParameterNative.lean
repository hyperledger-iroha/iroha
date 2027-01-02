import Iroha.Isi.Runtime.Parameters

/-! SetParameter for the five native parameter families. -/

namespace Iroha.Isi.Runtime.Parameters

/-! ## Sumeragi -/

def withSumeragi (s : State) (k : SumeragiKey) (v : Nat) : State := { s with sumeragi := s.sumeragi.set v k }

def nativeContinuity (e : Env) (s : State) (k : SumeragiKey) (v : Nat) : Bool :=
  (protectedService e s).all fun q =>
    match k with
    | .drift => q.covered && v == s.sumeragi.drift
    | .dueLag => q.covered && v == s.sumeragi.dueLag
    | .maxBlockBytes => q.covered && v == s.sumeragi.maxBlockBytes
    | _ => true

def sumeragiGuards (e : Env) (dflt : Clock) (k : SumeragiKey) (v : Nat) (s : State) : Guards :=
  let c := s.sumeragi
  (if k = .drift then
    [((committedClock e dflt s).any (fun x => clockOk x c.drift c.cadence), .policy),
     ((committedClock e dflt s).any (fun x => clockOk x v c.cadence), .policy)] else []) ++
  (if k = .epochLength then
    [(s.height == 1 || (committedNpos e s).any (·.all (fun n => n.epochLength == v)), .policy),
     (!s.sccp || sccpEpoch v c.cadence, .policy)] else []) ++
  [(k != .drift || decide (v ≤ driftBound), .policy), (s.height == 1 || k != .demotion, .closed),
   (s.height == 1 || clockPolicy (c.set v k).dueLag (c.set v k).drift (c.set v k).cadence, .policy),
   (s.height == 1 || chainOk (c.set v k), .policy), (nativeContinuity e s k v, .policy),
   (e.admits (withSumeragi s k v), .policy)]

def setSumeragi (e : Env) (dflt : Clock) (a : AccountId) (k : SumeragiKey) (v : Nat) : Prog State Unit :=
  update (fun w => admission canSet a w ++ sumeragiGuards e dflt k v w.fam) (fun w => withSumeragi w.fam k v)

def Admitted (p : Perm) (a : AccountId) (w : World State) : Prop :=
  initialGenesis w.fam = true ∨ w.authz.holds a p = true

theorem admission_ok {p : Perm} {a : AccountId} {w : World State} :
    (∀ g ∈ admission p a w, g.1 = true) ↔ Admitted p a w := by
  simp [admission, Admitted]

theorem setSumeragi_ok (e dflt a k v) (w w' : World State) :
    (setSumeragi e dflt a k v).run w = .ok ((), w') ↔
      Admitted canSet a w ∧ (∀ g ∈ sumeragiGuards e dflt k v w.fam, g.1 = true) ∧
      w' = { w with fam := withSumeragi w.fam k v } := by
  rw [setSumeragi, update_ok]
  simp only [List.forall_mem_append, admission_ok, and_assoc]

theorem setSumeragi_within (e dflt a k v) : (setSumeragi e dflt a k v).Within Effects.tables := update_within _ _
theorem setSumeragi_authority {e dflt a k v} {w w' : World State}
    (h : (setSumeragi e dflt a k v).run w = .ok ((), w')) : Admitted canSet a w := ((setSumeragi_ok ..).1 h).1

/-- After genesis every accepted change leaves a coherent clock policy and chain parameters, never
touches the demotion window, and keeps the epoch length of an installed NPoS policy. -/
theorem setSumeragi_sound {e dflt a k v} {w w' : World State} (hg : w.fam.height ≠ 1)
    (h : (setSumeragi e dflt a k v).run w = .ok ((), w')) :
    clockPolicy w'.fam.sumeragi.dueLag w'.fam.sumeragi.drift w'.fam.sumeragi.cadence = true ∧
      chainOk w'.fam.sumeragi = true ∧ w'.fam.sumeragi.demotion = w.fam.sumeragi.demotion ∧
      w'.fam.sumeragi.cadence = w.fam.sumeragi.cadence ∧
      (k = .epochLength → ∃ n, committedNpos e w.fam = some n ∧ ∀ x, n = some x → x.epochLength = v) := by
  obtain ⟨_, g, rfl⟩ := (setSumeragi_ok ..).1 h
  simp only [sumeragiGuards, List.forall_mem_append, List.forall_mem_cons, List.not_mem_nil,
    false_implies, implies_true, and_true] at g
  obtain ⟨⟨_, g2⟩, _, g3, g4, g5, _⟩ := g
  have hf : (w.fam.height == 1) = false := by simpa using hg
  simp only [hf, Bool.false_or, bne_iff_ne, ne_eq] at g3 g4 g5
  refine ⟨g4, g5, ?_, ?_, ?_⟩
  · cases k <;> first | rfl | exact absurd rfl g3
  · cases k <;> rfl
  · intro e1
    subst e1
    have := g2 (w.fam.height == 1 || (committedNpos e w.fam).any (·.all (fun n => n.epochLength == v)), .policy) (by simp)
    simp only [hf, Bool.false_or, Option.any_eq_true, Option.all_eq_true, beq_iff_eq] at this
    exact this

/-- Every native change preserves the timing and block limits of a qualified SCCP service. -/
theorem setSumeragi_service {e dflt a k v q} {w w' : World State}
    (active : protectedService e w.fam = some q)
    (h : (setSumeragi e dflt a k v).run w = .ok ((), w')) :
    w'.fam.sumeragi.drift = w.fam.sumeragi.drift ∧ w'.fam.sumeragi.dueLag = w.fam.sumeragi.dueLag ∧
      w'.fam.sumeragi.maxBlockBytes = w.fam.sumeragi.maxBlockBytes ∧
      w'.fam.sumeragi.cadence = w.fam.sumeragi.cadence := by
  obtain ⟨_, g, rfl⟩ := (setSumeragi_ok ..).1 h
  have keep := g (nativeContinuity e w.fam k v, .policy) (by simp [sumeragiGuards])
  cases k <;> simp [nativeContinuity, active, withSumeragi, Sumeragi.set] at keep ⊢ <;> exact keep.2

/-- Without a qualified service, an accepted `MaxBlockBytes` can exceed the signed epoch
layout's largest payload, invalidating every height configuration using it. -/
theorem setSumeragi_layout_counterexample : ∃ (e : Env) (dflt : Clock) (w w' : World State),
    (setSumeragi e dflt ⟨1⟩ .maxBlockBytes 16777216).run w = .ok ((), w') ∧
      w.fam.sumeragi.maxBlockBytes ≤ w.fam.layoutMax ∧ w'.fam.layoutMax < w'.fam.sumeragi.maxBlockBytes ∧
      w.fam.height = 10 := by
  let e : Env := ⟨fun _ => true, fun _ => true, fun _ _ => true, fun _ _ => true, fun _ => none, fun _ => none,
    fun _ => none, fun _ => none, fun _ => none, fun _ => none, fun _ => none, fun _ => none, fun _ => none,
    fun _ _ => true, fun _ _ => true, fun _ _ _ _ => true,
    fun _ p => p, ⟨0, fun _ => none, fun _ => none, 0⟩, fun _ => none⟩
  let s : State := {
    height := 10, noHistory := false, authenticatedGlobalInput := false, sumeragi := ⟨0, 4000, 1000, 1, 1, 1048576, 100, 10, 1000⟩,
    block := ⟨1, 1, ⟨0, 1, 1⟩, 0⟩, transaction := fun _ => 1, contract := fun _ => 1, executor := fun _ => 1,
    custom := fun _ => none, sccp := false, layoutMax := 8388608, pipelineTriggers := 0, timeTriggers := 0,
    locksFit := fun _ => true, uploads := [], feeScope := none, childFounded := false, genesisChild := none,
    lifecycleInstalled := false, recognized := [], candidate := none, callback := false,
    beneficial := fun _ _ => true, poolReserve := fun _ => some false }
  let w : World State := ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩,
    ⟨fun _ => [canSet], fun _ => [], fun _ => none⟩, s⟩
  refine ⟨e, ⟨43, 4000⟩, w, _, (setSumeragi_ok ..).2 ⟨Or.inr (by decide), by decide, rfl⟩, by decide, by decide, rfl⟩

/-! ## Block -/

def withBlock (s : State) : BlockParam → State
  | .maxTransactions v => { s with block := { s.block with maxTransactions := v } }
  | .maxTime v => { s with block := { s.block with maxTime := v } }
  | .output o => { s with block := { s.block with output := o } }
  | .fastpq v => { s with block := { s.block with fastpq := v } }

/-- `validate_execution_output_parameter`. -/
def blockGuards (e : Env) (p : BlockParam) (s : State) : Guards :=
  (match p with
   | .fastpq v => [(s.height == 1, .closed), (e.fastpqOk v s.block.output.policy, .policy), (s.locksFit v, .policy)]
   | .output o => [(s.height == 1, .closed), (e.outputOk o.policy, .policy), (e.fastpqOk s.block.fastpq o.policy, .policy),
       (e.outputTime o.policy s.block.maxTime, .policy),
       (decide (s.pipelineTriggers ≤ o.maxPipeline) && decide (s.timeTriggers ≤ o.maxTime), .policy)]
   | .maxTime v => [(e.outputOk s.block.output.policy, .policy), (e.outputTime s.block.output.policy v, .policy)]
   | .maxTransactions _ => []) ++ [(e.admits (withBlock s p), .policy)]

def setBlock (e : Env) (a : AccountId) (p : BlockParam) : Prog State Unit :=
  update (fun w => admission canSet a w ++ blockGuards e p w.fam) (fun w => withBlock w.fam p)

theorem setBlock_ok (e a p) (w w' : World State) : (setBlock e a p).run w = .ok ((), w') ↔
    Admitted canSet a w ∧ (∀ g ∈ blockGuards e p w.fam, g.1 = true) ∧ w' = { w with fam := withBlock w.fam p } := by
  rw [setBlock, update_ok]
  simp only [List.forall_mem_append, admission_ok, and_assoc]
theorem setBlock_within (e a p) : (setBlock e a p).Within Effects.tables := update_within _ _
theorem setBlock_authority {e a p} {w w' : World State} (h : (setBlock e a p).run w = .ok ((), w')) :
    Admitted canSet a w := ((setBlock_ok ..).1 h).1

/-- The execution-output policy and the FASTPQ source capacity are fixed after genesis. -/
theorem setBlock_fixed {e a p} {w w' : World State} (hg : w.fam.height ≠ 1)
    (h : (setBlock e a p).run w = .ok ((), w')) :
    w'.fam.block.output = w.fam.block.output ∧ w'.fam.block.fastpq = w.fam.block.fastpq := by
  obtain ⟨_, g, rfl⟩ := (setBlock_ok ..).1 h
  cases p with
  | maxTransactions => exact ⟨rfl, rfl⟩
  | maxTime => exact ⟨rfl, rfl⟩
  | output o => have := g (w.fam.height == 1, .closed) (by simp [blockGuards]); exact absurd (by simpa using this) hg
  | fastpq v => have := g (w.fam.height == 1, .closed) (by simp [blockGuards]); exact absurd (by simpa using this) hg

/-! ## Transaction, smart contract and executor limits -/

def withTransaction (s : State) (k : TxKey) (v : Nat) : State := { s with transaction := put s.transaction k v }
def withContract (s : State) (k : ContractKey) (v : Nat) : State := { s with contract := put s.contract k v }
def withExecutor (s : State) (k : ContractKey) (v : Nat) : State := { s with executor := put s.executor k v }

def setTransaction (e : Env) (a : AccountId) (k : TxKey) (v : Nat) : Prog State Unit :=
  update (fun w => admission canSet a w ++ [(e.admits (withTransaction w.fam k v), .policy)])
    (fun w => withTransaction w.fam k v)
/-- `validate_ivm_heap_parameter`. -/
def heapGuard (k : ContractKey) (v : Nat) : Bool := k != .memory || decide (v ≤ heapMax)
def setContract (e : Env) (a : AccountId) (k : ContractKey) (v : Nat) : Prog State Unit :=
  update (fun w => admission canSet a w ++ [(heapGuard k v, .policy), (e.admits (withContract w.fam k v), .policy)])
    (fun w => withContract w.fam k v)
def setExecutor (e : Env) (a : AccountId) (k : ContractKey) (v : Nat) : Prog State Unit :=
  update (fun w => admission canSet a w ++ [(heapGuard k v, .policy), (e.admits (withExecutor w.fam k v), .policy)])
    (fun w => withExecutor w.fam k v)

theorem setTransaction_ok (e a k v) (w w' : World State) : (setTransaction e a k v).run w = .ok ((), w') ↔
    Admitted canSet a w ∧ e.admits (withTransaction w.fam k v) = true ∧
      w' = { w with fam := withTransaction w.fam k v } := by
  rw [setTransaction, update_ok]
  simp only [List.forall_mem_append, admission_ok, List.forall_mem_cons, List.not_mem_nil, false_implies,
    implies_true, and_true, and_assoc]
theorem setContract_ok (e a k v) (w w' : World State) : (setContract e a k v).run w = .ok ((), w') ↔
    Admitted canSet a w ∧ heapGuard k v = true ∧ e.admits (withContract w.fam k v) = true ∧
      w' = { w with fam := withContract w.fam k v } := by
  rw [setContract, update_ok]
  simp only [List.forall_mem_append, admission_ok, List.forall_mem_cons, List.not_mem_nil, false_implies,
    implies_true, and_true, and_assoc]
theorem setExecutor_ok (e a k v) (w w' : World State) : (setExecutor e a k v).run w = .ok ((), w') ↔
    Admitted canSet a w ∧ heapGuard k v = true ∧ e.admits (withExecutor w.fam k v) = true ∧
      w' = { w with fam := withExecutor w.fam k v } := by
  rw [setExecutor, update_ok]
  simp only [List.forall_mem_append, admission_ok, List.forall_mem_cons, List.not_mem_nil, false_implies,
    implies_true, and_true, and_assoc]
theorem setTransaction_within (e a k v) : (setTransaction e a k v).Within Effects.tables := update_within _ _
theorem setContract_within (e a k v) : (setContract e a k v).Within Effects.tables := update_within _ _
theorem setExecutor_within (e a k v) : (setExecutor e a k v).Within Effects.tables := update_within _ _
theorem setTransaction_authority {e a k v} {w w' : World State} (h : (setTransaction e a k v).run w = .ok ((), w')) :
    Admitted canSet a w := ((setTransaction_ok ..).1 h).1
theorem setContract_authority {e a k v} {w w' : World State} (h : (setContract e a k v).run w = .ok ((), w')) :
    Admitted canSet a w := ((setContract_ok ..).1 h).1
theorem setExecutor_authority {e a k v} {w w' : World State} (h : (setExecutor e a k v).run w = .ok ((), w')) :
    Admitted canSet a w := ((setExecutor_ok ..).1 h).1

theorem setContract_heap {e a k v} {w w' : World State} (b : w.fam.contract .memory ≤ heapMax)
    (h : (setContract e a k v).run w = .ok ((), w')) : w'.fam.contract .memory ≤ heapMax := by
  obtain ⟨_, g, _, rfl⟩ := (setContract_ok ..).1 h
  by_cases e1 : k = .memory
  · subst e1; simpa [withContract, heapGuard] using g
  · have : ContractKey.memory ≠ k := fun q => e1 q.symm
    simpa [withContract, put_ne this] using b
theorem setExecutor_heap {e a k v} {w w' : World State} (b : w.fam.executor .memory ≤ heapMax)
    (h : (setExecutor e a k v).run w = .ok ((), w')) : w'.fam.executor .memory ≤ heapMax := by
  obtain ⟨_, g, _, rfl⟩ := (setExecutor_ok ..).1 h
  by_cases e1 : k = .memory
  · subst e1; simpa [withExecutor, heapGuard] using g
  · have : ContractKey.memory ≠ k := fun q => e1 q.symm
    simpa [withExecutor, put_ne this] using b
/-- Transaction limits leave every consensus parameter alone. -/
theorem setTransaction_frame {e a k v} {w w' : World State} (h : (setTransaction e a k v).run w = .ok ((), w')) :
    w'.fam.sumeragi = w.fam.sumeragi ∧ w'.fam.block = w.fam.block ∧ w'.fam.custom = w.fam.custom := by
  obtain ⟨_, _, rfl⟩ := (setTransaction_ok ..).1 h; exact ⟨rfl, rfl, rfl⟩

end Iroha.Isi.Runtime.Parameters
