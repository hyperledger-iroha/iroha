import Iroha.Isi.Privacy.Bridge

/-! The complete numeric bridge preserves the funded-turnstile equation across fee
settlements, subject/issuer controls, principal movements and transcript staging. -/
namespace Iroha.Isi.Privacy.Bridge
open Iroha.Isi.Asset

private def HasEffect (p : Prog State α) (f : Reserve.State → Reserve.State) : Prop :=
  ∀ {w w' : World State} {a}, p.run w = .ok (a,w') → w'.fam.reserve = f w.fam.reserve

private theorem pre {p : Prog State α} {k : α → Prog State β} (hp : HasEffect p id)
    (hk : ∀ a, HasEffect (k a) f) : HasEffect (p >>= k) f := by
  intro w w' b h
  obtain ⟨x,mid,hp',hk'⟩ := bind_ok_iff.mp h
  rw [hk _ hk',hp hp']; rfl

private theorem post {p : Prog State α} {k : α → Prog State β} (hp : HasEffect p f)
    (hk : ∀ a, HasEffect (k a) id) : HasEffect (p >>= k) f := by
  intro w w' b h
  obtain ⟨x,mid,hp',hk'⟩ := bind_ok_iff.mp h
  exact (hk _ hk').trans (hp hp')

private theorem lifted_framed (p : Prog Numeric.State α) : HasEffect (p.lift assetLens) id := by
  intro w w' a h
  rw [Prog.run_lift] at h
  split at h
  · contradiction
  · cases h; rfl

private theorem read_framed (r : World State → Except Err α) : HasEffect (read r) id := by
  intro w w' a h
  obtain ⟨_,rfl⟩ := readResult_ok.mp h
  rfl

private theorem pure_framed (x : α) : HasEffect (pure x) id := by
  intro w w' a h; cases h; rfl

private theorem req_framed (b : Bool) (e : Err) : HasEffect (require b e) id := by
  intro w w' a h; obtain ⟨_,rfl⟩ := require_ok_iff.mp h; rfl

private theorem view_framed : HasEffect (view : Prog State (World State)) id := by
  intro w w' a h; cases h; rfl

private theorem checks_framed (gs : List (Bool × Err)) : HasEffect (checkAll gs) id := by
  intro w w' a h; obtain ⟨_,rfl⟩ := (checkAll_ok ..).mp h; rfl

private theorem move_framed (s d : AssetKey) (q : Nat) : HasEffect (move s d q) id := by
  intro w w' a h
  obtain ⟨l,_,rfl⟩ := move_ok_iff.mp h; rfl

private theorem prepare_framed (hash a d t) : HasEffect (prepare hash a d t) id := by
  unfold prepare
  apply pre (read_framed _)
  rintro ⟨b,ctrl⟩
  exact pre (lifted_framed _) fun _ => pre (lifted_framed _) fun _ =>
    pre (read_framed _) fun _ => pre (read_framed _) fun _ => pure_framed _

private theorem consume_updates (hash t p) : HasEffect (consume hash t p) (Reserve.after hash t) := by
  unfold consume
  apply pre (read_framed _)
  intro u
  have observed : HasEffect (observePayment t p) id := by
    unfold observePayment
    split <;> first | exact lifted_framed _ | exact pure_framed _
  apply pre observed
  all_goals
    intro u
    apply pre (lifted_framed _); intro u
    apply pre (lifted_framed _); intro u
    apply pre (read_framed _); intro u
    apply pre view_framed; intro w
    apply pre (req_framed _ _); intro u
    apply pre (checks_framed _); intro u
    apply pre (read_framed _); intro rows
    apply pre (move_framed _ _ _); intro u
    apply post
    · intro before after a h
      obtain rfl := modifyFam_ok_iff.mp h
      rfl
    · intro u
      exact pre (lifted_framed _) fun _ => pre (lifted_framed _) fun _ => lifted_framed _

