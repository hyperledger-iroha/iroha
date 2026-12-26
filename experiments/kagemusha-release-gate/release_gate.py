#!/usr/bin/env python3
"""
release_gate.py - evidence gate for a multi-kind recursive tape compiler.

Reads one JSON evidence bundle and decides, gate by gate, whether the
evidence supports a fixed point, a size fit and an error budget.  It works
on recorded hashes and outcomes only: it does not run a prover, verify
proofs or check signatures, and it never authorises production.

Gates
  determinism            same input tape tuple, different randomness -> same
                         tapes
  fixed point            three identical consecutive tape tuples inside the
                         round cap; any cycle or per-tape recurrence fails
  lineage                every parent comes from exactly the previous round;
                         no proof object is used twice
  closing run            a fresh chain proved only under the final tapes,
                         verified from the manifest, recompiling to the same
                         tapes
  substitution controls  tape, parent and captured-object substitution, each
                         failing at its pre-registered check
  size fit               every required object type measured under a stated
                         cap, with an analytic worst case
  error budget           slices sum to the target; every required term has a
                         slice and stays inside it
  owner inputs           selections only the authority can supply; reported,
                         never inferred
  candidate              one named source revision and final program bundle,
                         with every recorded source digest checked and every
                         bound measurement naming that bundle

Each gate ends PASS, FAIL or INCOMPLETE (evidence missing).  Items accepted
on someone's statement rather than checked here are listed as ATTESTED.
Only a bundle declaring "synthetic": false counts as real evidence.  Any
other bundle, including one without the flag, is never reported as a
verified fixed point, whatever its gates say: its candidate gate is
INCOMPLETE (or FAIL for a non-boolean flag), so it can never exit 0, and its
JSON report carries "fixed_point_verified": false and "release_eligible":
false.  "fixed_point_consistent" reports whether the
recorded fixed-point gates agree, without saying anything about real tapes;
"fixed_point_verified" also needs a passing candidate gate.

Exit code: 0 every gate passes, 1 at least one gate failed, 2 evidence missing.
Exit code 0 is still not an authorisation (see "Production" below).

Usage:  python3 release_gate.py evidence.json [--json]
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import sys
from dataclasses import asdict, dataclass, field

PASS, FAIL, INCOMPLETE = "PASS", "FAIL", "INCOMPLETE"

DEFAULT_KINDS = ["Bootstrap", "LoadControl", "Send", "Receive", "ArchiveSent"]
DEFAULT_SIDES = ["primary", "secondary"]
# Parent roles each kind must present.  This is an assumption read off the
# design description; override it with "parent_roles" in the bundle.
DEFAULT_PARENT_ROLES = {
    "Bootstrap": [],
    "LoadControl": ["own"],
    "Send": ["own"],
    "Receive": ["own", "incoming"],
    "ArchiveSent": ["own", "incoming"],
}
DEFAULT_CAP = 12
DEFAULT_DECISIONS = 4
CONFIRMATIONS = 3  # identical consecutive tuples needed to accept a fixed point
# Objects a five-kind release must size, and the error terms its budget must
# carry (the planning allocation in research/CONTROL-SOUNDNESS.md).  Leaving
# one out never improves a result: it is reported as missing.
REQUIRED_SIZE_TYPES = ("payment_peer", "payment_envelope",
                       "receive_status_peer", "later_send_status_peer")
REQUIRED_BUDGET_TERMS = ("algebraic", "fiat_shamir_extraction",
                         "dl_generator_binding", "application_hashes",
                         "certificate_signatures", "capacity_collisions")
EPS = 1e-9


@dataclass
class Gate:
    name: str
    status: str = PASS
    failures: list = field(default_factory=list)
    missing: list = field(default_factory=list)
    attested: list = field(default_factory=list)
    notes: list = field(default_factory=list)

    def fail(self, msg: str) -> None:
        self.failures.append(msg)
        self.status = FAIL

    def gap(self, msg: str) -> None:
        self.missing.append(msg)
        if self.status == PASS:
            self.status = INCOMPLETE

    def attest(self, msg: str) -> None:
        self.attested.append(msg)

    def note(self, msg: str) -> None:
        self.notes.append(msg)


# ---------------------------------------------------------------- helpers

def tape_keys(kinds, sides):
    return [f"{k}/{s}" for k in kinds for s in sides]


def tuple_digest(tapes, keys):
    """Digest of the whole tape tuple in a fixed order."""
    body = "\n".join(f"{k}={tapes[k]}" for k in keys)
    return hashlib.sha256(body.encode("utf-8")).hexdigest()


def tapes_problem(tapes, keys):
    """Return a description of what is wrong with a tape mapping, or None."""
    if not isinstance(tapes, dict):
        return "tape hashes are missing"
    missing = [k for k in keys if not tapes.get(k)]
    extra = [k for k in tapes if k not in keys]
    if missing:
        return "no hash for " + ", ".join(missing)
    if extra:
        return "unexpected tape " + ", ".join(extra)
    return None


def diff_keys(a, b, keys):
    return [k for k in keys if a.get(k) != b.get(k)]


def short(h):
    s = str(h)
    return s if len(s) <= 12 else s[:12] + "..."


def log2_sum(xs):
    """log2 of the sum of 2**x over xs."""
    xs = [x for x in xs if x is not None]
    if not xs:
        return None
    m = max(xs)
    return m + math.log2(sum(2.0 ** (x - m) for x in xs))


def dag_depths(by_id):
    """Depth of every proof in a parent graph, or None if it has a loop."""
    parents = {
        pid: {x.get("id") for x in (p.get("parents") or []) if x.get("id") in by_id}
        for pid, p in by_id.items()
    }
    children = {pid: [] for pid in by_id}
    pending = {}
    for pid, ps in parents.items():
        pending[pid] = len(ps)
        for q in ps:
            children[q].append(pid)
    depth = {pid: 0 for pid in by_id}
    queue = [pid for pid, n in pending.items() if n == 0]
    done = 0
    while queue:
        q = queue.pop()
        done += 1
        for c in children[q]:
            depth[c] = max(depth[c], depth[q] + 1)
            pending[c] -= 1
            if pending[c] == 0:
                queue.append(c)
    return depth if done == len(by_id) else None


# ------------------------------------------------------------ determinism

def check_determinism(det, keys):
    g = Gate("determinism")
    runs = (det or {}).get("runs") or []
    if len(runs) < 2:
        g.gap("needs at least two runs from the same input tapes with "
              "different randomness and wallet data")
        return g
    seeds = [r.get("seed") for r in runs]
    if None in seeds or len(set(seeds)) != len(seeds):
        g.fail("runs do not declare distinct randomness and wallet seeds")
    starts = [r.get("input_tuple_digest") for r in runs]
    named = {x for x in starts if _is_hex(x, 64)}
    if len(named) > 1:
        g.fail("runs start from different input tape tuples, so equal "
               "outputs say nothing about determinism")
    if len(named) < len(set(starts)) or any(not _is_hex(x, 64)
                                            for x in starts):
        g.gap("each run must name the digest of the input tape tuple it "
              "started from")
    for r in runs:
        problem = tapes_problem(r.get("output_tapes"), keys)
        if problem:
            g.fail(f"run {r.get('seed')!r}: {problem}")
    if g.status == FAIL:
        return g
    first = runs[0]
    for r in runs[1:]:
        d = diff_keys(first["output_tapes"], r["output_tapes"], keys)
        if d:
            g.fail(f"runs {first['seed']!r} and {r['seed']!r} produce different "
                   f"tapes ({', '.join(d)}): the tapes depend on the witness, so "
                   "neither a fixed point nor a cycle is well defined")
    sets = [set(r.get("proof_ids") or []) for r in runs]
    if any(not s for s in sets):
        g.gap("each run must list the proof objects it produced")
    else:
        for i in range(len(sets)):
            for j in range(i + 1, len(sets)):
                shared = sets[i] & sets[j]
                if shared:
                    g.fail(f"runs {seeds[i]!r} and {seeds[j]!r} share "
                           f"{len(shared)} proof object(s): they did not use "
                           "independent randomness")
    return g


# ------------------------------------------------------------ fixed point

def analyze_rounds(rounds, keys, cap=DEFAULT_CAP, predicted=None):
    """Classify the round history.

    Returns (gate, result).  result["outcome"] is one of fixed_point, cycle,
    unstable, unconfirmed, not_converged, invalid or none.
    """
    g = Gate("fixed point")
    res = {"outcome": "none", "round": None, "digest": None, "tapes": None}
    if not rounds:
        g.gap("no compile rounds recorded")
        return g, res
    idx = [r.get("round") for r in rounds]
    if any(not isinstance(i, int) for i in idx) or \
            idx != list(range(idx[0], idx[0] + len(idx))):
        g.fail("round indices must be consecutive integers in order")
        res["outcome"] = "invalid"
        return g, res
    for r in rounds:
        problem = tapes_problem(r.get("tapes"), keys)
        if problem:
            g.fail(f"round {r['round']}: {problem}")
    if g.status == FAIL:
        res["outcome"] = "invalid"
        return g, res

    digests = [tuple_digest(r["tapes"], keys) for r in rounds]
    n = len(rounds)

    for i in range(1, n):
        if digests[i] == digests[i - 1]:
            continue
        if i >= 2 and digests[i - 1] == digests[i - 2]:
            g.fail(f"tuple changed at round {idx[i]} after being stable at "
                   f"rounds {idx[i - 2]}-{idx[i - 1]}: the round map is not "
                   "deterministic or carries hidden state")
            res.update(outcome="unstable", round=idx[i])
            return g, res
        for s in range(i - 2, -1, -1):
            if digests[s] == digests[i]:
                g.fail(f"cycle: round {idx[i]} reproduces the tuple of round "
                       f"{idx[s]} (period {i - s}). No member of a cycle is "
                       "releasable; fix the cause and restart from round 0")
                res.update(outcome="cycle", round=idx[i], period=i - s)
                return g, res
        recurring = []
        for k in keys:
            v = rounds[i]["tapes"][k]
            if v == rounds[i - 1]["tapes"][k]:
                continue
            for s in range(i - 2, -1, -1):
                if rounds[s]["tapes"][k] == v:
                    recurring.append((k, idx[s], i - s))
                    break
        if recurring:
            detail = "; ".join(f"{k} returns to its round-{s} value (period {p})"
                               for k, s, p in recurring)
            g.fail(f"per-tape recurrence at round {idx[i]}: {detail}. Treated "
                   "as a cycle and failed closed")
            res.update(outcome="cycle", round=idx[i],
                       period=max(p for _, _, p in recurring),
                       tapes_recurring=[k for k, _, _ in recurring])
            return g, res

    t = n - 1
    while t > 0 and digests[t - 1] == digests[n - 1]:
        t -= 1
    run = len([i for i in range(t, n) if idx[i] <= cap])
    reached_cap = idx[-1] >= cap
    if idx[-1] > cap:
        g.note(f"rounds after {cap} are recorded but do not count; the cap is "
               "not raised")

    if run >= CONFIRMATIONS:
        res.update(outcome="fixed_point", round=idx[t], digest=digests[t],
                   tapes=dict(rounds[t]["tapes"]))
        g.note(f"stable tuple first appears at round {idx[t]} and is confirmed "
               f"at rounds {idx[t] + 1} and {idx[t] + 2}")
        if predicted is None:
            g.note("no predicted stabilisation round supplied to compare with")
        elif predicted != idx[t]:
            g.gap(f"stabilised at round {idx[t]} but round {predicted} was "
                  "predicted from the dependency structure; the mismatch needs "
                  "explaining")
    elif run == 2:
        res.update(outcome="unconfirmed", round=idx[t])
        if reached_cap:
            g.fail(f"first equality at rounds {idx[t]}-{idx[t] + 1} has no "
                   f"confirming round inside the cap of {cap}")
        else:
            g.gap(f"equality seen at rounds {idx[t]}-{idx[t] + 1}; one more "
                  "identical round is needed")
    else:
        res["outcome"] = "not_converged"
        if reached_cap:
            g.fail(f"no fixed point within the cap of {cap} rounds")
        else:
            g.gap(f"not converged after round {idx[-1]}; the cap is {cap}")
    return g, res


# ---------------------------------------------------------------- lineage

def _check_parents(g, where, p, roles):
    """Role and distinctness checks shared by compile rounds and closing run."""
    kind = p.get("kind")
    if kind not in roles:
        g.fail(f"{where}: proof {short(p.get('id'))} has unknown kind {kind!r}")
        return None
    parents = p.get("parents") or []
    got = sorted(str(x.get("role")) for x in parents)
    want = sorted(roles[kind])
    if got != want:
        g.fail(f"{where}: {kind} proof {short(p.get('id'))} has parent roles "
               f"{got}, expected {want}")
    ids = [x.get("id") for x in parents]
    if len(set(ids)) != len(ids):
        g.fail(f"{where}: {kind} proof {short(p.get('id'))} uses one proof "
               "object for two parent roles")
    return parents


def check_lineage(rounds, keys, roles, seed_proofs):
    g = Gate("lineage")
    if not rounds:
        g.gap("no compile rounds recorded")
        return g
    first = rounds[0].get("round")
    if not isinstance(first, int):
        g.fail("round indices must be integers")
        return g
    produced = {sid: first - 1 for sid in seed_proofs}
    usable = []
    for r in rounds:
        i = r.get("round")
        if tapes_problem(r.get("tapes"), keys):
            g.gap(f"round {i}: tape hashes invalid, lineage not checked")
            continue
        if not r.get("proofs"):
            g.gap(f"round {i}: no proof ledger")
            continue
        digest = tuple_digest(r["tapes"], keys)
        for p in r["proofs"]:
            pid = p.get("id")
            if pid in produced:
                seen = produced[pid]
                where = "the seed set" if seen < first else f"round {seen}"
                g.fail(f"proof {short(pid)} recorded in round {i} was already "
                       f"recorded in {where}: a proof object is being reused")
            else:
                produced[pid] = i
            if p.get("tape_set") != digest:
                g.fail(f"round {i}: proof {short(pid)} ({p.get('kind')}) was "
                       "not produced under that round's tapes")
        usable.append(r)
    for r in usable:
        i = r["round"]
        for p in r["proofs"]:
            parents = _check_parents(g, f"round {i}", p, roles)
            for x in parents or []:
                src = produced.get(x.get("id"))
                tag = f"round {i}: {p.get('kind')} proof {short(p.get('id'))}"
                if src is None:
                    g.fail(f"{tag}: {x.get('role')} parent {short(x.get('id'))} "
                           "is not in the ledger")
                elif src != i - 1:
                    g.fail(f"{tag}: {x.get('role')} parent was produced in "
                           f"round {src}, not round {i - 1}: a stale object is "
                           "being fed forward")
    return g


# ------------------------------------------------------------ closing run

def check_closing_run(cr, fp, keys, kinds, roles, earlier_ids,
                      decisions=DEFAULT_DECISIONS):
    """Returns (gate, ids of the closing-run proofs)."""
    g = Gate("closing run")
    if fp.get("outcome") != "fixed_point":
        g.gap("no accepted fixed point to close against")
        return g, set()
    if not cr:
        g.gap("closing run not recorded")
        return g, set()
    for field_name, label in (("installed_tapes", "installed tapes"),
                              ("recompiled_tapes",
                               "tapes recompiled from the closing chain")):
        t = cr.get(field_name)
        if t is None:
            g.gap(f"{label} not recorded")
            continue
        problem = tapes_problem(t, keys)
        if problem:
            g.fail(f"{label}: {problem}")
            continue
        d = diff_keys(fp["tapes"], t, keys)
        if d:
            g.fail(f"{label} differ from the fixed-point tuple in {', '.join(d)}")

    proofs = cr.get("proofs") or []
    if not proofs:
        g.gap("closing chain has no proof ledger")
        return g, set()
    by_id = {}
    for p in proofs:
        pid = p.get("id")
        if pid in by_id:
            g.fail(f"closing proof {short(pid)} is listed twice")
        by_id[pid] = p
        if pid in earlier_ids:
            g.fail(f"closing proof {short(pid)} already exists in an earlier "
                   "run: the chain is not fresh")
        if p.get("tape_set") != fp["digest"]:
            g.fail(f"closing proof {short(pid)} ({p.get('kind')}) was not "
                   "produced under the final tapes")
    for p in proofs:
        parents = _check_parents(g, "closing chain", p, roles)
        tag = f"closing chain: {p.get('kind')} proof {short(p.get('id'))}"
        for x in parents or []:
            if x.get("id") in earlier_ids:
                g.fail(f"{tag}: {x.get('role')} parent is a retained proof from "
                       "an earlier run, not one made under the final tapes")
            elif x.get("id") not in by_id:
                g.fail(f"{tag}: {x.get('role')} parent {short(x.get('id'))} is "
                       "not in the closing chain")

    present = {p.get("kind") for p in proofs}
    absent = [k for k in kinds if k not in present]
    if absent:
        g.fail("closing chain has no " + ", ".join(absent) + " proof")

    depth = dag_depths(by_id)
    if depth is None:
        g.fail("parent links in the closing chain form a loop")
    else:
        deepest = max(depth.values())
        need = cr.get("required_depth")
        if deepest < 2:
            g.fail(f"closing chain depth is {deepest}; only a chain of depth 2 "
                   "or more under one tape set distinguishes a fixed point")
        if need is None:
            g.gap("the maximum depth to be reached is not declared")
        elif deepest < need:
            g.fail(f"closing chain reaches depth {deepest}, below the declared "
                   f"maximum {need}")
        else:
            g.note(f"closing chain reaches depth {deepest}")

    v = cr.get("verifier") or {}
    if v.get("independent") is True and v.get("key_source") == "manifest":
        g.attest("verifier is separately built and loads keys from the "
                 "manifest only")
    else:
        g.gap("needs a statement that the verifier is separately built and "
              "loads keys from the manifest only")
    recorded = v.get("decisions") or {}
    undecided = []
    for pid, p in by_id.items():
        d = recorded.get(pid)
        if d is None:
            undecided.append(p.get("kind"))
        elif len(d) != decisions:
            g.fail(f"{len(d)} accumulator decision(s) recorded for "
                   f"{p.get('kind')} proof {short(pid)}, expected {decisions}")
        elif not all(x is True for x in d):
            g.fail(f"an accumulator decision failed for {p.get('kind')} proof "
                   f"{short(pid)}")
    if undecided:
        g.gap(f"accumulator decisions missing for {len(undecided)} proof(s): "
              + ", ".join(sorted(set(str(k) for k in undecided))))

    if cr.get("alternate_tapes_removed") is True:
        g.attest("every other reachable tape copy was removed or corrupted")
    else:
        g.gap("needs confirmation that every other reachable tape copy was "
              "removed or corrupted")
    return g, set(by_id)


# --------------------------------------------------------------- controls

def _named_rejection(g, label, case, soundness=False):
    """A control case must be rejected, and at its pre-registered check."""
    if case.get("rejected") is not True:
        extra = (" This is a soundness failure, not a process failure."
                 if soundness else "")
        g.fail(f"{label}: the substituted run was accepted.{extra}")
        return
    expected, observed = case.get("expected_check"), case.get("observed_check")
    if not expected:
        g.gap(f"{label}: no pre-registered check is named")
    elif observed != expected:
        g.fail(f"{label}: failed at {observed!r} but {expected!r} was "
               "pre-registered; failing for another reason does not count")


def check_controls(ctl, fp, keys, sides, roles, known_ids):
    g = Gate("substitution controls")
    ctl = ctl or {}
    two_parent = [k for k, r in roles.items() if "incoming" in r]
    for name in "ABC":
        c = ctl.get(name)
        if not c:
            g.gap(f"control {name} not recorded")
        elif c.get("positive_control_passed") is not True:
            g.fail(f"control {name}: the unsubstituted positive control did not "
                   "pass, so its failures prove nothing")

    a = ctl.get("A")
    if a:
        cases = a.get("cases") or []
        for c in cases:
            label = f"control A ({c.get('kind')}/{c.get('side')})"
            _named_rejection(g, label, c)
            if c.get("next_round_changed") is not True:
                g.fail(f"{label}: the next compile round did not change: the "
                       "prover is not reading the installed tapes")
        seen = {c.get("side") for c in cases}
        for s in sides:
            if s not in seen:
                g.gap(f"control A: no {s} tape was substituted")
        if two_parent and not any(c.get("kind") in two_parent for c in cases):
            g.gap("control A: no " + " or ".join(two_parent)
                  + " tape was substituted")

    b = ctl.get("B")
    if b:
        cases = b.get("cases") or []
        for c in cases:
            _named_rejection(
                g, f"control B ({c.get('variant')}, {c.get('kind')})", c,
                soundness=True)
        have = {(c.get("variant"), c.get("kind")) for c in cases}
        if not any(v == "pre_convergence_parent" for v, _ in have):
            g.gap("control B: no pre-convergence parent was substituted")
        for variant in ("swapped_parents", "foreign_incoming"):
            for k in two_parent:
                if (variant, k) not in have:
                    g.gap(f"control B: {variant} not run for {k}")

    c = ctl.get("C")
    if c:
        fresh = c.get("fresh_chain")
        if not fresh:
            g.gap("control C: no fresh chain was fed to the compiler")
        elif fp.get("outcome") != "fixed_point":
            g.gap("control C: no fixed point to compare the fresh chain with")
        else:
            problem = tapes_problem(fresh.get("tapes"), keys)
            if problem:
                g.fail(f"control C: {problem}")
            else:
                d = diff_keys(fp["tapes"], fresh["tapes"], keys)
                if d:
                    g.fail("control C: a chain with different keys, depth and "
                           f"ordering compiles to different tapes ({', '.join(d)}"
                           "): the tapes are witness-dependent and no "
                           "fixed-point claim holds")
            ids = set(fresh.get("proof_ids") or [])
            if not ids:
                g.gap("control C: the fresh chain lists no proof objects")
            elif ids & known_ids:
                g.fail(f"control C: the fresh chain shares {len(ids & known_ids)} "
                       "proof object(s) with earlier runs")
        replay = c.get("replay")
        if not replay:
            g.gap("control C: no replay of the previous round's capture")
        else:
            _named_rejection(g, "control C (replayed capture)", replay)
    return g


# --------------------------------------------------------------- size fit

def check_sizes(sz):
    g = Gate("size fit")
    if not sz or not sz.get("objects"):
        g.gap("no size measurements recorded")
        return g
    caps = sz.get("caps") or {}
    el = sz.get("element_bytes", 32)
    present = {o.get("type") for o in sz["objects"]}
    for typ in REQUIRED_SIZE_TYPES:
        if typ not in present:
            g.gap(f"no {typ} object measured")
    for o in sz["objects"]:
        typ, n = o.get("type"), o.get("bytes")
        label = o.get("label") or typ
        cap = caps.get(typ)
        if cap is None:
            others = "; ".join(f"{n - c:+,} bytes against the {t} cap"
                               for t, c in caps.items() if c is not None)
            g.gap(f"{label}: {n:,} bytes but no cap is stated for '{typ}' "
                  "objects" + (f" ({others})" if others else ""))
        elif n > cap:
            g.fail(f"{label}: {n:,} bytes exceeds the {typ} cap of {cap:,} by "
                   f"{n - cap:,}")
        else:
            m = cap - n
            g.note(f"{label}: {n:,} of {cap:,} bytes, {m:,} spare "
                   f"({m / el:.1f} elements of {el} bytes)")
        if o.get("measured_on") != "closing_run":
            src = o.get("measured_on") or "an unstated chain"
            g.gap(f"{label}: measured on {src}; re-measure on the closing-run "
                  "chain")
        bound = o.get("analytic_bound")
        if bound is None:
            g.gap(f"{label}: no analytic worst-case size derived from the "
                  "geometry")
        else:
            if n > bound:
                g.fail(f"{label}: measured {n:,} bytes exceeds the claimed "
                       f"worst case of {bound:,}")
            if cap is not None and bound > cap:
                g.fail(f"{label}: worst case of {bound:,} bytes exceeds the cap "
                       f"of {cap:,}")
    return g


# ----------------------------------------------------------- error budget

def derive_value(rule, q, params):
    """Generic bounds only, as log2 of the advantage.

    capacity, hash: birthday bound q^2 / 2^(n+1)
    dl:             generic-group bound T^2 / r at the extractor's time T
    These are textbook bounds, not statements about any particular
    permutation, hash or curve.
    """
    if rule == "capacity":
        c = params.get("capacity_bits")
        return None if c is None else 2 * q - 1 - c
    if rule == "hash":
        n = params.get("hash_collision_bits")
        return None if n is None else 2 * q - 1 - n
    if rule == "dl":
        r = params.get("group_order_log2")
        t = params.get("extractor_time_log2")
        return None if r is None or t is None else 2 * t - r
    return None


def threshold_text(rule, q, slice_log2, params):
    if rule == "capacity":
        return (f"needs capacity of at least {math.ceil(2 * q - 1 - slice_log2)} "
                f"bits at 2^{q:g} permutation calls")
    if rule == "hash":
        return (f"needs at least {math.ceil(2 * q - 1 - slice_log2)} bits of "
                f"collision-resistant output at 2^{q:g} evaluations")
    if rule == "dl":
        r = params.get("group_order_log2")
        if r is None:
            return "needs the group order and the extractor's time bound"
        return (f"needs extractor time of at most 2^{(r + slice_log2) / 2:g} "
                f"group operations for a group of order 2^{r:g}")
    return "no value supplied"


def check_budget(b):
    g = Gate("error budget")
    b = b or {}
    target, q, slices = b.get("target_log2"), b.get("queries_log2"), b.get("slices")
    if target is None or q is None or not slices:
        g.gap("needs the lifetime target, the reply budget and the slices")
        return g
    params = b.get("params") or {}
    names = [s.get("name") for s in slices if not s.get("reserve")]
    if len(set(names)) != len(names):
        g.fail("a budget term has more than one slice")
    for term in REQUIRED_BUDGET_TERMS:
        if term not in names:
            g.gap(f"no slice for the {term} term")

    allocated = log2_sum([s["slice_log2"] for s in slices])
    if allocated > target + EPS:
        g.fail(f"slices sum to 2^{allocated:.3f}, above the target 2^{target:g}")
    else:
        g.note(f"slices sum to 2^{allocated:.3f} against a target of "
               f"2^{target:g}")

    known, committed, unknown = [], [], 0
    for s in slices:
        name, sl = s["name"], s["slice_log2"]
        if s.get("reserve"):
            g.note(f"{name}: 2^{sl:g} held back; spent only by written owner "
                   "decision")
            continue
        v = s.get("value_log2")
        from_rule = False
        if v is None and s.get("derive"):
            v = derive_value(s["derive"], q, params)
            from_rule = v is not None
        if v is None:
            unknown += 1
            committed.append(sl)
            g.gap(f"{name}: not quantified; "
                  + threshold_text(s.get("derive"), q, sl, params))
            continue
        known.append(v)
        committed.append(v)
        if v > sl + EPS:
            g.fail(f"{name}: 2^{v:.2f} exceeds its slice 2^{sl:g}; stop, do not "
                   "reallocate automatically")
        else:
            g.note(f"{name}: 2^{v:.2f}, {sl - v:.2f} bits inside its slice, "
                   f"{100 * 2.0 ** (v - target):.2f}% of the target")
        if from_rule:
            g.note(f"{name}: computed from the generic bound, not from an "
                   "analysis of the concrete primitive")
        elif s.get("basis") == "assumed":
            g.note(f"{name}: carried as an assumption, not a derived bound")
        elif s.get("basis") == "derived":
            if not s.get("model"):
                g.gap(f"{name}: marked derived but no model is named")
        else:
            g.gap(f"{name}: value given without saying whether it is derived "
                  "or assumed")

    if unknown:
        worst = log2_sum(committed)
        g.note(f"total acceptance error cannot be stated: {unknown} term(s) "
               "unquantified. If each filled its slice exactly the committed "
               f"total would be 2^{worst:.2f} "
               f"({100 * 2.0 ** (worst - target):.0f}% of the target)")
    else:
        total = log2_sum(known)
        if total > target + EPS:
            g.fail(f"total acceptance error 2^{total:.2f} exceeds the target "
                   f"2^{target:g}")
        else:
            g.note(f"total acceptance error 2^{total:.2f} against a target of "
                   f"2^{target:g}")
    return g


# ----------------------------------------------------------- owner inputs

OWNER_ITEMS = [
    ("issuer_selected", "production issuer selected by the authority"),
    ("funding_reserve_selected",
     "distinct funding reserve selected by the authority"),
    ("budget_and_target_accepted",
     "adversarial budget and lifetime target accepted by the authority in "
     "exposure terms"),
]


def check_owner(auth, fp):
    g = Gate("owner inputs")
    auth = auth or {}
    for key, text in OWNER_ITEMS:
        if auth.get(key) is True:
            g.attest(text)
        else:
            g.gap(f"not supplied: {text}")
    named = auth.get("manifest_tuple_digest")
    if named is None:
        g.gap("not supplied: the tape-tuple digest named in the authority's "
              "signed manifest")
    elif fp.get("outcome") != "fixed_point":
        g.gap("a manifest digest is supplied but there is no verified fixed "
              "point to compare it with")
    elif named != fp["digest"]:
        g.fail("the manifest names a different tape tuple from the one this "
               "evidence covers; authorisation must cover the exact bytes that "
               "were validated")
    else:
        g.attest("the manifest names the same tape tuple as this evidence "
                 "(its signature is not checked here)")
    return g


# -------------------------------------------------------------- candidate

def _is_hex(value, length):
    return (isinstance(value, str) and len(value) == length
            and all(c in "0123456789abcdef" for c in value))


# Source checks a candidate must record (five_kind_evidence.py writes them).
REQUIRED_SOURCES = (
    "source revision", "final program bundle",
    "final bundle equals the last compile round", "compiler stop rule",
    "compiler round count", "logged round bundles", "public program profile",
    "independently reloaded profile", "compiler and rederive tests passed",
    "rederive census against the independent profile",
    "authenticated originals receipt", "producing run",
    "compiler input record", "independent reproduction",
)


def check_candidate(ev, fp):
    """Bind every recorded artifact to one source revision and final bundle.

    The gate reads the digests and outcomes the adapter recorded; it does not
    open the files.  Re-checking them is the adapter's `verify` command.
    """
    g = Gate("candidate")
    if "synthetic" not in ev:
        g.gap("the bundle does not declare \"synthetic\": false, so it is "
              "treated as synthetic")
        return g
    if not isinstance(ev["synthetic"], bool):
        g.fail("synthetic must be true or false; any other value is treated "
               "as synthetic")
        return g
    if ev["synthetic"] is True:
        g.gap("the bundle is marked synthetic: its tapes, proofs and outcomes "
              "are placeholders, so the real evidence is missing")
        return g
    c = ev.get("candidate")
    if not isinstance(c, dict):
        g.gap("no candidate: name the source revision and the final program "
              "bundle this evidence covers")
        return g
    rev, bundle = c.get("source_revision"), c.get("program_bundle_sha256")
    if not _is_hex(rev, 40):
        g.fail("source_revision must be a full 40-hex commit")
    if not _is_hex(bundle, 64):
        g.fail("program_bundle_sha256 must be a 64-hex SHA-256 digest")

    named = c.get("tuple_digest")
    if named is None:
        g.gap("the candidate does not name its tape-tuple digest")
    elif fp.get("outcome") == "fixed_point" and named != fp["digest"]:
        g.fail("the candidate names a different tape tuple from the accepted "
               "fixed point")

    tree = c.get("build_tree")
    if not isinstance(tree, dict) or tree.get("compared") is not True:
        g.gap("the tree the compiler ran from was not compared with the "
              "source revision")
    else:
        changed = len(tree.get("differing_paths") or [])
        absent = len(tree.get("missing_paths") or [])
        extra = len(tree.get("extra_paths") or [])
        if not (changed or absent or extra) and not tree.get("compared_files"):
            g.gap("the build tree comparison covered no files")
        elif changed or absent or extra:
            g.fail(f"the compiler ran from a tree that differs from "
                   f"{short(rev)}: {changed} changed, {absent} absent and "
                   f"{extra} added path(s); the evidence does not cover that "
                   "revision")
        else:
            docs = tree.get("omitted_docs_files") or 0
            g.note(f"build tree matches {short(rev)} in "
                   f"{tree['compared_files']} file(s)"
                   + (f"; {docs} docs/ file(s) were not exported"
                      if docs else ""))
        for cfg in tree.get("ancestor_build_config") or []:
            g.note(f"Cargo also reads {cfg.get('path')} above the tree; it "
                   "is recorded, not compared")

    sources = c.get("sources") or []
    if not isinstance(sources, list) or not sources:
        g.gap("no source digests or independent checks recorded")
        sources = []
    if any(not isinstance(s, dict) for s in sources):
        g.fail("a source record is not an object")
        sources = [s for s in sources if isinstance(s, dict)]
    roles = {s.get("role") for s in sources}
    for role in REQUIRED_SOURCES:
        if role not in roles:
            g.gap(f"no {role!r} check recorded")
    named = [s for s in sources if s.get("role") == "final program bundle"]
    if named and any(s.get("sha256") != bundle for s in named):
        g.fail("program_bundle_sha256 differs from the final bundle's "
               "source record")
    named = [s for s in sources if s.get("role") == "source revision"]
    if named and any(s.get("object") != rev for s in named):
        g.fail("source_revision differs from the revision's source record")
    for s in named:
        branch = s.get("branch")
        if not isinstance(branch, dict):
            g.gap("the candidate revision's branch ancestry is not recorded")
        elif branch.get("contains_revision") is not True:
            g.fail(f"the candidate revision is not on {branch.get('name')!r}")
    verified = 0
    for s in sources:
        label = s.get("role") or s.get("path") or "unnamed source"
        digest_ok = (_is_hex(s.get("object"), 40) if s.get("kind") == "git"
                     else _is_hex(s.get("sha256"), 64))
        outcome = s.get("outcome")
        if not digest_ok and outcome != "not_run":
            g.fail(f"{label}: no digest recorded")
        if outcome == "verified":
            verified += digest_ok
        elif outcome == "attested":
            verified += digest_ok
            g.attest(f"{label}: {s.get('check')}")
        elif outcome == "not_run":
            g.gap(f"{label}: independent check not run ({s.get('check')})")
        else:
            detail = s.get("detail")
            if isinstance(detail, list):
                detail = "; ".join(str(d) for d in detail[:5])
            g.fail(f"{label}: independent check {s.get('check')!r} ended "
                   f"{outcome!r}" + (f" ({detail})" if detail else ""))
    if sources and verified == len(sources):
        g.attest(f"{verified} source digest(s) and check outcome(s) as "
                 "recorded by the adapter; its verify command repeats them")

    bound = []
    cr = ev.get("closing_run")
    if isinstance(cr, dict):
        bound.append(("closing run", cr, True))
    for o in (ev.get("sizes") or {}).get("objects") or []:
        bound.append((o.get("label") or o.get("type") or "size object", o,
                      o.get("measured_on") == "closing_run"))
    for label, obj, required in bound:
        got = obj.get("candidate_bundle_sha256")
        if got is None:
            if required:
                g.gap(f"{label}: not bound to the candidate bundle")
        elif got != bundle:
            g.fail(f"{label}: bound to bundle {short(got)}, not the "
                   f"candidate {short(bundle)}")
    return g


def release_blockers(gates, synthetic):
    blockers = ["synthetic bundle"] if synthetic else []
    blockers += [f"{g.name}: {g.status}" for g in gates if g.status != PASS]
    return blockers


# ------------------------------------------------------------- evaluation

def evaluate(ev):
    kinds = ev.get("kinds") or DEFAULT_KINDS
    sides = ev.get("sides") or DEFAULT_SIDES
    roles = ev.get("parent_roles") or DEFAULT_PARENT_ROLES
    keys = tape_keys(kinds, sides)
    rounds = ev.get("rounds") or []
    seeds = ev.get("seed_proofs") or []

    g_det = check_determinism(ev.get("determinism"), keys)
    g_fp, fp = analyze_rounds(rounds, keys, ev.get("cap", DEFAULT_CAP),
                              ev.get("predicted_stabilisation_round"))
    g_lin = check_lineage(rounds, keys, roles, seeds)

    earlier = set(seeds)
    for r in rounds:
        for p in r.get("proofs") or []:
            earlier.add(p.get("id"))
    for run in (ev.get("determinism") or {}).get("runs") or []:
        earlier.update(run.get("proof_ids") or [])

    g_close, closing_ids = check_closing_run(
        ev.get("closing_run"), fp, keys, kinds, roles, earlier,
        ev.get("decisions_per_object", DEFAULT_DECISIONS))
    g_ctl = check_controls(ev.get("controls"), fp, keys, sides, roles,
                           earlier | closing_ids)
    g_size = check_sizes(ev.get("sizes"))
    g_bud = check_budget(ev.get("budget"))
    g_own = check_owner(ev.get("authority"), fp)
    g_cand = check_candidate(ev, fp)

    core = [g_det, g_fp, g_lin, g_close, g_ctl]
    gates = core + [g_size, g_bud, g_own, g_cand]
    statuses = [g.status for g in gates]
    # Fail closed: only a literal false counts as real.
    synthetic = ev.get("synthetic") is not False
    consistent = all(g.status == PASS for g in core)
    bound = consistent and not synthetic and g_cand.status == PASS
    exit_code = 1 if FAIL in statuses else 2 if INCOMPLETE in statuses else 0
    return {
        "note": ev.get("_note"),
        "synthetic": synthetic,
        "gates": gates,
        # A consumer reads these three fields; only real, complete evidence
        # sets the last two.  release_eligible is still not an authorisation.
        "fixed_point_consistent": consistent,
        "fixed_point_verified": bound,
        "release_eligible": exit_code == 0 and not synthetic,
        "release_blockers": release_blockers(gates, synthetic),
        "fixed_point_round": fp.get("round")
        if fp.get("outcome") == "fixed_point" else None,
        "tuple_digest": fp.get("digest"),
        "exit_code": exit_code,
    }


def render(rep):
    out = []
    if rep.get("note"):
        out += [f"Bundle note: {rep['note']}", ""]
    for g in rep["gates"]:
        out.append(f"[{g.status:<10}] {g.name}")
        out += [f"    FAIL      {m}" for m in g.failures]
        out += [f"    MISSING   {m}" for m in g.missing]
        out += [f"    ATTESTED  {m}" for m in g.attested]
        out += [f"    note      {m}" for m in g.notes]
    out.append("")
    if rep["fixed_point_consistent"] and rep.get("synthetic"):
        out.append("Fixed point: consistent, but this bundle is marked "
                   "synthetic, so that says nothing about real tapes")
    elif rep["fixed_point_verified"]:
        out.append(f"Fixed point: VERIFIED at round {rep['fixed_point_round']} "
                   f"for tape tuple {rep['tuple_digest']}")
    elif rep["fixed_point_consistent"]:
        out.append("Fixed point: consistent, but not bound to a verified "
                   "candidate, so it is NOT VERIFIED")
    else:
        out.append("Fixed point: NOT VERIFIED")
    out.append({0: "Result: every gate passes",
                1: "Result: at least one gate FAILED",
                2: "Result: no gate failed, but evidence is missing"}
               [rep["exit_code"]])
    out.append("Release evidence: " + (
        "complete" if rep["release_eligible"] else
        "INELIGIBLE (" + "; ".join(rep["release_blockers"]) + ")"))
    out.append("Production: not authorised by this tool. That takes the "
               "authority's signed manifest over the exact tape tuple this "
               "evidence covers.")
    return "\n".join(out)


def main(argv=None):
    ap = argparse.ArgumentParser(description="Release evidence gate.")
    ap.add_argument("evidence", help="path to the JSON evidence bundle")
    ap.add_argument("--json", action="store_true", help="print the report as JSON")
    args = ap.parse_args(argv)
    with open(args.evidence, encoding="utf-8") as fh:
        ev = json.load(fh)
    try:
        if not isinstance(ev, dict):
            raise TypeError("the evidence is not a JSON object")
        rep = evaluate(ev)
    except (TypeError, ValueError, KeyError, AttributeError) as error:
        # Fail closed: malformed evidence is never a pass or a mere gap.
        print(f"FAIL: malformed evidence ({type(error).__name__}: {error})")
        return 1
    if args.json:
        doc = dict(rep, gates=[asdict(g) for g in rep["gates"]])
        print(json.dumps(doc, indent=2))
    else:
        print(render(rep))
    return rep["exit_code"]


if __name__ == "__main__":
    sys.exit(main())
