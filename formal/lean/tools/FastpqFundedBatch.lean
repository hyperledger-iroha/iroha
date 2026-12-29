import FastpqFundedExecution

/-! The indexed allocator carries its own map, root and free list from
one sorted key to the next. Its answers, retained prefix on refusal
and total charges agree with the table used for the signed transfer. -/
namespace Fastpq.Security.FundedBatch
open NoritoProof (Bytes)
open FundedTree
open FundedArena (Arena Edits)
open FundedStorage (Holds)
open FundedIndexed (Changed)
open FundedCharge (Halt)
open FundedWalk (State Models record)
open FundedDictionary (ordered)
open FundedStatement (keys)
set_option maxHeartbeats 2000000
set_option maxRecDepth 8192

structure Result where
  arena : Arena
  path : Bytes → Option Nat
  steps : Nat
  halt : Option Halt

def run (cap : Nat) (a : Arena) (path : Bytes → Option Nat) (steps : Nat) :
    List Bytes → Option Result
  | [] => some ⟨a,path,steps,none⟩
  | k :: ks =>
    match FundedExecution.attempt a (FundedLeaf.base k).toNat cap steps with
    | none => none
    | some (.error e) => some ⟨a,path,e.steps,some e⟩
    | some (.ok (p,z,b)) => run cap b (fun x => if x = k then some p else path x) z ks

def outcome (s : State) : Option Halt → Except FundedWalk.Failure State
  | none => .ok s
  | some h => .error ⟨s,h⟩

def total (steps : Nat) : Option Halt → Nat
  | none => steps
  | some h => h.steps

variable {a b : Arena} {s u : State} {tab : FundedIntervals.Table} {stop : Option Halt}
  {ks : List Bytes} {spent count cap : Nat}

theorem simulated (h : Holds a s.tree) (size : a.backing.capacity = count)
    (m : Models s tab) (unique : ks.Nodup) (new : ∀ k ∈ ks, tab.path k = none)
    (pop : (items s.tree).length ≤ spent) (room : spent + ks.length ≤ count)
    (width : count < 2^64)
    (model : FundedWalk.run count cap s ks = some (outcome u stop)) :
    ∃ b, run cap a s.path s.steps ks = some ⟨b,u.path,total u.steps stop,stop⟩ ∧
      Changed a b u.tree := by
  induction ks generalizing s a tab spent with
  | nil =>
    rw [FundedWalk.run] at model
    cases stop <;> cases model
    exact ⟨a,rfl,h,rfl,fun seq => seq⟩
  | cons k ks ih =>
    obtain ⟨absent,tail⟩ := List.nodup_cons.mp unique
    rw [List.length_cons] at room
    have agree := FundedWalk.step m (new k (by simp)) pop (show spent < count by omega)
      width (FundedLeaf.base k) cap
    have physical := FundedExecution.step h m.covers m.valid (FundedLeaf.base k) cap s.steps
    rw [size] at physical
    rw [FundedWalk.run] at model
    rw [run]
    cases choice : FundedWalk.attempt s.tree (FundedLeaf.base k).toNat count cap s.steps with
    | none => rw [choice] at model; contradiction
    | some result =>
      cases result with
      | error e =>
        rw [choice] at model physical
        change FundedExecution.attempt _ _ _ _ = some (.error e) at physical
        rw [physical]
        cases stop <;> cases model
        exact ⟨a,rfl,h,rfl,fun seq => seq⟩
      | ok r =>
        obtain ⟨p,z,t⟩ := r
        rw [choice] at model physical agree
        obtain ⟨b,step,ch⟩ := physical
        rw [step]
        cases g : FundedCharge.attempt tab k (FundedLeaf.base k) count cap with
        | error e => rw [g] at agree; contradiction
        | ok v =>
          rw [g] at agree
          obtain ⟨next,bound,stable⟩ := agree
          have unused : ∀ j ∈ ks, v.path j = none := by
            intro j hj
            have ne : j ≠ k := fun eq => absent (eq ▸ hj)
            rw [stable j ne,m.path,new j (by simp [hj])]
          obtain ⟨c,rest,last⟩ := ih (spent := spent+1) (s := record s k p z t)
            ch.holds (by rw [ch.backing,size]) next tail unused bound (by omega) model
          exact ⟨c,rest,last.holds,last.backing.trans ch.backing,
            fun seq => last.edits (ch.edits seq)⟩

