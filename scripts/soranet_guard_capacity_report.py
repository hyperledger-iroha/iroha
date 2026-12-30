#!/usr/bin/env python3
"""Summarise SoraNet relay guard capacity metrics and suggest tuning hints."""

import argparse
import re
from dataclasses import dataclass
from pathlib import Path
from typing import Dict

METRIC_KEYS = {
    'success': 'soranet_handshake_success_total',
    'failure': 'soranet_handshake_failure_total',
    # The other reasons of `soranet_handshake_throttled_total` do not depend on the cooldown.
    'cooldown': 'soranet_handshake_throttled_cooldown_total',
    'remote_quota': 'soranet_handshake_throttled_remote_quota_total',
    'emergency': 'soranet_handshake_throttled_emergency_total',
    'capacity': 'soranet_handshake_capacity_reject_total',
}
VALID_MODES = ('entry', 'middle', 'exit')

PATTERN = re.compile(r'^(?P<name>[a-zA-Z0-9_]+)\{[^}]*mode="(?P<mode>[^"]+)"[^}]*\}\s+(?P<value>[0-9.]+)')

@dataclass
class Metrics:
    success: float = 0.0
    failure: float = 0.0
    cooldown: float = 0.0
    remote_quota: float = 0.0
    emergency: float = 0.0
    capacity: float = 0.0

    @property
    def total(self) -> float:
        return self.success + self.failure

    def summary(self) -> Dict[str, float]:
        return {
            'success': self.success,
            'failure': self.failure,
            'cooldown': self.cooldown,
            'remote_quota': self.remote_quota,
            'emergency': self.emergency,
            'capacity_reject': self.capacity,
        }


def parse_metrics(content: str, mode: str) -> Metrics:
    values: Dict[str, float] = {key: 0.0 for key in METRIC_KEYS}
    observed = set()
    for line in content.splitlines():
        match = PATTERN.match(line.strip())
        if not match:
            continue
        name = match.group('name')
        line_mode = match.group('mode')
        if line_mode != mode:
            continue
        for key, metric_name in METRIC_KEYS.items():
            if name == metric_name:
                values[key] = float(match.group('value'))
                observed.add(key)
                break
    missing = [METRIC_KEYS[key] for key in METRIC_KEYS if key not in observed]
    if missing:
        raise ValueError(
            f"metrics for mode {mode!r} are missing required series: {', '.join(missing)}"
        )
    return Metrics(**values)


def recommendation(metrics: Metrics, current_limit: int, current_cooldown: int) -> str:
    if current_limit <= 0:
        raise ValueError('current max_circuits_per_client must be greater than zero')
    if current_cooldown <= 0:
        raise ValueError('current handshake_cooldown_millis must be greater than zero')
    penalties = metrics.remote_quota + metrics.emergency
    if penalties > 0:
        # Only networks that fail too often meet a quota. Looser limits would help them.
        return (
            f"{penalties:.0f} handshakes met a quota or the emergency list, so this may be an "
            "attack; do not loosen any limit, and look at the audit log"
        )
    hints = []
    if metrics.capacity > 0:
        increment = max(1, int(current_limit * 0.25))
        hints.append(
            "clients found no room; if many share one address, increase "
            f"max_circuits_per_client by ~{increment} (current {current_limit}), but not if the "
            "relay reached max_active_circuits or held too many unfinished handshakes"
        )
    if metrics.cooldown > metrics.success * 0.05:
        if current_cooldown == 1:
            hints.append(
                "handshake_cooldown_millis is already at the minimum 1; "
                "investigate other throttling causes"
            )
        else:
            decrease = max(1, int(current_cooldown * 0.2))
            hints.append(
                f"reduce handshake_cooldown_millis by ~{decrease} (current {current_cooldown})"
            )
    if not hints:
        return "current settings look healthy; monitor periodically"
    return '; '.join(hints)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('metrics_file', type=Path, help='Path to text metrics output from the relay')
    parser.add_argument('--mode', choices=VALID_MODES, default='entry', help='Relay mode to analyse')
    parser.add_argument('--max-circuits', type=int, default=8, help='Current max_circuits_per_client setting')
    parser.add_argument('--handshake-cooldown', type=int, default=200, help='Current handshake_cooldown_millis setting')

    args = parser.parse_args()
    if args.max_circuits <= 0:
        parser.error('--max-circuits must be greater than zero')
    if args.handshake_cooldown <= 0:
        parser.error('--handshake-cooldown must be greater than zero')
    content = args.metrics_file.read_text(encoding='utf-8')
    try:
        metrics = parse_metrics(content, args.mode)
    except ValueError as error:
        parser.error(str(error))

    print(f"Mode: {args.mode}")
    for key, value in metrics.summary().items():
        print(f"  {key:<16} {value}")
    print()
    print('Suggestion: ' + recommendation(metrics, args.max_circuits, args.handshake_cooldown))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