theorem reserve_successor {hash : AssetKey → Option Nat} (h : (exec hash a d t).run w = .ok ((),w')) :
    w'.fam.reserve = Reserve.after hash t w.fam.reserve := by
  obtain ⟨p,i,mid,hp,flushed,reserved,occ,m,_,_,hb,rfl⟩ := (success ..).mp h
  change m.fam.reserve = _
  rw [consume_updates hash t p hb]
  change Reserve.after hash t mid.fam.reserve = _
  rw [prepare_framed hash a d t hp]
  rfl

private theorem consume_capacity {hash : AssetKey → Option Nat} {t p w w'}
    (h : (consume hash t p).run w = .ok ((),w')) :
    (Reserve.allowance t ((Reserve.original w.fam.reserve hash t).getD 0)).isSome := by
  unfold consume at h
  obtain ⟨_,m1,h1,rest1⟩ := bind_ok_iff.mp h
  obtain ⟨_,m2,h2,rest2⟩ := bind_ok_iff.mp rest1
  obtain ⟨_,m3,h3,rest3⟩ := bind_ok_iff.mp rest2
  obtain ⟨_,m4,h4,rest4⟩ := bind_ok_iff.mp rest3
  obtain ⟨_,m5,h5,rest5⟩ := bind_ok_iff.mp rest4
  obtain ⟨v,m6,h6,rest6⟩ := bind_ok_iff.mp rest5
  obtain ⟨_,m7,h7,rest7⟩ := bind_ok_iff.mp rest6
  obtain ⟨_,_,h8,_⟩ := bind_ok_iff.mp rest7
  have eqv : v = m5 := (view_ok_iff.mp h6).1
  subst v
  have observed : HasEffect (observePayment t p) id := by
    unfold observePayment
    split <;> first | exact lifted_framed _ | exact pure_framed _
  have bound := ((checkAll_ok ..).mp h8).1
    ((Reserve.allowance t ((Reserve.original m5.fam.reserve hash t).getD 0)).isSome,.arithmetic)
    (by simp [Reserve.checks])
  simpa only [read_framed _ h5,lifted_framed _ h4,lifted_framed _ h3,
    observed h2,read_framed _ h1,id] using bound

theorem funded_guard {hash : AssetKey → Option Nat} (h : (exec hash a d t).run w = .ok ((),w')) :
    (Reserve.allowance t ((Reserve.original w.fam.reserve hash t).getD 0)).isSome := by
  obtain ⟨p,i,mid,hp,_,_,_,_,_,_,hb,_⟩ := (success ..).mp h
  have cap := consume_capacity hb
  change (Reserve.allowance t ((Reserve.original mid.fam.reserve hash t).getD 0)).isSome at cap
  simpa only [prepare_framed hash a d t hp,id] using cap

theorem turnstile {hash : AssetKey → Option Nat} (h : (exec hash a d t).run w = .ok ((),w')) :
    let before := (Reserve.original w.fam.reserve hash t).getD 0
    let after := (Reserve.original w'.fam.reserve hash t).getD 0
    after + Reserve.debited t = before + Reserve.credited t := by
  have cap := funded_guard h
  obtain ⟨q,hq⟩ := Option.isSome_iff_exists.mp cap
  have successor := reserve_successor h
  simp only [successor,Reserve.original,Reserve.after,putRow,if_true,Option.map_some,
    Option.getD_some] at *
  cases dir : t.direction with
  | deposit =>
    have sum := (checkedAdd_eq_some.mp (by simpa [Reserve.allowance,dir] using hq)).2
    simp [Reserve.credited,Reserve.debited,dir,hq,sum]
  | withdraw =>
    obtain ⟨le,_,diff⟩ := checkedSub_eq_some.mp (by simpa [Reserve.allowance,dir] using hq)
    simp [Reserve.credited,Reserve.debited,dir,hq,diff]
    omega

end Iroha.Isi.Privacy.Bridge
