import Iroha.Isi.Registry.MetadataEnrollment

/-! Account metadata with native retail enrollment. The combined step relation uses one shared
account table for ordinary writes and removals. `MetadataPoll` adds the application poll branch and
registers the complete handler. -/
namespace Iroha.Isi.Registry.Metadata.Retail

theorem preserves_record (a d k v) {w w' : World State}
    (h : (exec a d k v).run w = .ok ((),w')) (key : Nat) (r : Record)
    (old : w.fam.retail.records key = .value r) : w'.fam.retail.records key = .value r := by
  obtain ⟨_, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  by_cases ordinary : k ≠ Account.enrollment
  · simpa [successor, ordinary] using old
  have same : k = Account.enrollment := Classical.byContradiction ordinary
  subst k
  by_cases hit : key = w.fam.retail.codec.accountDigest d
  · have stored : saved w.fam.retail d = .value r := by simpa [saved, hit] using old
    simpa [successor, afterEnroll, stored, Cell.read] using old
  · simp only [successor, afterEnroll]
    split <;> try exact old
    split <;> try exact old
    split <;> try exact old
    by_cases held : (w.fam.retail.heads (walletKey w.fam.retail d)).present = true <;>
      simpa only [afterNew, held, Bool.false_eq_true, put, hit, ↓reduceIte] using old

theorem checks_passed {σ : Type} (e : Err) (g : Guards) (w : World σ) :
    (checks ((true, e) :: g)).run w = (checks g).run w := by
  simp [checks]

/-- Guards that share one error refuse with that error once any of them fails, whatever follows. -/
theorem checks_refuse {σ : Type} {e : Err} (g rest : Guards) (w : World σ)
    (same : ∀ p ∈ g, p.2 = e) (fails : ∃ p ∈ g, p.1 = false) :
    (checks (g ++ rest)).run w = .error e := by
  induction g with
  | nil => simp at fails
  | cons p ps ih =>
    obtain ⟨passed, reason⟩ := p
    have here : reason = e := same (passed, reason) (by simp)
    cases passed with
    | false => simp [checks, here]
    | true =>
      have later : ∃ p ∈ ps, p.1 = false := by
        obtain ⟨q, hq, hf⟩ := fails
        rcases List.mem_cons.1 hq with rfl | hq
        · simp at hf
        · exact ⟨q, hq, hf⟩
      rw [List.cons_append, checks_passed]
      exact ih (fun p hp => same p (List.mem_cons_of_mem _ hp)) later

/-- The native checks refuse every enrollment signed by an account that is not an issuer for the
wallet's primary alias domain, whatever ordinary metadata authority that account holds. -/
theorem wrong_issuer_refused (w : World State) (a d : AccountId) (v : String)
    (denied : (issuerDomain w.fam.retail d).any (isIssuer w.fam.retail w.authz a) = false) :
    (exec a d Account.enrollment v).run w = .error .policy := by
  let s := w.fam.retail
  let refusals : Guards :=
    [(s.codec.boolValue v == some true, .policy), (!s.retired (s.codec.accountDigest d), .policy),
     (a != d, .policy), (w.ledger.account d, .policy),
     ((s.labels d).bind Alias.domain |>.isSome, .policy), ((issuerDomain s d).isSome, .policy),
     (w.ledger.account a, .policy), ((issuerDomain s d).any (isIssuer s w.authz a), .policy)]
  let later : Guards :=
    (w.ledger.account d, .notFound) :: ((saved s d).decodable, .malformed) :: enrollChecks w d
  have parts : guards w a d Account.enrollment v =
      (true, .unauthorized) :: (refusals ++ later) := by
    simp [guards, Account.admission, Account.multisig, Account.enrollment, initGuards,
      issuerGuards, refusals, later, s]
  have refused : (checks (guards w a d Account.enrollment v)).run w = .error .policy := by
    rw [parts, checks_passed]
    exact checks_refuse refusals later w (by simp [refusals])
      ⟨((issuerDomain w.fam.retail d).any (isIssuer w.fam.retail w.authz a), .policy),
        by simp [refusals, s], denied⟩
  simp [exec, update, refused]

/-- The registration token for the wallet's primary alias domain is the only capability that the
admission and issuer guards of an enrollment ask for. -/
theorem issuer_token_authorized (w : World State) (a d : AccountId) (domain : Nat)
    (separate : a ≠ d) (existsA : w.ledger.account a = true) (existsD : w.ledger.account d = true)
    (primary : issuerDomain w.fam.retail d = some domain)
    (token : w.authz.direct a = [⟨"CanRegisterAccount", [domain]⟩]) :
    ∀ g ∈ Account.admission (project w) a d Account.enrollment true ++ issuerGuards w a d,
      g.1 = true := by
  have labelled : ((w.fam.retail.labels d).bind Alias.domain).isSome = true := by
    cases hl : w.fam.retail.labels d with
    | none => simp [issuerDomain, hl] at primary
    | some label =>
      cases hn : label.domain with
      | none => simp [issuerDomain, hl, hn] at primary
      | some name => simp [hn]
  have issuer : isIssuer w.fam.retail w.authz a domain = true := by simp [isIssuer, token]
  intro g hg
  rcases List.mem_append.1 hg with hg | hg
  · exact Account.issuer_enrollment_admitted (project w) a d g hg
  · simp only [issuerGuards, List.mem_cons, List.not_mem_nil, or_false] at hg
    rcases hg with rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
      first | exact labelled | simp [separate, existsA, existsD, primary, issuer]

/-- An issuer whose only capability is that token enrolls the wallet as soon as the remaining
native enrollment checks pass. No metadata permission is needed. -/
theorem issuer_token_enrolls (w : World State) (a d : AccountId) (domain : Nat) (v : String)
    (separate : a ≠ d) (existsA : w.ledger.account a = true) (existsD : w.ledger.account d = true)
    (primary : issuerDomain w.fam.retail d = some domain)
    (token : w.authz.direct a = [⟨"CanRegisterAccount", [domain]⟩])
    (enabled : (w.fam.retail.codec.boolValue v == some true) = true)
    (active : w.fam.retail.retired (w.fam.retail.codec.accountDigest d) = false)
    (readable : (saved w.fam.retail d).decodable = true)
    (remaining : ∀ g ∈ enrollChecks w d, g.1 = true) :
    (exec a d Account.enrollment v).run w = .ok ((), {w with fam := afterEnroll w d}) := by
  have allowed := issuer_token_authorized w a d domain separate existsA existsD primary token
  refine (ok_iff _ _ _ _ _ _).2 ⟨?_, by simp [successor]⟩
  intro g hg
  rw [guards, if_pos rfl] at hg
  rcases List.mem_append.1 hg with hg | hg
  · rcases List.mem_append.1 hg with hg | hg
    · exact allowed g (List.mem_append_left _ hg)
    · simp only [initGuards] at hg
      rcases List.mem_append.1 hg with hg | hg
      · rcases List.mem_append.1 hg with hg | hg
        · simp only [List.mem_cons, List.not_mem_nil, or_false] at hg
          rcases hg with rfl | rfl
          · exact enabled
          · simp [active]
        · exact allowed g (List.mem_append_right _ hg)
      · rw [List.mem_singleton] at hg
        subst hg
        exact readable
  · exact remaining g hg

def erase (a d : AccountId) (k : String) : Prog State Unit :=
  update (fun w => Account.ordinaryGuards (project w) a d k none)
    (fun w => {w.fam with base := Account.after w.fam.base d k none})

/-- The removal step is exactly the projected registered removal with the retail tables framed. -/
theorem erase_eq (a d k) (w w' : World State) : (erase a d k).run w = .ok ((),w') ↔
    (Account.remove a d k).run (project w) = .ok ((),project w') ∧ w'.fam.retail = w.fam.retail := by
  rw [Account.remove_ok]
  unfold erase
  rw [update_ok]
  constructor
  · rintro ⟨g, rfl⟩
    exact ⟨⟨g,rfl⟩,rfl⟩
  · rintro ⟨⟨g,hp⟩,hr⟩
    refine ⟨g,?_⟩
    cases w with | mk l z s =>
      cases w' with | mk l' z' s' =>
        cases s with | mk b t =>
          cases s' with | mk b' t' =>
            simp only [project, World.mk.injEq] at hp
            obtain ⟨rfl,rfl,rfl⟩ := hp
            cases hr
            rfl

inductive Step : World State → World State → Prop
  | set (a d k v) (h : (exec a d k v).run w = .ok ((),w')) : Step w w'
  | remove (a d k) (h : (erase a d k).run w = .ok ((),w')) : Step w w'

/-- Every pre-existing decodable enrollment record is retained in every account metadata history,
including repeated enrollment, ordinary writes, and removals. -/
theorem reachable_records {w w' : World State} (h : Reach Step w w') (key : Nat) (r : Record)
    (old : w.fam.retail.records key = .value r) : w'.fam.retail.records key = .value r := by
  induction h with
  | refl => exact old
  | next _ hs ih =>
    cases hs with
    | set a d k v ex => exact preserves_record a d k v ex key r ih
    | remove a d k ex => simpa [((erase_eq _ _ _ _ _).1 ex).2] using ih

end Iroha.Isi.Registry.Metadata.Retail
