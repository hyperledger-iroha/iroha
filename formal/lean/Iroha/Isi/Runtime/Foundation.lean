/-!
# Which founding recipe a root owns

An original global genesis can sign one recipe (`specs/live_runtime_upgrades.md` §3.4). The root then
owns the parameter with the name of that recipe: nobody can write or retire it, and the committed
lineage starts at its selection. `globally_founded` derives this from the publication history alone,
because any executor can store a parameter with the same name.

A recipe can contain every addition of another one. The rule must then name the larger recipe only,
or a root would own a recipe that its genesis never signed. `owns_signed_only` proves this for the
recipes of this release. `Recipe.impls` holds one symbol for each native addition: the implementation
that `Recipe.owners` finds. Definition IDs are opaque numbers.
-/

namespace Iroha.Isi.Runtime.Foundation

/-- `GlobalFoundation`, as far as ownership reads it. -/
structure Recipe where
  name : String
  /-- The ID of the compiled selection. -/
  identity : Nat
  /-- The implementations that the native additions publish. -/
  impls : List Nat
  deriving DecidableEq

/-- An activated change set. -/
structure Change where
  predecessor : Nat
  successor : Nat
  publish : List Nat

structure Root where
  /-- `runtime_child_admin_state` is present. -/
  child : Bool
  /-- `runtime_definitions`. -/
  published : Nat → Bool
  changes : List Change

/-- `originally_published`. -/
def originally (baseline : Nat) (s : Root) (r : Recipe) : Bool :=
  !s.child && r.impls.all s.published &&
    s.changes.all fun c =>
      c.predecessor != baseline && c.successor != r.identity && r.impls.all (!c.publish.contains ·)

def Recipe.within (r x : Recipe) : Bool := r.impls.all (x.impls.contains ·)

/-- `globally_founded` within the recipes `release`. -/
def owns (release : List Recipe) (baseline : Nat) (s : Root) (r : Recipe) : Bool :=
  originally baseline s r && !release.any fun x =>
    decide (r.impls.length < x.impls.length) && r.within x && originally baseline s x

/-- Different recipes have different implementations: of two recipes where one contains the other,
the larger one has more. -/
def Distinct (release : List Recipe) : Prop :=
  ∀ r ∈ release, ∀ x ∈ release, r.within x = true → r = x ∨ r.impls.length < x.impls.length

/-- `RECIPES`. The symbols are 1 for the private swap, 2 for SCCP risk accounting, 3 for SoraFS
reliability and 4 for citizen referenda. The combined recipe reuses symbols 2 and 4.
Symbol 5 represents the candidate registration binding for nomination-weighted elections.
Symbol 6 represents the validator registration binding for commission-only terms.
Symbols 7 and 8 are the lifecycle and native AMX implementations after projection onto
the AXT source receipt service. The service has no instruction of its own.
Symbol 9 represents the shared Ironwood implementation identified by
`BootstrapPrivacyIronwoodPoolV1`, the sole owner of the local Time and Ironwood marker.
The trigger lifecycle selection publishes neither projected AXT owner.
Symbols 10 and 11 represent the light-client verifiers of Solana testnet and Ethereum Sepolia,
which bind no instruction. Symbols 12 to 15 represent SCCP risk accounting, those two verifiers and
the account signing keys, each composed against the Ironwood bundle: they are other implementations
than 2, 10 and 11. Symbol 16 is the unrestricted metadata binding for application polls, 17 the
paid SCCP token registration and 18 the metadata binding for application polls of a network that
votes with ML-DSA-65.
The plain Ironwood bundle is no owner, because the local Time and Ironwood recipe
publishes it too. The private payment recipes include the vault deposit query.
`compile_global_foundations` resolves it for the services profile. It binds no instruction
and no recipe lists it as an owner. -/
def recipes : List Recipe :=
  [⟨"runtime_private_swap_foundation_v1", 1, [1]⟩,
   ⟨"runtime_sccp_foundation_v1", 2, [2]⟩,
   ⟨"runtime_sorafs_reliability_foundation_v1", 3, [3]⟩,
   ⟨"runtime_citizen_referenda_foundation_v1", 4, [4]⟩,
   ⟨"runtime_sccp_citizen_referenda_foundation_v1", 5, [2, 4]⟩,
   ⟨"runtime_npos_election_foundation_v1", 6, [5]⟩,
   ⟨"runtime_commission_only_foundation_v1", 7, [6]⟩,
   ⟨"runtime_axt_source_receipts_foundation_v1", 8, [7, 8]⟩,
   ⟨"runtime_local_time_ironwood_foundation_v1", 9, [9]⟩,
   ⟨"runtime_sccp_testnets_foundation_v1", 10, [2, 10, 11]⟩,
   ⟨"runtime_sccp_testnets_citizen_referenda_foundation_v1", 11, [2, 10, 11, 4]⟩,
   ⟨"runtime_sccp_testnets_private_payments_foundation_v1", 12, [12, 13, 14, 15]⟩,
   ⟨"runtime_sccp_testnets_private_payments_polls_foundation_v1", 13, [12, 13, 14, 15, 16]⟩,
   ⟨"runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1", 14,
     [12, 13, 14, 15, 16, 17]⟩,
   ⟨"runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1", 15,
     [12, 13, 14, 15, 18, 17]⟩]

