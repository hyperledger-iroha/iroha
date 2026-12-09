import Sumeragi.InputMachine

/-! Generated from the pinned rustc MIR by scripts/formal/sumeragi_input_ir.py. -/
namespace Sumeragi.InputMachine

def program : Code :=
  (.sampleClock (.readWake (.test .le .wake .sample (.ret .tick) (.pollLocal (.lock (.pollIngress (.unlock (.ret .absent)) (.unlock (.ret (.message .peer .payload))))) (.ret .local)))))

def handleProgram : List HandleOp := [.store, .reduce, .route]

end Sumeragi.InputMachine
