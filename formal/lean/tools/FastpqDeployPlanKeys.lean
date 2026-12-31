import FastpqPlanPayment

/-! Recover both physical keys from the registered transfer and the
signed accounts. Rust stores data space IDs as u64. The ISI world uses
Nat, so the width premise below concerns routing inputs only. The
admission hook can create the receiver, burn a fee, or transfer it.
All three paths preserve those routing inputs. -/

-- Rust: crates/iroha_model_base/src/topology.rs::pub struct DataSpaceId(u64);
-- Rust: crates/iroha_core/src/state.rs::pub fn resolve_asset_id_for_scope_hint(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn unique_account_dataspace_hint(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn transfer_source_dataspace_hint(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn transfer_destination_dataspace_hint(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn transfer_destination_dataspace_for_source(
namespace Fastpq.Security.DeployPlanKeys
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric
open TransferBridge (asset fits)
open PlanPayment (materialize generated subject original recipient request context input)
set_option maxHeartbeats 1100000
set_option maxRecDepth 16384

private theorem bind_ok {r : Except Err α} {f : α → Except Err β} {x : β} :
    (r >>= f) = .ok x ↔ ∃ y, r = .ok y ∧ f y = .ok x := by
  cases r <;> simp [Bind.bind,Except.bind]

private def Preserves (p : Prog Numeric.State α) :=
  ∀ ⦃w : W⦄ ⦃x v⦄, p.run w = .ok (x,v) → v.fam.routing = w.fam.routing

private theorem seq {p : Prog Numeric.State α} {f : α → Prog Numeric.State β}
    (hp : Preserves p) (hf : ∀ a, Preserves (f a)) : Preserves (p >>= f) := by
  intro w x v ok
  obtain ⟨a,m,first,last⟩ := bind_ok_iff.mp ok
  exact (hf a last).trans (hp first)

private theorem trivialStep (a : α) : Preserves (pure a) := by
  intro w x v ok
  rw [(pure_ok_iff.mp ok).2]

private theorem reading (f : W → Except Err α) : Preserves (Numeric.read f) := by
  intro w x v ok
  rw [(read_ok.mp ok).2]

private theorem viewing : Preserves (view : Prog Numeric.State W) := by
  intro w x v ok
  rw [(view_ok_iff.mp ok).2]

private theorem settling (k) : Preserves (settle k) := by
  intro w x v ok
  rw [settle,Prog.run_lift] at ok
  split at ok
  · contradiction
  · cases ok
    rfl

private theorem observing (k) : Preserves (observe k) := by
  intro w x v ok
  cases x
  obtain ⟨s,h,rfl⟩ := mutate_ok.mp ok
  repeat' first | rfl | rw [bind_ok] at h | obtain ⟨_,_,h⟩ := h | split at h | cases h; rfl

private theorem control (k r) : Preserves (updateControl k r) := by
  unfold updateControl
  refine seq viewing fun _ => seq (settling _) fun _ => ?_
  intro w x v ok
  cases x
  obtain ⟨s,h,rfl⟩ := mutate_ok.mp ok
  obtain ⟨_,_,eq⟩ := bind_ok.mp h
  cases eq
  rfl

private theorem persist (p) : Preserves (persistPlan p) := by
  unfold persistPlan
  have retail (r) : Preserves (putRetail r) := by
    intro w x v ok
    cases x
    obtain ⟨s,h,rfl⟩ := mutate_ok.mp ok
    obtain ⟨_,_,eq⟩ := bind_ok.mp h
    cases eq
    rfl
  cases p.controlAfter <;> cases p.retail <;>
    first | exact trivialStep _ | exact retail _ | exact control _ _
          | exact seq (trivialStep _) fun _ => trivialStep _
          | exact seq (trivialStep _) fun _ => retail _
          | exact seq (control _ _) fun _ => trivialStep _
          | exact seq (control _ _) fun _ => retail _

private theorem writing (p) : Preserves (principal p) := by
  have movement (s t q) : Preserves (move s t q) := by
    intro w x v ok
    obtain ⟨_,_,rfl⟩ := move_ok_iff.mp ok
    rfl
  have readingResult {α : Type} (r : Except Err α) : Preserves (readResult r) := by
    intro w x v ok
    rw [(readResult_ok.mp ok).2]
  have guard (b e) : Preserves (require b e) := by
    intro w x v ok
    rw [(require_ok_iff.mp ok).2]
  have indices (l rows) : Preserves (modifyFam (applyIndices l p rows)) := by
    intro w x v ok
    rw [modifyFam_ok_iff.mp ok]
    simp [applyIndices]
    <;> split <;> rfl
  unfold principal
  refine seq viewing fun _ => seq (readingResult _) fun _ => seq (guard _ _) fun _ =>
    seq (movement _ _ _) fun _ => seq (indices _ _) fun _ => seq (observing _) fun _ => ?_
  split
  · exact observing _
  · exact trivialStep _

private theorem wrapped (a hash p) : Preserves (wrap a hash p) := by
  intro w x v ok
  cases x
  obtain ⟨_,_,_,_,_,_,app,rfl⟩ := (Transcript.wrap_ok ..).mp ok
  obtain ⟨r,n,x,y,rec,left,right,body,done⟩ := applyPlan_window app
  have saved {u : W} (h : Recorded p u r) : r.fam.routing = u.fam.routing := by
    unfold Recorded at h
    split at h
    · obtain ⟨s,raw,rfl⟩ := mutate_ok.mp h
      obtain ⟨_,_,eq⟩ := bind_ok.mp raw
      cases eq
      rfl
    · rw [(pure_ok_iff.mp h).2]
  have base := saved rec
  exact (persist p done).trans ((writing p body).trans ((settling _ right).trans
    ((settling _ left).trans base)))

private theorem charged (a created f) : Preserves (charge a created f) := by
  have debitFrame (k q) : Preserves (debit k q) := by
    intro w x v ok
    cases x
    obtain ⟨_,_,_,_,_,settled,_,_,observed⟩ := (debit_ok ..).mp ok
    have base := settling _ settled
    have last := observing _ observed
    exact last.trans base
  have burnFrame (s q) : Preserves (feeBurn a s q) := by
    unfold feeBurn
    refine seq (reading _) fun _ => seq (settling _) fun _ => seq (reading _) fun x =>
      seq (debitFrame _ _) fun _ => ?_
    cases x
    · exact trivialStep _
    · exact control _ _
  have transferFrame (s t q) : Preserves (feeTransfer a created s t q) := by
    unfold feeTransfer
    have prep : Preserves (prepare a s t q true (existing t.account) .payment none) := by
      intro w p v ok
      obtain ⟨_,_,_,_,_,read,_,left,right,_⟩ := (prepare_ok ..).mp ok
      exact (settling _ right).trans ((settling _ left).trans (reading _ read))
    exact seq (reading _) fun _ => seq (reading _) fun _ => seq prep fun _ =>
      seq viewing fun _ => wrapped _ _ _
  unfold charge
  refine seq (reading _) fun keys => ?_
  cases keys.2
  · exact burnFrame _ _
  · exact transferFrame _ _ _

theorem receive {a dst quantity w m}
    (ok : (ordinaryReceive a dst quantity).run w = .ok ((),m)) :
    m.fam.routing = w.fam.routing := by
  unfold ordinaryReceive admit at ok
  rw [Admission.exec_ok_iff] at ok
  split at ok
  · rw [ok]
  · obtain ⟨p,n,_,fee,_,rfl⟩ := ok
    change n.fam.routing = w.fam.routing
    unfold Admission.feeResult at fee
    split at fee
    · rw [fee]
    · exact charged _ _ _ fee

/-- Rust data space identifiers are already bounded on input. These
predicates inspect only values that can reach the two resolved scopes. -/
def Small (d : DataSpaceId) := d.id < 2^64
def Bound (ds : Option DataSpaceId) := ∀ d, ds = some d → Small d

structure Homes (s : Routing.State) (id : AssetDefId) : Prop where
  tx : Bound s.txRoute
  world : Bound s.worldRoute
  direct : ∀ row, s.directHome id = some row → Small row.2
  catalog : ∀ row ∈ s.worldCatalog, Small row.1

structure Hints (s : Routing.State) (a : AccountId) : Prop where
  indexed : ∀ x ∈ s.indexedAliases a, Small x.space
  primary : ∀ x, s.primaryAlias a = some x → Small x.space
  bindings : ∀ uid, s.uaid a = some uid → ∀ row ∈ s.uaidBindings uid, Small row.1

structure Width (w : W) (x : PayloadWire.Fields) : Prop where
  home : Homes w.fam.routing (original x).definition
  source : Hints w.fam.routing (original x).account
  destination : Hints w.fam.routing (recipient x)

private theorem empty : Bound none := by intro d h; cases h
private theorem one {d} (h : Small d) : Bound (some d) := by
  intro x e
  cases e
  exact h

private theorem filtered {d} (h : Bound d) (p : DataSpaceId → Bool) :
    Bound (d.filter p) := by
  cases d with
  | none => exact empty
  | some x =>
    cases test : p x
    · simpa [Option.filter,test] using empty
    · simpa [Option.filter,test] using h

private theorem either {a b : Option DataSpaceId} (x : Bound a) (y : Bound b) :
    Bound (a.orElse fun _ => b) := by
  cases a
  · exact y
  · exact x

private theorem series {xs : List α}
    {f : α → List DataSpaceId → Except Err (ForInStep (List DataSpaceId))}
    {start out : List DataSpaceId} (run : forIn xs start f = .ok out)
    (step : ∀ x ∈ xs, ∀ before y, f x before = .ok y →
      (∀ d ∈ before, Small d) → ∀ d ∈ y.value, Small d)
    (base : ∀ d ∈ start, Small d) : ∀ d ∈ out, Small d := by
  induction xs generalizing start with
  | nil =>
    rw [List.forIn_nil] at run
    cases run
    exact base
  | cons x xs ih =>
    rw [List.forIn_cons] at run
    obtain ⟨y,hy,tail⟩ := bind_ok.mp run
    have first := step x (by simp) start y hy base
    cases y
    · cases tail
      exact first
    · exact ih tail (fun z hz => step z (List.mem_cons_of_mem x hz)) first

private theorem aliases {s a} (h : Hints s a) (l) :
    ∀ x ∈ Routing.aliases s l a, Small x.space := by
  intro x hx
  unfold Routing.aliases at hx
  rcases List.mem_append.mp hx with ix | px
  · exact h.indexed x ix
  · cases account : l.account a <;> cases prim : s.primaryAlias a <;>
      simp [account,prim,Option.filter] at px
    rw [← px.2]
    exact h.primary _ prim

theorem uniqueHint {s l a hint} (h : Hints s a) (ok : Routing.uniqueHint s l a = .ok hint) :
    Bound hint := by
  unfold Routing.uniqueHint at ok
  obtain ⟨_,_,ok⟩ := bind_ok.mp ok
  obtain ⟨ds,scan,tail⟩ := bind_ok.mp ok
  have aok := series scan (by
    intro x mem before y step base
    obtain ⟨_,_,step⟩ := bind_ok.mp step
    split at step <;> cases step
    · simpa [ForInStep.value] using
        (show ∀ d ∈ x.space::before, Small d from
          fun d hd => (List.mem_cons.mp hd).elim (fun eq => eq ▸ aliases h l x mem) (base d))
    · exact base) (by simp)
  have head (items : List DataSpaceId) (small : ∀ d ∈ items, Small d) : Bound items.head? := by
    cases items
    · exact empty
    · exact one (small _ (by simp))
  split at tail
  · rename_i uid hit
    obtain ⟨ys,scan,fin⟩ := bind_ok.mp tail
    have bok := series scan (by
      intro x mem before y step base
      rcases x with ⟨d,roster⟩
      dsimp only at step
      split at step <;> cases step
      · exact fun z hz => (List.mem_cons.mp hz).elim
          (fun eq => eq ▸ h.bindings uid hit (d,roster) mem) (base z)
      · exact base) aok
    repeat' obtain ⟨_,_,fin⟩ := bind_ok.mp fin
    cases fin
    exact head ys bok
  · repeat' obtain ⟨_,_,tail⟩ := bind_ok.mp tail
    cases tail
    exact head ds aok

private theorem homes {s d x} (h : Homes s d) (ok : Routing.home s d = .ok x) :
    Bound x := by
  have zero : Bound (some Routing.universal) := one (by unfold Small; decide)
  have byName (name) : Bound (Routing.byName s.worldCatalog name) := by
    intro id result
    obtain ⟨row,hit,rfl⟩ := Option.map_eq_some_iff.mp result
    exact h.catalog row (List.mem_of_find?_eq_some hit)
  unfold Routing.home at ok
  repeat' first | obtain ⟨_,_,ok⟩ := bind_ok.mp ok | split at ok
  all_goals
    cases ok
    first | exact zero | exact one (h.direct _ (by assumption)) | exact byName _
          | split; exact zero; exact byName _

private theorem route {s id} (h : Homes s id) : Bound (Routing.route s) :=
  either h.tx h.world

private theorem lookupBound {x d e} (h : Bound x) (ok : lookup x e = .ok d) : Small d := by
  cases x
  · contradiction
  · cases ok
    exact h d rfl

private theorem resolved {s l k hint key} (h : Homes s k.definition) (orig : fits k)
    (small : Bound hint) (ok : Routing.resolve s l k hint = .ok key) : fits key := by
  let req := match k.scope with | .global => none | .dataspace d => some d
  have inputBound : Bound req := by
    unfold req
    unfold fits at orig
    cases sc : k.scope <;> rw [sc] at orig <;> first | exact empty | exact one orig
  unfold Routing.resolve at ok
  obtain ⟨_,_,ok⟩ := bind_ok.mp ok
  cases sc : k.scope <;> simp only [sc] at ok
  all_goals
    split at ok
    · obtain ⟨home,res,ok⟩ := bind_ok.mp ok
      have fromHome := filtered (homes h res) (· != Routing.universal)
      split at ok
      · rename_i space pick
        repeat' obtain ⟨_,_,ok⟩ := bind_ok.mp ok
        cases ok
        exact fromHome space pick
      · repeat' obtain ⟨_,_,ok⟩ := bind_ok.mp ok
        cases ok
        unfold req at inputBound
        rw [sc] at inputBound
        exact lookupBound (either (either small (filtered inputBound
          (fun x => s.worldRoute.all (fun r => r == Routing.universal || r == x)))) h.world)
          (e := .policy) (by assumption)
    · repeat' obtain ⟨_,_,ok⟩ := bind_ok.mp ok
      cases ok
      trivial
private theorem explicit {s d h} (small : Small d)
    (ok : Routing.explicitHint s d = .ok h) : Bound h := by
  obtain ⟨_,_,eq⟩ := bind_ok.mp ok
  cases eq
  exact one small

private theorem sourceHint {s l k hint} (home : Homes s k.definition) (hs : Hints s k.account)
    (orig : fits k) (ok : Routing.sourceHint s l k = .ok hint) : Bound hint := by
  unfold Routing.sourceHint at ok
  cases sc : k.scope <;> simp only [sc] at ok
  · repeat' first | obtain ⟨_,_,ok⟩ := bind_ok.mp ok | split at ok
    all_goals
      cases ok
      first
      | exact route home
      | exact either (uniqueHint hs (l := l) (by assumption)) (route home)
      | apply one
        exact filtered (homes home (by assumption)) (· != Routing.universal) _ (by assumption)
  · unfold fits at orig
    rw [sc] at orig
    first
    | exact explicit orig ok
    | obtain ⟨_,ok,eq⟩ := bind_ok.mp ok
      cases eq
      exact explicit orig ok

private theorem destinationHint {s l k hint} (home : Homes s k.definition)
    (hs : Hints s k.account) (orig : fits k)
    (ok : Routing.destinationHint s l k = .ok hint) : Bound hint := by
  unfold Routing.destinationHint at ok
  cases sc : k.scope <;> simp only [sc] at ok
  · repeat' obtain ⟨_,_,ok⟩ := bind_ok.mp ok
    cases ok
    exact either (uniqueHint hs (l := l) (by assumption)) (route home)
  · unfold fits at orig
    rw [sc] at orig
    first
    | exact explicit orig ok
    | obtain ⟨_,ok,eq⟩ := bind_ok.mp ok
      cases eq
      exact explicit orig ok

private theorem destinationFor {s l src k hint} (home : Homes s k.definition)
    (hs : Hints s k.account) (active : fits src) (orig : fits k)
    (ok : Routing.destinationFor s l src.scope k = .ok hint) : Bound hint := by
  unfold Routing.destinationFor at ok
  unfold fits at active
  cases sc : src.scope <;> rw [sc] at active <;> simp only [sc] at ok
  · exact destinationHint home hs orig ok
  · repeat' first | obtain ⟨_,_,ok⟩ := bind_ok.mp ok | split at ok
    all_goals
      cases ok
      first | exact one active | exact one (by unfold Small; decide)
            | exact destinationHint home hs orig (l := l) (by assumption)

theorem movement {w src dst q pair} (home : Homes w.fam.routing src.definition)
    (debit : Hints w.fam.routing src.account) (credit : Hints w.fam.routing dst.account)
    (orig : fits src) (recv : fits dst) (defn : src.definition = dst.definition)
    (ok : checkMovement w src dst q = .ok pair) :
    fits pair.1 ∧ fits pair.2 := by
  simp only [checkMovement,bind_ok] at ok
  obtain ⟨⟨u,v⟩,selected,body⟩ := ok
  simp only [Pure.pure,Except.pure,Except.ok.injEq] at body
  repeat' obtain ⟨_,_,body⟩ := body
  simp only [Routing.transferKeys,bind_ok,Pure.pure,Except.pure,Except.ok.injEq] at selected
  obtain ⟨_,_,_,sh,_,sr,_,dh,_,dr,eq⟩ := selected
  cases eq
  have source := resolved home orig (sourceHint home debit orig sh) sr
  rw [defn] at home
  exact ⟨source,resolved home recv (destinationFor home credit source recv dh) dr⟩

theorem fromWire (x : PayloadWire.Fields) : fits (original x) := by
  unfold original TransferBridge.decode
  cases (TransferWire.project x.call).source.scope with
  | none => trivial
  | some d => exact d.toNat_lt

/-- No premise about the recorded plan, the intermediate fee world,
the result of either lookup, or the leaf dictionary. -/
theorem narrow {q c w r} (made : materialize q c w = some r) (width : Width w r.message) :
    fits r.plan.source ∧ fits r.plan.destination := by
  have gen := generated made
  obtain ⟨_,_,_,_,plan,_⟩ := (TransferBridge.inspect_ok ..).mp gen.handler
  obtain ⟨_,m,⟨s,t⟩,_,_,received,checked,_,_,finished⟩ := plan
  obtain ⟨keys,_⟩ := (routedMovement_ok ..).mp checked
  obtain ⟨debit,credit,_⟩ := prepared_endpoints finished
  rw [debit,credit]
  have frame := receive received
  exact movement (w := m) (src := original r.message)
    (dst := ⟨recipient r.message,(original r.message).definition,.global⟩)
    (by rw [frame]; exact width.home)
    (by rw [frame]; exact width.source) (by rw [frame]; exact width.destination)
    (fromWire r.message) (by trivial) rfl keys

/-- The Rust inputs that can contribute a data space number. The other
routing fields decide whether to select a candidate or return an error.
Non-numeric labels, account identities and roster order are preserved. -/
structure Words where
  world : Option UInt64
  tx : Option UInt64
  direct : AssetDefId → Option (Nat × UInt64)
  catalog : List (UInt64 × String)
  indexed : AccountId → List (String × Option String × UInt64)
  primary : AccountId → Option (String × Option String × UInt64)
  bindings : Nat → List (UInt64 × List AccountId)

private def space (d : UInt64) : DataSpaceId := ⟨d.toNat⟩
private def aliasRow (x : String × Option String × UInt64) : Routing.Alias :=
  ⟨x.1,x.2.1,space x.2.2⟩

def install (w : W) (u : Words) : W :=
  let s : Routing.State := {w.fam.routing with
    worldRoute := u.world.map space
    txRoute := u.tx.map space
    directHome := fun d => (u.direct d).map fun p => (p.1,space p.2)
    worldCatalog := u.catalog.map fun p => (space p.1,p.2)
    indexedAliases := fun a => (u.indexed a).map aliasRow
    primaryAlias := fun a => (u.primary a).map aliasRow
    uaidBindings := fun id => (u.bindings id).map fun p => (space p.1,p.2)}
  {w with fam := {w.fam with routing := s}}

theorem typed (w : W) (u : Words) (x : PayloadWire.Fields) : Width (install w u) x := by
  have ids (o : Option UInt64) : Bound (o.map space) := by
    intro d eq
    obtain ⟨i,_,rfl⟩ := Option.map_eq_some_iff.mp eq
    exact i.toNat_lt
  have hs (a) : Hints (install w u).fam.routing a := by
    constructor
    · intro row hit
      obtain ⟨r,_,rfl⟩ := List.mem_map.mp hit
      exact r.2.2.toNat_lt
    · intro row hit
      obtain ⟨r,_,rfl⟩ := Option.map_eq_some_iff.mp hit
      exact r.2.2.toNat_lt
    · intro uid _ row hit
      obtain ⟨r,_,rfl⟩ := List.mem_map.mp hit
      exact r.1.toNat_lt
  refine ⟨⟨ids _,ids _,?_,?_⟩,hs _,hs _⟩
  · intro row hit
    obtain ⟨r,_,rfl⟩ := Option.map_eq_some_iff.mp hit
    exact r.2.toNat_lt
  · intro row hit
    obtain ⟨r,_,rfl⟩ := List.mem_map.mp hit
    exact r.1.toNat_lt

/-- The round trip is the identity on worlds whose imported routing
fields already have the Rust representation. For unrestricted Nat
worlds use `narrow` directly. The projection can change oversized IDs. -/
def words (s : Routing.State) : Words :=
  let a := fun x : Routing.Alias => (x.label,x.domain,x.space.id.toUInt64)
  ⟨s.worldRoute.map (·.id.toUInt64),s.txRoute.map (·.id.toUInt64),
    fun d => (s.directHome d).map fun p => (p.1,p.2.id.toUInt64),
    s.worldCatalog.map fun p => (p.1.id.toUInt64,p.2),
    fun id => (s.indexedAliases id).map a,
    fun id => (s.primaryAlias id).map a,
    fun id => (s.uaidBindings id).map fun p => (p.1.id.toUInt64,p.2)⟩

def native (w : W) := install w (words w.fam.routing)

theorem width (w x) : Width (native w) x := typed _ _ _

theorem nativeNarrow {q c w r} (made : materialize q c (native w) = some r) :
    fits r.plan.source ∧ fits r.plan.destination := narrow made (width ..)

private theorem roundTrip (d : UInt64) : space (space d).id.toUInt64 = space d := by
  simp [space]

theorem unchanged (w : W) (u : Words) : native (install w u) = install w u := by
  have row (p : String × Option String × UInt64) :
      aliasRow ((aliasRow p).label,(aliasRow p).domain,(aliasRow p).space.id.toUInt64) =
        aliasRow p := by simp [aliasRow,space]
  simp only [native,install,words,Option.map_map,List.map_map,Function.comp_def,
    roundTrip,row]

/-- Permission on the unhinted source, both pre-admission resolutions,
and the actual source of the recorded transfer. No scope or width
assumption is needed for the registered handler's own decisions. -/
theorem permissions {q c w r} (made : materialize q c w = some r) :
    let a := subject r.message
    let k := original r.message
    let dst := AssetKey.mk (recipient r.message) k.definition .global
    let amount := (TransferWire.project r.message.call).quantity
    ∃ initial hint routed m,
      sourceAuthority w a k = true ∧
      Routing.resolve w.fam.routing w.ledger k = .ok initial ∧
      sourceAuthority w a initial = true ∧
      Routing.sourceHint w.fam.routing w.ledger k = .ok hint ∧
      Routing.resolve w.fam.routing w.ledger k hint = .ok routed ∧
      sourceAuthority w a routed = true ∧
      (ordinaryReceive a dst amount).run w = .ok ((),m) ∧
      m.fam.routing = w.fam.routing ∧
      checkMovement m k dst amount = .ok (r.plan.source,r.plan.destination) ∧
      sourceAuthority m a r.plan.source = true ∧ sourceAuthority w a r.plan.source = true := by
  obtain ⟨_,_,_,owner,prep,_⟩ := (TransferBridge.inspect_ok ..).mp (generated made).handler
  have final := TransferAuthority.preworld owner prep
  obtain ⟨_,m,⟨s,t⟩,_,pre,received,check,_,_,finish⟩ := prep
  obtain ⟨initial,hint,routed,a,b,d,e,f⟩ := TransferAuthority.before pre
  obtain ⟨chosen,allowed⟩ := (routedMovement_ok ..).mp check
  obtain ⟨left,right,_⟩ := prepared_endpoints finish
  refine ⟨initial,hint,routed,m,TransferAuthority.submitted owner,a,b,d,e,f,
    received,receive received,?_,?_,final⟩
  · rw [left,right]
    exact chosen
  · rw [left]
    exact allowed rfl

/-- For distinct signed accounts, the two projected keys already differ
in their account component. This case requires no width bound for the
path comparison. Exact reconstruction of each scope still uses `narrow`. -/
theorem paths {q c w r} (made : materialize q c w = some r)
    (safe : Width w r.message ∨ (original r.message).account ≠ recipient r.message) :
    (r.output.entry.first.path = r.output.entry.second.path ↔ r.plan.source = r.plan.destination) ∧
    r.output.entry.first.path = (context c r).path r.plan.source ∧
    r.output.entry.second.path = (context c r).path r.plan.destination := by
  have gen := generated made
  obtain ⟨left,right⟩ := PlanPayment.ports gen
  have aliasing := (FundedStatement.ready gen.prepared).aliasing
  rw [← GrantLookup.key_eq,left,right] at aliasing
  have eq : r.output.entry.first.path = r.output.entry.second.path ↔
      r.plan.source = r.plan.destination := by
    rw [aliasing]
    refine ⟨fun same => ?_,congrArg asset⟩
    rcases safe with valid | different
    · obtain ⟨a,b⟩ := narrow made valid
      exact (TransferBridge.decode_asset _ a).symm.trans
        ((congrArg TransferBridge.decode same).trans (TransferBridge.decode_asset _ b))
    · obtain ⟨debit,credit,_⟩ := PlanPayment.endpoints gen
      have account : r.plan.source.account = r.plan.destination.account :=
        congrArg (fun k => AccountId.mk k.account) same
      exact False.elim (different (debit.symm.trans (account.trans credit)))
  refine ⟨eq,by simp [context],?_⟩
  simp only [context]
  split
  · rename_i same
    exact (eq.mpr same.symm).symm
  · rfl

theorem replay {q c w r d} (made : materialize q c w = some r)
    (safe : Width w r.message ∨ (original r.message).account ≠ recipient r.message)
    (obs : FundedSelection.Observed (request q c r) d) :
    LedgerPayment.replay (request q c r) d (context c r) w = true := by
  have gen := generated made
  obtain ⟨who,src,dst,qty⟩ := PlanPayment.same_call gen obs
  obtain ⟨same,debit,credit⟩ := paths made safe
  obtain ⟨a,b,e,f⟩ := PlanPayment.endpoints gen
  have ready := FundedStatement.ready gen.prepared
  apply TransferBridge.replay_iff.mpr
  refine ⟨r.plan,r.finalWorld,_,?_,?_,ready.transfer,obs.chronological,obs.updates⟩
  · rw [who,src,dst,qty]
    exact gen.handler
  · rw [src,dst]
    exact ⟨a,b,e,f,ready.asset,debit,credit,same,ready.values⟩

open FieldRealization FixedAirInputs
open ComputedPayment (budget)
open PaymentChildren (decoder)
open NoritoProof (Bytes)

theorem principal {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (calls : Oracle.Table)
    {q c w r cfg ptr tls state d}
    (made : materialize q c w = some r)
    (safe : Width w r.message ∨ (original r.message).account ≠ recipient r.message)
    (ok : ChargedSelection.execute v p h raw f (decoder (budget cfg) ptr tls)
      (request q c r) calls = some (d,state)) :
    (∃ x y, TransferBridge.Admitted (context c r) (LedgerPayment.actor d) (LedgerPayment.source d)
      (LedgerPayment.receiver d) d.action.quantity w r.output.entry r.plan r.finalWorld x y) ∧
    FundedStatement.Ready c (input r.message r.plan) r.output ∧ PlanPayment.Rows v h q c r := by
  have gen := generated made
  have obs := FundedSelection.observed v p h raw f calls ok
  have run := replay made safe obs
  obtain ⟨m,post,x,y,ad⟩ := TransferBridge.authorized run
  obtain ⟨who,src,dst,qty⟩ := PlanPayment.same_call gen obs
  have record := ad.recorded
  rw [who,src,dst,qty] at record
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj (Except.ok.inj (gen.handler.symm.trans record))
  have ready := FundedStatement.ready gen.prepared
  refine ⟨⟨x,y,ad⟩,ready,?_⟩
  obtain ⟨_,debit,credit⟩ := paths made safe
  intro sheet cols witness
  obtain ⟨exec,a,b,u,z,rest⟩ := LedgerPayment.every v h run ad sheet cols witness
  rw [← debit] at a b
  rw [← credit] at u z
  simp only [context,request,FundedStatement.install,ready.leftHash,ready.rightHash] at a b u z
  exact ⟨exec,a,b,u,z,rest⟩

-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn retain_smallest_dataspaces(pair: &mut [Option<DataSpaceId>; 2], value: DataSpaceId) {
/-- The native reducer sees only active, non-universal IDs emitted by
the alias and UAID scans. The ISI model prepends each ID to a list.
Folding from the right restores visitation order, including duplicates. -/
abbrev Pair := Option DataSpaceId × Option DataSpaceId

def retain (x : DataSpaceId) (p : Pair) : Pair :=
  match p.1 with
  | none => (some x,p.2)
  | some first =>
    if x = first then p
    else if x.id < first.id then (some x,p.1)
    else if p.2.all (fun snd => x.id < snd.id) then (p.1,some x)
    else p

def smallest (xs : List DataSpaceId) : Pair := xs.foldr retain (none,none)

private theorem put {x y : DataSpaceId} {p : Pair} :
    retain x p = (some y,none) ↔ x = y ∧ (p = (none,none) ∨ p = (some x,none)) := by
  rcases p with ⟨_|a,_|b⟩
  all_goals simp [retain]
  all_goals split <;> grind

private theorem used (x : DataSpaceId) (xs : List DataSpaceId) :
    (smallest (x::xs)).1 ≠ none := by
  change (retain x (smallest xs)).1 ≠ none
  generalize smallest xs = p
  rcases p with ⟨_|a,b⟩
  all_goals simp [retain]
  all_goals repeat' first | split | simp

private theorem vacant (xs : List DataSpaceId) : smallest xs = (none,none) ↔ xs = [] := by
  cases xs with
  | nil => exact iff_of_true rfl rfl
  | cons x xs =>
    constructor
    · intro eq
      exact False.elim (used x xs (congrArg Prod.fst eq))
    · simp

theorem retained (x : DataSpaceId) (xs : List DataSpaceId) (d : DataSpaceId) :
    smallest (x::xs) = (some d,none) ↔ x = d ∧ ∀ y ∈ xs, y = x := by
  induction xs generalizing x d with
  | nil =>
    change retain x (none,none) = (some d,none) ↔ _
    simp [put]
  | cons y ys ih =>
    change retain x (smallest (y::ys)) = (some d,none) ↔ _
    rw [put,vacant,ih]
    constructor
    · rintro ⟨eq,empty | ⟨rfl,rest⟩⟩
      · contradiction
      · exact ⟨eq,fun z hz => (List.mem_cons.mp hz).elim id (rest z)⟩
    · rintro ⟨eq,all⟩
      have first := all y (by simp)
      subst y
      exact ⟨eq,.inr ⟨rfl,fun z hz => all z (List.mem_cons_of_mem _ hz)⟩⟩

def nativeHint (xs : List DataSpaceId) : Except Err (Option DataSpaceId) :=
  let p := smallest xs
  if p.1.isSome && p.2.isSome then .error .policy else .ok p.1

/-- For every completed scan the Rust pair makes the same decision and
returns the same ID as the final test in `Routing.uniqueHint`. It does
not terminate early on a disagreement. The scan can still report a
malformed later lease before either final test is reached. -/
theorem hintResult (xs : List DataSpaceId) :
    nativeHint xs = (do
      check (xs.all fun x => some x == xs.head?)
      pure xs.head?) := by
  cases xs with
  | nil => rfl
  | cons x xs =>
    have agree : ((x::xs).all (fun d => some d == (x::xs).head?)) = true ↔
        ∀ d ∈ xs, d = x := by simp [List.all_eq_true]
    unfold nativeHint
    by_cases same : ∀ d ∈ xs, d = x
    · rw [(retained x xs x).mpr ⟨rfl,same⟩,agree.mpr same]
      rfl
    · have fail := Bool.eq_false_iff.mpr (mt agree.mp same)
      rw [fail]
      obtain ⟨a,b,eq⟩ : ∃ a b, smallest (x::xs) = (a,b) :=
        ⟨_,_,rfl⟩
      rw [eq]
      cases a with
      | none => exact False.elim (used x xs (congrArg Prod.fst eq))
      | some d =>
        cases b
        · exact False.elim (same ((retained x xs d).mp eq).2)
        · rfl

example : smallest [⟨8⟩,⟨2⟩,⟨7⟩,⟨4⟩,⟨7⟩] = (some ⟨2⟩,some ⟨4⟩) := by decide
example : nativeHint [⟨7⟩,⟨7⟩] = .ok (some ⟨7⟩) := rfl
example : nativeHint [⟨7⟩,⟨9⟩,⟨7⟩] = .error .policy := rfl
example : nativeHint [] = .ok none := rfl

/-- Both dictionary entries at the assigned paths invert to the exact
keys used by the registered handler, including resolved data spaces.
No distinctness condition is required for self-transfers. -/
theorem keys {q c w r} (made : materialize q c w = some r) (valid : Width w r.message) :
    let s := (request q c r).ctx.request
    (s.key r.output.entry.first.path).map TransferBridge.decode = some r.plan.source ∧
    (s.key r.output.entry.second.path).map TransferBridge.decode = some r.plan.destination := by
  have g := generated made
  have ready := FundedStatement.ready g.prepared
  obtain ⟨source,destination⟩ := narrow made valid
  obtain ⟨left,right⟩ := PlanPayment.ports g
  simp only [request,FundedStatement.install,ready.debit,ready.credit,left,right,
    Option.map_some,TransferBridge.decode_asset _ source,TransferBridge.decode_asset _ destination]
  exact ⟨trivial,trivial⟩

theorem typedNarrow {q c w u r} (made : materialize q c (install w u) = some r) :
    fits r.plan.source ∧ fits r.plan.destination := narrow made (typed ..)

private def testLedger : Ledger :=
  ⟨fun _ => some ⟨none⟩,fun _ => none,fun _ => 0,fun _ => true⟩

private def testRoute (id : DataSpaceId) : Routing.State where
  restricted _ := true
  directHome _ := some (3,id)
  liveIncarnation _ := some 3
  selectorHash _ := 0
  deriveSpace _ := none
  canonicalName := some

private def testKey (a : Nat) (sc : Scope := .global) : AssetKey := ⟨⟨a⟩,⟨4⟩,sc⟩

example : Routing.transferKeys (testRoute ⟨2^64-1⟩) testLedger (testKey 1) (testKey 2) =
    .ok (testKey 1 (.dataspace ⟨2^64-1⟩),testKey 2 (.dataspace ⟨2^64-1⟩)) := rfl
example : Routing.transferKeys (testRoute ⟨19⟩) testLedger
    (testKey 1 (.dataspace ⟨19⟩)) (testKey 1) =
      .ok (testKey 1 (.dataspace ⟨19⟩),testKey 1 (.dataspace ⟨19⟩)) := rfl
example : Routing.transferKeys (testRoute ⟨19⟩) testLedger
    (testKey 1 (.dataspace ⟨4⟩)) (testKey 2) = .error .policy := rfl

#print axioms receive
#print axioms uniqueHint
#print axioms movement
#print axioms fromWire
#print axioms narrow
#print axioms typed
#print axioms width
#print axioms nativeNarrow
#print axioms unchanged
#print axioms permissions
#print axioms paths
#print axioms replay
#print axioms principal
#print axioms retained
#print axioms hintResult
#print axioms keys
#print axioms typedNarrow

end Fastpq.Security.DeployPlanKeys