theorem recipes_distinct : Distinct recipes := by unfold Distinct; decide

/-- The history of a root whose genesis signed `signed`, or no recipe (`none`). Its implementations
came with genesis. Every other implementation came with a change set: `ChangeSetV1::apply` refuses to
publish a definition twice. `lineage` is an assumption and not a rule of the code: no change starts
at the baseline or returns to the founding selection. See `returned_root`. -/
structure Founded (release : List Recipe) (baseline : Nat) (signed : Option Recipe) (s : Root) :
    Prop where
  child : s.child = false
  own : ∀ f, signed = some f → ∀ i ∈ f.impls,
    s.published i = true ∧ ∀ c ∈ s.changes, i ∉ c.publish
  others : ∀ r ∈ release, ∀ i ∈ r.impls, s.published i = true →
    (∃ f, signed = some f ∧ i ∈ f.impls) ∨ ∃ c ∈ s.changes, i ∈ c.publish
  lineage : ∀ f, signed = some f → ∀ c ∈ s.changes,
    c.predecessor ≠ baseline ∧ c.successor ≠ f.identity

/-- `build_change_set` publishes exactly the definitions that the root does not have yet. -/
def adopt (s : Root) (c : Change) : Root :=
  { s with published := fun i => s.published i || c.publish.contains i, changes := c :: s.changes }

theorem genesis_founded {release : List Recipe} {baseline : Nat} {signed : Option Recipe} :
    Founded release baseline signed
      ⟨false, fun i => signed.any (·.impls.contains i), []⟩ where
  child := rfl
  own := by
    rintro f rfl i hi
    exact ⟨by simpa using hi, fun _ h => by cases h⟩
  others := by
    intro r _ i _ hp
    cases signed with
    | none => cases hp
    | some f => exact .inl ⟨f, rfl, by simpa using hp⟩
  lineage := fun _ _ _ h => by cases h

theorem adopt_founded {release : List Recipe} {baseline : Nat} {signed : Option Recipe} {s : Root}
    (h : Founded release baseline signed s) {c : Change}
    (new : ∀ i ∈ c.publish, s.published i = false)
    (line : ∀ f, signed = some f → c.predecessor ≠ baseline ∧ c.successor ≠ f.identity) :
    Founded release baseline signed (adopt s c) where
  child := h.child
  own := by
    intro f hf i hi
    obtain ⟨hp, hn⟩ := h.own f hf i hi
    refine ⟨by simp [adopt, hp], fun d hd => ?_⟩
    rcases List.mem_cons.1 hd with rfl | hd
    · exact fun hc => by rw [new i hc] at hp; cases hp
    · exact hn d hd
  others := by
    intro r hr i hi hp
    simp only [adopt, Bool.or_eq_true, List.contains_iff_mem] at hp
    rcases hp with hp | hp
    · exact (h.others r hr i hi hp).imp id fun ⟨d, hd, hm⟩ => ⟨d, List.mem_cons_of_mem _ hd, hm⟩
    · exact .inr ⟨c, List.mem_cons_self, hp⟩
  lineage := by
    intro f hf d hd
    rcases List.mem_cons.1 hd with rfl | hd
    · exact line f hf
    · exact h.lineage f hf d hd