structure Retained (a b : Arena) (budget credits rem count : Nat) (t : Tree) : Prop where
  holds : Holds b t
  edits : Edits a b
  pool : b.backing.pool = budget
  address : b.backing.address = a.backing.address
  paid : b.backing.held + rem = credits
  bound : b.live ≤ count
  free : ∃ fs, FundedArena.follow b.nodes b.nodes.length b.free = some fs ∧ FundedArena.Valid b fs

variable {budget pool credits rem : Nat} {addr : Option Nat} {rows : List Bytes}

theorem replay (hold : FundedArena.reserve budget pool (ordered rows).length credits addr = .ready a rem)
    (width : (ordered rows).length ≤ 2^32)
    (model : FundedWalk.run (ordered rows).length cap FundedWalk.empty (ordered rows) =
      some (outcome u stop)) :
    ∃ b, run cap a (fun _ => none) 0 (ordered rows) = some ⟨b,u.path,total u.steps stop,stop⟩ ∧
      Retained a b budget credits rem (ordered rows).length u.tree := by
  have size := (FundedArena.prepaid hold).2.2.1
  obtain ⟨b,done,ch⟩ := simulated (spent := 0) (FundedStorage.initial hold) size
    FundedWalk.initial (FundedWalk.distinct _) (fun _ _ => rfl) (Nat.le_refl 0)
    (by simp [FundedDictionary.ordered]) (by omega) model
  have edits := ch.edits (.nil a)
  obtain ⟨own,same,paid,live,free⟩ := FundedArena.custody hold edits
  exact ⟨b,done,ch.holds,edits,own,same,paid,live,free⟩

theorem allocated {c x o} (made : FundedRuntime.Allocated c x o)
    (hold : FundedArena.reserve budget pool (ordered (keys c x)).length credits addr = .ready a rem) :
    let ks := ordered (keys c x)
    ∃ b t, run c.maxSteps a (fun _ => none) 0 ks = some ⟨b,o.table.path,o.table.steps,none⟩ ∧
      Retained a b budget credits rem ks.length t ∧ Covers t o.table ∧ o.table.steps ≤ 4 * ks.length := by
  obtain ⟨bound,_,s,walk,m,steps⟩ := made
  obtain ⟨b,done,owned⟩ := replay (u := s) (stop := none) hold bound walk
  rw [total,m.path,m.steps] at done
  exact ⟨b,s.tree,done,owned,m.covers,m.steps ▸ steps⟩

theorem refused {ref : FundedCharge.Refusal} (hold : FundedArena.reserve budget pool (ordered rows).length credits addr = .ready a rem)
    (width : (ordered rows).length ≤ 2^32)
    (failed : FundedCharge.run (ordered rows).length cap FundedIntervals.empty (ordered rows) =
      .error ref) :
    let ks := ordered rows
    ∃ b t, run cap a (fun _ => none) 0 ks =
      some ⟨b,ref.committed.path,cap+1,some ⟨.limit,cap+1⟩⟩ ∧
      Retained a b budget credits rem ks.length t ∧ Covers t ref.committed ∧ cap < 4 * ks.length := by
  have matchRun := FundedWalk.all rows cap (by omega)
  dsimp only at matchRun
  rw [failed] at matchRun
  obtain ⟨cost,small⟩ := FundedWindow.limit width failed
  cases walk : FundedWalk.run (ordered rows).length cap FundedWalk.empty (ordered rows) with
  | none => rw [walk] at matchRun; contradiction
  | some result =>
    rw [walk] at matchRun
    cases result with
    | ok _ => contradiction
    | error e =>
      obtain ⟨halt,m⟩ := matchRun
      obtain ⟨b,done,owned⟩ := replay (u := e.committed) (stop := some e.halt) hold width walk
      rw [halt,cost,total,m.path] at done
      exact ⟨b,e.committed.tree,done,owned,m.covers,small⟩

end Fastpq.Security.FundedBatch
