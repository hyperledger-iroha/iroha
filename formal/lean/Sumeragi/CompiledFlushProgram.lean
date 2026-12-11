import Sumeragi.CommitInstall

/-! Generated from the production rustc MIR by sumeragi_flush_mir.py. -/
namespace Sumeragi.CompiledFlush
open CommitInstall

inductive Head where
  | stop (reason : Stop) (pending : List Entry) (blocks : Store)
  | emit (action : Applied) (pending : List Entry) (blocks : Store)

/-- One normal iteration up to return or its loop back-edge. -/
def head (store : Store) (entries : List Entry) : Head :=
  match entries with
  | [] =>
    .stop .drained entries store
  | front :: _ =>
    match store front.blockHash with
    | none =>
      .stop .missing entries store
    | some body =>
      if body.height != front.height then
        .stop .inconsistent entries store
      else
        if body.parent.blockHash != front.parent.blockHash then
          .stop .inconsistent entries store
        else
          if body.parent.result != front.parent.result then
            .stop .inconsistent entries store
          else
            match entries with
            | [] =>
              .stop .missing entries store
            | entry :: tail =>
              match store entry.blockHash with
              | none =>
                .stop .missing tail store
              | some taken =>
                .emit ⟨taken,entry.qc⟩ tail (erase store entry.blockHash)

end Sumeragi.CompiledFlush
