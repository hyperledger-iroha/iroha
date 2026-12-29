import FastpqSignatureInput

/-! Divisor criterion shared by the modulus certificate and Fermat proof. -/
namespace Fastpq.Security.GroupPrime

def Prime (p : Nat) : Prop := 1 < p ∧ ∀ d, d ∣ p → d = 1 ∨ d = p

end Fastpq.Security.GroupPrime