theorem originally_iff {baseline : Nat} {s : Root} {r : Recipe} :
    originally baseline s r = true ↔ s.child = false ∧ (∀ i ∈ r.impls, s.published i = true) ∧
      ∀ c ∈ s.changes, c.predecessor ≠ baseline ∧ c.successor ≠ r.identity ∧
        ∀ i ∈ r.impls, i ∉ c.publish := by
  simp only [originally, Bool.and_eq_true, Bool.not_eq_true', List.all_eq_true, bne_iff_ne, ne_eq,
    List.contains_eq_mem, decide_eq_false_iff_not, and_assoc]

/-- What came with genesis belongs to the signed recipe. -/
theorem originally_within {release : List Recipe} {baseline : Nat} {signed : Option Recipe}
    {s : Root} (h : Founded release baseline signed s) {r : Recipe} (hr : r ∈ release)
    (ho : originally baseline s r = true) (hn : r.impls ≠ []) :
    ∃ f, signed = some f ∧ r.within f = true := by
  obtain ⟨_, hp, hc⟩ := originally_iff.1 ho
  have key : ∀ i ∈ r.impls, ∃ f, signed = some f ∧ i ∈ f.impls := fun i hi =>
    (h.others r hr i hi (hp i hi)).resolve_right fun ⟨c, hm, hx⟩ => (hc c hm).2.2 i hi hx
  obtain ⟨i, t, he⟩ := List.exists_cons_of_ne_nil hn
  obtain ⟨f, hf, _⟩ := key i (by rw [he]; exact List.mem_cons_self)
  refine ⟨f, hf, ?_⟩
  simp only [Recipe.within, List.all_eq_true, List.contains_eq_mem, decide_eq_true_eq]
  intro j hj
  obtain ⟨g, hg, hm⟩ := key j hj
  exact Option.some.inj (hg.symm.trans hf) ▸ hm

/-- A root owns the recipe that its genesis signed and no other one, whatever it adopts later. In
particular a root founded on a recipe that combines two others owns neither of the two. -/
theorem owns_signed_only {release : List Recipe} {baseline : Nat} {s : Root} {f r : Recipe}
    (hd : Distinct release) (h : Founded release baseline (some f) s) (hf : f ∈ release)
    (hr : r ∈ release) (hn : r.impls ≠ []) : owns release baseline s r = true ↔ r = f := by
  have hs : originally baseline s f = true := originally_iff.2
    ⟨h.child, fun i hi => (h.own f rfl i hi).1, fun c hc =>
      ⟨(h.lineage f rfl c hc).1, (h.lineage f rfl c hc).2, fun i hi => (h.own f rfl i hi).2 c hc⟩⟩
  simp only [owns, Bool.and_eq_true, Bool.not_eq_true', List.any_eq_false, decide_eq_true_eq,
    not_and]
  constructor
  · rintro ⟨ho, hl⟩
    obtain ⟨g, hg, hw⟩ := originally_within h hr ho hn
    cases hg
    exact (hd r hr f hf hw).resolve_right fun hlt => hl f hf ⟨hlt, hw⟩ hs
  · rintro rfl
    refine ⟨hs, fun x hx ⟨hlt, _⟩ ho => ?_⟩
    have hx0 : x.impls ≠ [] := fun e => by rw [e] at hlt; cases hlt
    obtain ⟨g, hg, hw⟩ := originally_within h hx ho hx0
    cases hg
    rcases hd x hx r hr hw with rfl | hlt'
    · exact Nat.lt_irrefl _ hlt
    · exact Nat.lt_asymm hlt hlt'

/-- A root whose genesis signed no recipe owns none, also after it adopts every addition. -/
theorem baseline_owns_none {release : List Recipe} {baseline : Nat} {s : Root} {r : Recipe}
    (h : Founded release baseline none s) (hr : r ∈ release) (hn : r.impls ≠ []) :
    owns release baseline s r = false := by
  cases ho : originally baseline s r with
  | false => simp [owns, ho]
  | true =>
    obtain ⟨_, hf, _⟩ := originally_within h hr ho hn
    cases hf

