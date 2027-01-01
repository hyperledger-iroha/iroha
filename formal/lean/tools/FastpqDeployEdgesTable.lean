import FastpqDeployEdgesDecode

/-! Exhaustive ordered transfers. Sites are zero-based instruction
indices. Destinations are byte addresses before sliding. -/
namespace Fastpq.Security.DeployEdges
set_option maxRecDepth 42000
set_option maxHeartbeats 5000000

def table : Region → List Edge
  | .verifier => [
    ⟨20,.cond 3 (DeployReloc.entry + 4*36)⟩,
    ⟨21,.compare true false 2 (DeployReloc.entry + 4*28)⟩,
    ⟨27,.compare true true 2 (DeployReloc.entry + 4*22)⟩,
    ⟨28,.compare true false 0 (DeployReloc.entry + 4*34)⟩,
    ⟨33,.compare true true 0 (DeployReloc.entry + 4*29)⟩,
    ⟨35,.jump (DeployReloc.entry + 4*51)⟩,
    ⟨37,.compare true false 0 (DeployReloc.entry + 4*45)⟩,
    ⟨44,.compare true true 0 (DeployReloc.entry + 4*39)⟩,
    ⟨49,.compare true true 2 (DeployReloc.entry + 4*45)⟩,
    ⟨51,.compare true false 0 (DeployReloc.entry + 4*5814)⟩,
    ⟨73,.call 0x10024e954⟩,
    ⟨77,.call 0x10024e954⟩,
    ⟨81,.call 0x10024e954⟩,
    ⟨111,.call 0x100259860⟩,
    ⟨119,.call 0x100259ad8⟩,
    ⟨134,.cond 3 (DeployReloc.entry + 4*196)⟩,
    ⟨167,.compare true false 1 (DeployReloc.entry + 4*193)⟩,
    ⟨192,.compare true true 1 (DeployReloc.entry + 4*168)⟩,
    ⟨195,.jump (DeployReloc.entry + 4*209)⟩,
    ⟨200,.compare true false 1 (DeployReloc.entry + 4*193)⟩,
    ⟨203,.cond 0 (DeployReloc.entry + 4*193)⟩,
    ⟨206,.cond 0 (DeployReloc.entry + 4*193)⟩,
    ⟨208,.jump (DeployReloc.entry + 4*193)⟩,
    ⟨416,.call (DeployReloc.entry + 4*2583)⟩,
    ⟨420,.call (DeployReloc.entry + 4*4011)⟩,
    ⟨423,.call (DeployReloc.entry + 4*2583)⟩,
    ⟨427,.call (DeployReloc.entry + 4*4011)⟩,
    ⟨430,.call (DeployReloc.entry + 4*2583)⟩,
    ⟨434,.call (DeployReloc.entry + 4*4011)⟩,
    ⟨437,.call (DeployReloc.entry + 4*2583)⟩,
    ⟨857,.call (DeployReloc.entry + 4*5020)⟩,
    ⟨861,.call (DeployReloc.entry + 4*3344)⟩,
    ⟨1327,.call (DeployReloc.entry + 4*3344)⟩,
    ⟨1331,.call (DeployReloc.entry + 4*5020)⟩,
    ⟨1334,.call (DeployReloc.entry + 4*3344)⟩,
    ⟨1337,.call (DeployReloc.entry + 4*2583)⟩,
    ⟨1341,.call (DeployReloc.entry + 4*4011)⟩,
    ⟨1342,.compare true true 19 (DeployReloc.entry + 4*858)⟩,
    ⟨1391,.jump (DeployReloc.entry + 4*1658)⟩,
    ⟨2268,.cond 1 (DeployReloc.entry + 4*1392)⟩,
    ⟨2582,.jump (DeployReloc.entry + 4*5791)⟩,
    ⟨3343,.ret⟩,
    ⟨4010,.ret⟩,
    ⟨5019,.ret⟩,
    ⟨5790,.ret⟩,
    ⟨5813,.jump (DeployReloc.entry + 4*5815)⟩,
    ⟨5821,.ret⟩]
  | .update => [
    ⟨11,.compare true false 8 (DeployReloc.updateEntry + 4*69)⟩,
    ⟨13,.compare true false 0 (DeployReloc.updateEntry + 4*83)⟩,
    ⟨20,.cond 3 (DeployReloc.updateEntry + 4*88)⟩,
    ⟨22,.cond 2 (DeployReloc.updateEntry + 4*88)⟩,
    ⟨27,.call 0x107c120ac⟩,
    ⟨32,.cond 1 (DeployReloc.updateEntry + 4*50)⟩,
    ⟨45,.call 0x100259ad8⟩,
    ⟨52,.cond 0 (DeployReloc.updateEntry + 4*61)⟩,
    ⟨56,.call 0x100259ad8⟩,
    ⟨64,.call 0x107c120ac⟩,
    ⟨68,.jump (DeployReloc.updateEntry + 4*77)⟩,
    ⟨69,.compare true false 20 (DeployReloc.updateEntry + 4*77)⟩,
    ⟨72,.call 0x100259ad8⟩,
    ⟨82,.ret⟩,
    ⟨86,.cond 1 (DeployReloc.updateEntry + 4*53)⟩,
    ⟨87,.jump (DeployReloc.updateEntry + 4*61)⟩,
    ⟨92,.call 0x107c01068⟩]

theorem pinned (r : Region) : census 0 r = some (table r) := by
  cases r <;> decide +kernel

theorem last_control (r : Region) : normal r.words[r.count-1]! = false := by
  cases r <;> decide +kernel

#print axioms pinned
#print axioms last_control
end Fastpq.Security.DeployEdges
