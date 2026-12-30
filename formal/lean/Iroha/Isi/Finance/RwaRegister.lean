import Iroha.Isi.Finance.RwaTypes

/-! Fresh issuance. Registration records positive same-domain provenance edges without debiting
the referenced parents. The generated ordinal belongs to the transaction overlay. -/
namespace Iroha.Isi.Finance.Rwa.Register

structure New where
  domain : Nat
  quantity : Quantity
  spec : NumericSpec
  reference : String
  status : Option String
  metadata : Fields
  parents : List Ref
  controls : Controls

def New.lot (n : New) (a : AccountId) : Lot :=
  ⟨n.quantity,n.spec,n.reference,n.status,n.metadata,n.parents,n.controls,a,false,0⟩

def guards (s : Tables) (n : New) : Guards :=
  n.metadata.map (fun p => (s.fits p.2,.policy)) ++
    [(s.domain n.domain,.notFound), (decide (0 < n.quantity.val),.policy),
     (n.spec.admits n.quantity,.spec)] ++ n.parents.flatMap (fun p =>
    [(decide (0 < p.quantity.val), .policy), (n.spec.admits p.quantity,.spec),
     (p.id.domain == n.domain,.policy), ((s.rows p.id).isSome,.notFound)]) ++
    generatedGuards s n.domain .register

def afterState (s : Tables) (a : AccountId) (n : New) : Tables :=
  s.next.insertFresh (s.generated n.domain .register) (n.lot a)

def exec (a : AccountId) (n : New) : Prog Tables Unit := do
  let w ← view
  checks (guards w.fam n)
  setFam (afterState w.fam a n)

theorem ok (a n) (w w' : World Tables) :
    (exec a n).run w = .ok ((),w') ↔ Passed (guards w.fam n) ∧
      w' = {w with fam := afterState w.fam a n} := by isi_ok [exec,checks_ok]

theorem effect (a n) : (exec a n).Within Effects.tables := by unfold exec; effects [checks_within]

/-- Every admitted registration has a successful instantiation for every signer. -/
theorem submit (a : AccountId) (n : New) (w : World Tables)
    (hg : Passed (guards w.fam n)) :
    (exec a n).run w = .ok ((),{w with fam := afterState w.fam a n}) :=
  (ok _ _ _ _).2 ⟨hg,rfl⟩

set_option exponentiation.threshold 1024 in
set_option maxRecDepth 8192 in
theorem register_permissionless (a : AccountId) :
    ∃ n w w', (exec a n).run w = .ok ((),w') := by
  have one : representable 1 = true := by
    unfold representable
    rw [List.any_eq_true]
    exact ⟨28,by decide,by unfold fitsAt maxScale maxMantissa; decide⟩
  let n : New := ⟨0,⟨1,one⟩,⟨none⟩,"",none,[],[],{}⟩
  let s : Tables := ⟨fun _ => none,fun _ => false,fun _ => false,fun _ => false,fun _ => true,
    none,some 1,0,fun _ _ _ => 2⟩
  let w : World Tables := ⟨⟨fun _ => none,fun _ => none,fun _ => 0,fun _ => false⟩,
    ⟨fun _ => [], fun _ => [], fun _ => none⟩, s⟩
  exact ⟨n,w,_,submit a n w (by simp [w,s,n,Passed,guards,generatedGuards,NumericSpec.admits])⟩

theorem covered (a n) {w w' : World Tables} (h : (exec a n).run w = .ok ((),w'))
    (hc : HeldCovered w.fam) : HeldCovered w'.fam := by
  obtain ⟨_,rfl⟩ := (ok _ _ _ _).1 h
  exact hc.next.insertFresh _ _ (Nat.zero_le _)

theorem issuance (a n) {w w' : World Tables} (h : (exec a n).run w = .ok ((),w')) :
    let id := w.fam.generated n.domain .register
    w.fam.rows id = none ∧ w'.fam.rows id = some (n.lot a) ∧
      ∀ k, k ≠ id → w'.fam.rows k = w.fam.rows k := by
  obtain ⟨hg,rfl⟩ := (ok _ _ _ _).1 h
  dsimp only
  have e := hg (((w.fam.rows (w.fam.generated n.domain .register)).isNone), .alreadyExists)
    (by simp [guards,generatedGuards])
  exact ⟨by simpa using e,by simp [afterState,Tables.insertFresh,Tables.write,put],
    fun k hk => by simp [afterState,Tables.insertFresh,Tables.write,put,hk,Tables.next]⟩

isi "iroha.rwa" / "Register" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for RegisterRwa {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_positive_quantity(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_quantity_matches_spec(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_metadata_value_sizes(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
    "crates/iroha_core/src/state.rs::pub fn next_generated_rwa_id(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_rwa_entry(",
    "crates/iroha_data_model/src/rwa.rs::pub fn build(self, id: RwaId, owner: AccountId)"]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [register_permissionless]
  conservation := [issuance]
  invariant := [covered]

end Iroha.Isi.Finance.Rwa.Register
