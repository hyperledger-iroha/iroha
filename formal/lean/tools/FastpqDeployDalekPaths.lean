import FastpqDeployDalekAbstract

/-! Compute both decompression exits and the comparison path with the
kernel. The simulation converts this one check into a result quantified
over all key bytes. -/
namespace Fastpq.Security.DeployDalekAbstract
set_option maxRecDepth 55000
set_option maxHeartbeats 5000000

theorem universal : valid = true := by decide +kernel

#print axioms universal
end Fastpq.Security.DeployDalekAbstract
