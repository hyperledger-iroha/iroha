"""Check a campaign registration using the native SDK and the verified genesis-prefix checkpoint."""
import json
from pathlib import Path
import sys

from iroha_python import NetworkId, verify_scheduled_trigger_execution_v1

root = Path(sys.argv[1])
expected = json.loads((root / "expected.json").read_text())
trigger = expected["trigger"]
witness_json = (root / 'witness.json').read_text()
witness = json.loads(witness_json)
selection_id = expected["selection"]
cuts = [witness['runtime_proof'], *witness['continuation_proofs']]
if len(cuts) != expected['end'] - expected['registration'] + 1 or len(cuts) < 2:
    raise ValueError('lifecycle witness interval differs from the registered operation')
if any(cut['execution_selection'] != selection_id or cut['post_selection'] != selection_id for cut in cuts):
    raise ValueError('lifecycle witness did not keep the expected selection across both cuts')
result = verify_scheduled_trigger_execution_v1(
    (root / 'registration.wire').read_bytes(), trigger,
    native_finality_proof_chain_json=(root / 'proofs.json').read_text(),
    expected_network_id=NetworkId.parse(expected["network"]), expected_chain=expected["chain"],
    trusted_checkpoint=(root / 'checkpoint.nrt').read_bytes(),
    expected_chain_discriminant=expected["discriminant"],
    lifecycle_activation_json=witness_json,
    lifecycle_activation_policy_json=(root / 'activation.json').read_text(),
)
if result['terminal'] != 'applied' or len(result['outcomes']) != 1 or result['outcomes'][0]['result_ok'] is not True:
    raise ValueError(f'unexpected certified trigger outcome {result}')
print(f"PYTHON_LIFECYCLE_OK trigger={trigger} terminal=applied attempts=1")
