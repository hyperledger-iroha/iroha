import FastpqDispatchFeeMir

/-! The projection rows consumed by the fee-input evaluator. -/
open Fastpq.Security.DispatchFeeMir

#eval IO.println (String.intercalate "\n" ((before ++ [yieldRow] ++ after).map Row.render))
