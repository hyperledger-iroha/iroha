import FastpqGroupText
import FastpqAffineLink

/-! Relocate the two references to the fixed-base table in the inline
double-scalar operation. Each PAGE21 patch uses the address of its own
instruction. PAGEOFF12 applies to ADD X14,X14,#imm. The object carries
the same unresolved symbol index 79 at both sites. -/
namespace Fastpq.Security.GroupReloc
open GroupText
set_option maxRecDepth 16384
set_option maxHeartbeats 3600000

def relocate (code : List (List Nat)) (record : Nat × Nat) : Option (List (List Nat)) := do
  guard (record.1 ≥ source ∧ record.1 % 4 = 0 ∧ record.2 % 2^24 = 79)
  let i := (record.1-source)/4
  let part ← code[i/64]?
  let w ← part[i%64]?
  let put := fun u => code.set (i/64) (part.set (i%64) u)
  if record.2/2^24 = 0x3d then
    let page := (entry+4*i)/4096
    let delta := table/4096-page
    guard (w = 0x9000000e ∧ page ≤ table/4096 ∧ delta < 2^20)
    return put (w + delta%4*2^29 + delta/4*32)
  guard (record.2/2^24 = 0x4c ∧ w = 0x910001ce)
  return put (w + table%4096*1024)

theorem relocated : records.foldlM relocate object = some parts := by rfl

theorem sizes : text.length = 5546 ∧ exitCode.length = 31 ∧
    constants.length = 96 ∧ entry = ScalarLink.entry+980 ∧
    source = ScalarLink.source+980 ∧ entry+4*5546 = 0x100e99c78 ∧
    entry+4*(5546+31) = 0x100e99cf4 := by decide +kernel

theorem widths : (∀ w ∈ text, w < 2^32) ∧ (∀ w ∈ exitCode, w < 2^32) ∧
    (∀ w ∈ constants, w < 2^64) := by
  have ok : parts.all (fun part => part.all (fun w => decide (w < 2^32))) = true := by
    decide +kernel
  refine ⟨?_,by decide +kernel,by decide +kernel⟩
  intro w hw
  obtain ⟨part,hp,mem⟩ := List.mem_flatten.mp hw
  exact of_decide_eq_true (List.all_eq_true.mp (List.all_eq_true.mp ok part hp) w mem)

theorem sites :
    text[196]? = some 0x900037ee ∧ text[197]? = some 0x912601ce ∧
    text[625]? = some 0x900037ee ∧ text[626]? = some 0x912601ce := by decide +kernel

theorem resolved {slide : Nat} (v : ScalarLink.Valid slide) :
    ScalarLink.address (slide+entry+4*196) 0x900037ee 0x912601ce = slide+table ∧
    ScalarLink.address (slide+entry+4*625) 0x900037ee 0x912601ce = slide+table ∧
    slide+table+768 ≤ 2^64 := by
  change (slide+entry+4*196)/4096*4096 + 1788*4096 + 2432 = slide+table ∧
    (slide+entry+4*625)/4096*4096 + 1788*4096 + 2432 = slide+table ∧ _
  unfold ScalarLink.Valid ScalarLink.base ScalarLink.span at v
  unfold entry table
  omega

end Fastpq.Security.GroupReloc