/-- Each founded root owns exactly its own recipe among the twelve in this release. -/
theorem release_owns_signed_only {baseline : Nat} {s : Root} {f r : Recipe}
    (h : Founded recipes baseline (some f) s) (hf : f ∈ recipes) (hr : r ∈ recipes) :
    owns recipes baseline s r = true ↔ r = f :=
  owns_signed_only recipes_distinct h hf hr
    ((by decide : ∀ r ∈ recipes, r.impls ≠ []) r hr)

/-- The same election implementation can be present from genesis or published by a later
change set. Only the former protects the signed marker. Child roots own no global marker. -/
theorem election_ownership :
    let signed : Root := ⟨false, fun i => [5].contains i, []⟩
    let later := adopt ⟨false, fun _ => false, []⟩ ⟨0, 6, [5]⟩
    (recipes.filter (owns recipes 0 signed)).map Recipe.name =
        ["runtime_npos_election_foundation_v1"] ∧
      recipes.filter (owns recipes 0 later) = [] ∧
      recipes.filter (owns recipes 0 { signed with child := true }) = [] := by decide

/-- A signed keyed receipt foundation needs both projected implementations from genesis.
Publishing even one by a later change disqualifies the marker independently of the change's
endpoints. A child with the same implementations owns no global marker. -/
theorem receipt_ownership :
    let signed : Root := ⟨false, fun i => [7, 8].contains i, []⟩
    let partialRoot : Root := ⟨false, fun i => [7].contains i, []⟩
    let later := adopt partialRoot ⟨9, 10, [8]⟩
    (recipes.filter (owns recipes 0 signed)).map Recipe.name =
        ["runtime_axt_source_receipts_foundation_v1"] ∧
      recipes.filter (owns recipes 0 partialRoot) = [] ∧
      recipes.filter (owns recipes 0 later) = [] ∧
      recipes.filter (owns recipes 0 { signed with child := true }) = [] := by decide

/-- A disposable root that signed Ironwood at genesis owns only its own marker,
even after acquiring both AXT receipt owners. Publishing Ironwood later or on a
child root grants no ownership. -/
theorem local_time_ironwood_ownership :
    let signed : Root := ⟨false, fun i => [9].contains i, []⟩
    let withReceipts := adopt signed ⟨10, 11, [7, 8]⟩
    let later := adopt ⟨false, fun _ => false, []⟩ ⟨10, 11, [9]⟩
    (recipes.filter (owns recipes 0 signed)).map Recipe.name =
        ["runtime_local_time_ironwood_foundation_v1"] ∧
      (recipes.filter (owns recipes 0 withReceipts)).map Recipe.name =
        ["runtime_local_time_ironwood_foundation_v1"] ∧
      recipes.filter (owns recipes 0 later) = [] ∧
      recipes.filter (owns recipes 0 { signed with child := true }) = [] := by decide

/-- Why the rule looks for a larger recipe. Without that part, a root founded on the combined recipe
would also own the SCCP recipe and the referenda recipe. -/
theorem combined_root :
    let s : Root := ⟨false, fun i => [2, 4].contains i, []⟩
    (recipes.filter (originally 0 s)).map Recipe.name =
        ["runtime_sccp_foundation_v1", "runtime_citizen_referenda_foundation_v1",
         "runtime_sccp_citizen_referenda_foundation_v1"] ∧
      (recipes.filter (owns recipes 0 s)).map Recipe.name =
        ["runtime_sccp_citizen_referenda_foundation_v1"] := by decide

/-- A root founded with the later testnets owns that recipe alone. An SCCP root that selects their
verifiers by a change set still owns the smaller recipe, whose genesis registered neither escrow. -/
theorem testnets_root :
    let signed : Root := ⟨false, fun i => [2, 10, 11].contains i, []⟩
    let later : Root := adopt ⟨false, fun i => [2].contains i, []⟩ ⟨2, 10, [10, 11]⟩
    (recipes.filter (owns recipes 0 signed)).map Recipe.name =
        ["runtime_sccp_testnets_foundation_v1"] ∧
      (recipes.filter (owns recipes 0 later)).map Recipe.name = ["runtime_sccp_foundation_v1"] := by
  decide

