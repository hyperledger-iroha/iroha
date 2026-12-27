"""Semantic composition controls with explicitly synthetic native result inputs.

These tests do not execute Iroha or qualify packet/economic measurements. The
separate owner suites exercise native process refusal and streamed replay.
"""
from __future__ import annotations


import copy
import math
import sys
from pathlib import Path
from unittest import mock
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import private_settlement_session_economics_test as fixture
import private_settlement_session_semantics as semantics

control, economics = fixture.control, fixture.economics


class SemanticControls(unittest.TestCase):
    def setUp(self):
        self.fixture = fixture.EconomicControls(); self.fixture.setUp(); self.addCleanup(self.fixture.tearDown)
        self.addCleanup(self.fixture.doCleanups)
        self.records, self.row, self.prepared = self.fixture.records, self.fixture.row, self.fixture.prepared
        self.request_raw = self.records.read(self.row['request']); self.request = control.decode(self.request_raw)
        self.ready = dict(self.fixture.ready, process_inventory=[])
        self.vector = self.fixture.result()
        self.result = {**{key: self.request[key] for key in ('version', 'protocol', 'request_id',
            'invocation_nonce', 'commit', 'participants')}, 'request_sha256': self.row['request']['sha256'],
            'mandatory_signed_rs16_da_rbc': True, 'authenticated_private_settlement_route_control': True,
            'signed_rs16_da_observations': semantics.runner.minimum_signed_rs16_da_observations(self.request['participants']),
            'process_inventory': [], 'payload': {
                'economic_vector_sha256': self.vector['economic_vector_sha256'],
                'primary_payment_count': self.request['participants'],
                'monetary_movement_count': self.request['participants']+1,
                'successful_leg_applications': self.request['participants'],
                'stages_ms': {stage: {'end_to_end': 10, 'restricted_upload_availability': 4}.get(stage, 1.25)
                              for stage in semantics.runner.benchmark_report.REQUIRED_PRIVATE_STAGES},
                'proof_bytes': 100, 'receipt_bytes': 200, 'storage_growth_bytes': 300,
                'finalized_receipt_observed': True, 'each_leg_applied_exactly_once': True,
                'partial_visible_observations': 0, 'partial_spendable_observations': 0}}
        self.owner = semantics.SessionSemantics(self.prepared, records=self.records,
            observations=mock.Mock(images={'worker': mock.Mock()}), packet_utility={'fixture': True},
            cwd=fixture.ROOT, deadline=lambda: 10**18, outer_timeout_ms=60000)

    def terminal(self, outcome=None, *, elapsed_ms=100):
        value = {key: self.result[key] for key in ('version', 'protocol', 'request_id', 'invocation_nonce',
                                                  'request_sha256', 'commit', 'participants')}
        value.update(elapsed_ms=elapsed_ms, outcome=outcome or {'kind': 'succeeded', 'result': self.result})
        raw = semantics.measurement_bytes(value)
        ref = self.records.publish(self.row['output_directory']+'/evidence/benchmark-protocol/rust-result.json', raw)
        return raw, ref

    def synthetic_verification(self):
        ref = self.records.publish(self.fixture.bound['output_path'], control.canonical(self.vector))
        receipt = self.records.publish(self.row['output_directory']+'/fixture-native-execution.json',
                                       control.canonical({'fixture_only': True}))
        return {'reference': ref, 'execution': receipt, 'result': self.vector}

    @staticmethod
    def synthetic_window(*, wallet_window_ns=100_999_999, handshake_ns=100_999_999):
        # Absolute monotonic times need not have a common origin with Rust.
        # Subtract the integer timestamps before converting to milliseconds.
        start_ns = 10**17
        boundaries = {'ready_received_ns': start_ns, 'baseline_published_ns': start_ns,
                      'begin_written_ns': start_ns + 1,
                      'finished_received_ns': start_ns + wallet_window_ns,
                      'packet_end_returned_ns': start_ns + wallet_window_ns,
                      'resources_finished_ns': start_ns + handshake_ns}
        return ({'cpu_time_ns': 1_000_000, 'sampled_peak_rss_bytes': 4096},
                {'window_ip_bytes': 125, 'counting_unit': 'ipv4_packet_bytes_including_ip_tcp_headers'},
                boundaries)

    def drive(self, *, elapsed_ms=100, **timing):
        limit_ns = (elapsed_ms + 1) * 1_000_000 - 1
        timing.setdefault('wallet_window_ns', limit_ns)
        timing.setdefault('handshake_ns', limit_ns)
        raw, ref = self.terminal(elapsed_ms=elapsed_ms)
        window = self.records.publish(self.row['output_directory']+'/measurement-window.json',
                                      control.canonical({'fixture_only': True}))
        verified = self.synthetic_verification()
        self.stack = []
        for patch in (mock.patch.object(economics, 'prepare_verification', return_value=self.fixture.bound),
                      mock.patch.object(economics, 'NativeVectorInvocation'),
                      mock.patch.object(self.owner, '_window', return_value=self.synthetic_window(**timing))):
            self.stack.append(patch.start()); self.addCleanup(patch.stop)
        self.stack[1].return_value.finish.return_value = verified
        refs = self.owner.materialize_terminal(raw, self.request_raw, native_ref=ref, measurement_window=window,
                                               ready=self.ready, attempt=self.row)
        sample = self.owner.completed[self.row['attempt_id']]['sample']
        sample_ref = self.records.publish(self.row['output_directory']+'/benchmark-sample.json', semantics.measurement_bytes(sample))
        validation = {**self.prepared['identity'], **{key: self.row[key] for key in control.ATTEMPT_FIELDS},
            'passed': True, 'validation_kind': 'accepted', 'response': refs['response'], 'sample': sample_ref}
        bound = {'rust_terminal': raw, 'response': self.records.read(refs['response']),
            'adapter_outcome': self.records.read(refs['adapter_outcome']),
            'sample': semantics.measurement_bytes(sample), 'validation': control.canonical(validation)}
        return bound, window, sample

    def test_native_payload_rejects_changed_economics_partial_state_and_types(self):
        semantics.native_payload(self.result, self.request, self.ready, self.vector)
        for key, value in [('monetary_movement_count', self.request['participants']),
                ('primary_payment_count', True), ('partial_visible_observations', False),
                ('partial_spendable_observations', 1), ('each_leg_applied_exactly_once', 1),
                ('finalized_receipt_observed', False), ('economic_vector_sha256', '9'*64),
                ('proof_bytes', 0), ('receipt_bytes', 0), ('storage_growth_bytes', -1)]:
            with self.subTest(key=key):
                changed = copy.deepcopy(self.result); changed['payload'][key] = value
                with self.assertRaises(control.SessionProtocolError):
                    semantics.native_payload(changed, self.request, self.ready, self.vector)

    def test_native_payload_rejects_stage_and_inventory_substitution(self):
        for mutate in (lambda x: x['payload']['stages_ms'].update(end_to_end=0),
                       lambda x: x['payload']['stages_ms'].update(proof_generation=11),
                       lambda x: x['payload']['stages_ms'].update(proof_generation=True),
                       lambda x: x['payload']['stages_ms'].update(proof_generation=float('nan')),
                       lambda x: x.update(signed_rs16_da_observations=1),
                       lambda x: x.update(mandatory_signed_rs16_da_rbc=False),
                       lambda x: x.update(process_inventory=[{'extra': True}])):
            changed = copy.deepcopy(self.result); mutate(changed)
            with self.assertRaises(control.SessionProtocolError):
                semantics.native_payload(changed, self.request, self.ready, self.vector)

    def test_private_stage_windows_allow_observer_overlap_but_reject_impossible_clocks(self):
        # Durable phases account for 6.25 ms of 10. The other 3.75 ms precede
        # durable availability, which the 4 ms independent upload observation covers.
        stages = self.result['payload']['stages_ms']
        stages.update(auditor_response=4, committee_verification=4)
        semantics.native_payload(self.result, self.request, self.ready, self.vector)
        for field, invalid in (('prepare', 6), ('proof_generation', 8),
                               ('restricted_upload_availability', 3), ('restricted_upload_availability', 9),
                               ('committee_verification', 7), ('auditor_response', 7),
                               ('global_finality', 0)):
            with self.subTest(field=field):
                changed = copy.deepcopy(self.result)
                changed['payload']['stages_ms'][field] = invalid
                with self.assertRaises(control.SessionProtocolError):
                    semantics.native_payload(changed, self.request, self.ready, self.vector)

    def test_transparent_profile_requires_zero_proof_and_same_reimbursement(self):
        request = copy.deepcopy(self.request); request['payload']['profile'] = 'transparent_control'
        result = copy.deepcopy(self.result)
        result['payload'].update(proof_bytes=0, stages_ms={'global_finality': 1, 'end_to_end': 2})
        semantics.native_payload(result, request, self.ready, self.vector)
        with self.assertRaises(control.SessionProtocolError):
            empty = copy.deepcopy(result)
            empty['payload']['stages_ms']['global_finality'] = 0
            semantics.native_payload(empty, request, self.ready, self.vector)
        result['payload']['monetary_movement_count'] -= 1
        with self.assertRaises(control.SessionProtocolError): semantics.native_payload(result, request, self.ready, self.vector)

    def test_serial_timing_must_fit_while_concurrent_observers_can_overlap(self):
        # The registered SDK timer brackets the entire operation. Availability
        # extends into Prepare, and auditors and proof reads overlap across legs.
        stages = self.result['payload']['stages_ms']
        self.assertGreater(sum(v for k, v in stages.items() if k != 'end_to_end'), stages['end_to_end'])
        semantics.native_payload(self.result, self.request, self.ready, self.vector)
        for name, value in (
                ('prepare_registration', 0), ('proof_generation', 6), ('commit', 6),
                ('restricted_upload_availability', 1), ('restricted_upload_availability', 9),
                ('auditor_response', 5.001), ('committee_verification', 5.001)):
            with self.subTest(stage=name, elapsed=value):
                altered = copy.deepcopy(self.result)
                altered['payload']['stages_ms'][name] = value
                with self.assertRaises(control.SessionProtocolError):
                    semantics.native_payload(altered, self.request, self.ready, self.vector)

    def test_journal_bounds_allow_independent_float_rounding(self):
        # The durable availability timestamp may equal either the proof
        # timestamp or the final promotion timestamp on a coarse clock.
        for proof, upload, total in ((5, 4, math.nextafter(10, 0)),
                                     (1.25, 3.75, math.nextafter(10, math.inf))):
            with self.subTest(proof=proof, upload=upload):
                self.result['payload']['stages_ms'].update(
                    proof_generation=proof, restricted_upload_availability=upload, end_to_end=total)
                semantics.native_payload(self.result, self.request, self.ready, self.vector)

    def test_terminal_cannot_finish_before_the_verified_receipt(self):
        with self.assertRaisesRegex(control.SessionProtocolError, 'native elapsed'):
            self.drive(elapsed_ms=9)
        self.assertFalse(self.owner.completed)

    def test_native_elapsed_reports_truncated_whole_milliseconds(self):
        self.result['payload']['stages_ms']['end_to_end'] = 10.125
        _, _, sample = self.drive(elapsed_ms=10)
        self.assertEqual(sample['stages_ms']['end_to_end'], 10.125)

    def test_wallet_duration_can_use_the_workers_last_fractional_millisecond(self):
        # Rust floors the enclosing duration to 100 ms. The measured wallet
        # interval can still end one nanosecond short of 101 ms.
        self.result['payload']['stages_ms'].update(end_to_end=100.999999, proof_generation=92)
        bound, window, sample = self.drive()
        self.owner.validate_acceptance(bound, self.row, window)
        self.assertEqual(sample['stages_ms']['end_to_end'], 100.999999)

    def test_wallet_duration_rejects_the_next_whole_worker_millisecond(self):
        self.result['payload']['stages_ms'].update(end_to_end=101, proof_generation=92)
        with self.assertRaisesRegex(control.SessionProtocolError, 'worker duration'):
            self.drive()
        self.assertFalse(self.owner.completed)

    def test_wallet_can_start_before_the_adapter_records_its_begin_write(self):
        self.result['payload']['stages_ms']['end_to_end'] = 10 + 8 * math.ulp(10.0)
        bound, window, _ = self.drive(wallet_window_ns=10_000_000)
        self.owner.validate_acceptance(bound, self.row, window)

    def test_adapter_rounding_allowance_stops_at_eight_units_in_the_last_place(self):
        self.result['payload']['stages_ms']['end_to_end'] = 10 + 9 * math.ulp(10.0)
        with self.assertRaisesRegex(control.SessionProtocolError, 'adapter measurement interval'):
            self.drive(wallet_window_ns=10_000_000)

    def test_wallet_cannot_outlast_the_observed_measurement_interval(self):
        with self.assertRaisesRegex(control.SessionProtocolError, 'adapter measurement interval'):
            self.drive(wallet_window_ns=9_999_999)
        self.assertFalse(self.owner.completed)

    def test_handshake_cannot_outlast_the_enclosing_worker(self):
        with self.assertRaisesRegex(control.SessionProtocolError, 'handshake exceeds'):
            self.drive(wallet_window_ns=10_000_000, handshake_ns=101_000_000)
        self.assertFalse(self.owner.completed)

    def test_failed_attempt_publishes_no_response_or_invented_exit(self):
        raw, ref = self.terminal({'kind': 'failed', 'stage': 'benchmark_worker', 'reason': 'execution_error'})
        with mock.patch.object(economics, 'NativeVectorInvocation') as native:
            result = self.owner.materialize_terminal(raw, self.request_raw, native_ref=ref, measurement_window=None,
                                                     ready=self.ready, attempt=self.row)
            native.assert_not_called()
        outcome = control.decode(self.records.read(result['adapter_outcome']))
        self.assertEqual(outcome['status'], 'failed'); self.assertIsNone(result['response'])
        self.assertNotIn('exit_code', outcome); self.assertFalse(self.owner.completed)

    def test_successful_composition_replays_before_accept_and_has_no_run_coordinate(self):
        bound, window, sample = self.drive()
        self.owner.validate_acceptance(bound, self.row, window)
        self.assertEqual(self.stack[2].call_count, 2)
        self.assertEqual(sample['cpu_seconds'], .001); self.assertEqual(sample['network_bytes'], 125)
        self.assertEqual(sample['throughput_bundles_per_second'], 100)
        self.assertEqual(sample['monetary_movement_count'], self.request['participants']+1)
        self.assertNotIn('run', sample); self.assertNotIn('exit_code', sample)

    def test_forged_sample_or_acceptance_rejects_before_continuation(self):
        bound, window, sample = self.drive()
        for key, value in [('network_bytes', 126), ('cpu_seconds', 0), ('monetary_movement_count', 1),
                           ('session_attempt_index', False), ('run', 0)]:
            with self.subTest(key=key):
                altered = dict(bound, sample=semantics.measurement_bytes(dict(sample, **{key: value})))
                with self.assertRaises(control.SessionProtocolError): self.owner.validate_acceptance(altered, self.row, window)
        validation = control.decode(bound['validation']); validation['passed'] = 1
        with self.assertRaises(control.SessionProtocolError):
            self.owner.validate_acceptance(dict(bound, validation=control.canonical(validation)), self.row, window)

    def test_changed_native_verification_cannot_be_accepted(self):
        bound, window, _ = self.drive()
        ref = self.owner.completed[self.row['attempt_id']]['verification']['execution']
        (self.records.path/ref['path']).write_bytes(b'{"changed":true}')
        with self.assertRaises(control.SessionProtocolError): self.owner.validate_acceptance(bound, self.row, window)

    def frozen_ready(self, height):
        """Retain a synthetic ready record with the real process-inventory shape."""
        request = self.prepared['request']
        inventory = [dict(role=role, dataspace_ordinal=dataspace,
            validator_ordinal=validator, pid=1000 + index, executable_sha256='f'*64,
            revision=request['commit'], health_observed=True)
            for index, (role, dataspace, validator) in enumerate(
                semantics.runner.expected_process_inventory_keys(request['participants']))]
        ready = {**self.prepared['identity'], 'network_id': '1'*64,
            'genesis_sha256': '2'*64, 'configuration_sha256': request['configuration_sha256'],
            'workload_manifest_sha256': request['workload_manifest_sha256'],
            'activated_height': height, 'process_inventory': inventory, 'worker_pid': 999,
            'network_ports': {'path': 'synthetic-network-ports.json', 'sha256': '3'*64, 'bytes': 1}}
        path = self.records.path/f"sessions/{ready['session_id']}/ready.json"
        path.write_bytes(control.canonical(ready))
        return ready

    def test_ready_accepts_positive_observed_heights_without_scheduled_floor(self):
        for height in (1, 4, 300, 301, control.MAX_U64):
            with self.subTest(height=height):
                ready = self.frozen_ready(height)
                self.owner.validate_ready(ready, self.prepared['request'])
                self.assertEqual(control.decode(self.records.read(self.owner.ready_ref)), ready)

    def test_ready_rejects_zero_noninteger_and_out_of_range_heights(self):
        ready = self.frozen_ready(4)
        for height in (0, -1, True, False, 4.0, '4', None, control.MAX_U64 + 1):
            with self.subTest(height=height), self.assertRaises(control.SessionProtocolError):
                self.owner.validate_ready(dict(ready, activated_height=height), self.prepared['request'])

    def test_immediate_ready_preserves_session_request_inventory_and_frozen_bytes(self):
        for field, replacement in (('session_id', '8'*64), ('session_invocation_nonce', '8'*64),
                ('configuration_sha256', '8'*64), ('workload_manifest_sha256', '8'*64),
                ('genesis_sha256', '0'*64), ('process_inventory', []), ('activated_height', 4)):
            ready = self.frozen_ready(1)
            with self.subTest(field=field), self.assertRaises((
                    control.SessionProtocolError, semantics.runner.RunnerError)):
                self.owner.validate_ready(dict(ready, **{field: replacement}), self.prepared['request'])
        ready = self.frozen_ready(1)
        request = dict(self.prepared['request'], session_invocation_nonce='8'*64)
        with self.assertRaises(control.SessionProtocolError): self.owner.validate_ready(ready, request)


if __name__ == '__main__':
    unittest.main()