/-- A root founded with private payments owns that recipe alone, also after it adopts citizen
referenda. A root that adopts Ironwood, the bridge and the signing keys by change sets owns no
recipe, although it reaches the same selection. -/
theorem private_payments_root :
    let signed : Root := ⟨false, fun i => [12, 13, 14, 15].contains i, []⟩
    let later : Root := adopt ⟨false, fun _ => false, []⟩ ⟨0, 12, [12, 13, 14, 15]⟩
    let owned := fun s => (recipes.filter (owns recipes 0 s)).map Recipe.name
    owned signed = ["runtime_sccp_testnets_private_payments_foundation_v1"] ∧
      owned (adopt signed ⟨12, 13, [4]⟩) =
        ["runtime_sccp_testnets_private_payments_foundation_v1"] ∧
      owned later = [] := by
  decide

/-- A poll-enabled founding has one owner. Adding polls to an existing private payments
root preserves its original marker, even when both roots reach the same selection. -/
theorem application_polls_root :
    let signed : Root := ⟨false, fun i => [12, 13, 14, 15, 16].contains i, []⟩
    let later : Root := adopt ⟨false, fun i => [12, 13, 14, 15].contains i, []⟩ ⟨12, 13, [16]⟩
    let owned := fun s => (recipes.filter (owns recipes 0 s)).map Recipe.name
    owned signed = ["runtime_sccp_testnets_private_payments_polls_foundation_v1"] ∧
      owned (adopt signed ⟨13, 14, [4]⟩) =
        ["runtime_sccp_testnets_private_payments_polls_foundation_v1"] ∧
      owned later = ["runtime_sccp_testnets_private_payments_foundation_v1"] := by
  decide

/-- A root founded with the token registration owns that recipe alone. A root founded with polls
keeps its own marker when it adopts the registration and reaches the same selection. -/
theorem token_registration_root :
    let signed : Root := ⟨false, fun i => [12, 13, 14, 15, 16, 17].contains i, []⟩
    let later : Root :=
      adopt ⟨false, fun i => [12, 13, 14, 15, 16].contains i, []⟩ ⟨13, 14, [17]⟩
    let owned := fun s => (recipes.filter (owns recipes 0 s)).map Recipe.name
    owned signed = ["runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1"] ∧
      owned (adopt signed ⟨14, 15, [4]⟩) =
        ["runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1"] ∧
      owned later = ["runtime_sccp_testnets_private_payments_polls_foundation_v1"] := by
  decide

/-- Taira signs the recipe whose polls demand ML-DSA-65. It owns that one alone, also after citizen
referenda, and never the recipe with the ordinary polls. -/
theorem mldsa_polls_root :
    let signed : Root := ⟨false, fun i => [12, 13, 14, 15, 18, 17].contains i, []⟩
    let owned := fun s => (recipes.filter (owns recipes 0 s)).map Recipe.name
    owned signed = ["runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1"] ∧
      owned (adopt signed ⟨15, 16, [4]⟩) =
        ["runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1"] := by
  decide

/-- An SCCP root that adopts citizen referenda by a change set has the same selection as a root
founded on the combined recipe, and still owns the SCCP recipe. -/
theorem adopted_root :
    let s : Root := adopt ⟨false, fun i => [2].contains i, []⟩ ⟨2, 5, [4]⟩
    (recipes.filter (owns recipes 0 s)).map Recipe.name = ["runtime_sccp_foundation_v1"] := by
  decide

/-- Why `Founded.lineage` is needed. After a change set that returns the root to its founding
selection, the rule finds no signed recipe any more, although no parameter changed. `apply` does not
refuse such a change set. -/
theorem returned_root :
    let s : Root := adopt (adopt ⟨false, fun i => [2].contains i, []⟩ ⟨2, 5, [4]⟩) ⟨5, 2, []⟩
    recipes.filter (owns recipes 0 s) = [] := by
  decide

end Iroha.Isi.Runtime.Foundation
