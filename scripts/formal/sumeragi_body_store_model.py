#!/usr/bin/env python3
"""Exhaustive n = 4 model of body reclamation and the unavailability certificate.

`specs/sumeragi.md` §7.4, "Body store bound". One height of Sumeragi with n = 4 members
(q = 3, f = 1). Members 0, 1, 2 (A, B, C) are honest. Member 3 is faulty (F) in the faulty
world and honest (D) in the all-honest world.

The model enumerates every choice that the asynchronous network and the faulty member can make
before GST, for a bounded number of views, and checks the state at every view boundary against
what happens after GST.

Before GST, views advance in lock step.
- Each view's proposal is the block the TC rule forces, or a fresh block. A fresh block is
  named `b<w>` after the view `w` that proposed it.
- Any subset of the members that can obtain the body stores it and Prepare-votes. A member
  stores a body only to vote for it.
- A PrepareQC formed from three votes reaches any subset of the members at once. The faulty
  member may withhold a PrepareQC it can form. An honest aggregator's messages may be delayed,
  so in the all-honest world it may reach just one member.
- A CommitQC may form, be withheld, or reach everyone. Reaching everyone ends the run.
- Any PrepareQC that the faulty member knows (every one), or that an honest member holds as its
  lock, may then reach any subset of the honest members.
- Every member times out. Any three timeouts form the view's TC, and the faulty member's
  timeout may carry any PrepareQC it knows. Every honest member adopts the TC; one of them may
  adopt it only after the deletions, as when a body for another purpose arrives first.
- Members may restart once in the run.
- Each rule set then deletes bodies maximally (a store at its cap).
- Unavailability statements are signed by any subset of the members the rule set allows.
- The next proposal is the forced block, or a fresh one when a valid certificate exists.

After GST (the check at every boundary):
- The faulty member may reveal any PrepareQC and every withheld CommitQC, then crashes. It
  serves no body and signs nothing more.
- Honest members share their locks.
- The highest lock forces its block. The height progresses if an honest member holds that
  block and enough honest members may vote for it, or if the rule set lets a certificate form
  from the honest members' statements.
- The state is unsafe if two different blocks are committed, counting withheld CommitQCs.
- The state stalls if some choice of the faulty member leaves the height without progress.
- In the all-honest world, a delayed CommitQC is delivered after GST and needs an honest holder.

Reductions are stated in §7.4. The model does not include stored-but-unvoted copies, members in
different views, or leader equivocation. None of these can add an honest holder that the
arguments rely on.

Run with no arguments to check every rule set against its expected verdicts. `--schedules`
replays the reviewer's schedules F2, F3 and F4 and the honest-aggregator stall under the old
wording and the rewritten rules.
"""

from __future__ import annotations

import argparse
import itertools
import sys
from collections import namedtuple
from dataclasses import dataclass

Q = 3  # quorum of n = 4
FAULTY_MEMBER = 3


@dataclass(frozen=True)
class Rules:
    """One body-reclamation and certificate design."""

    name: str
    rule_r: bool  # Rule R: delete below q statements whose hq exceeds y(b)
    durable_y: bool  # y(b) survives a restart (persisted, or raised to the record's view)
    evict: str  # "none" | "any" (any unprotected body) | "tc" (unprotected, y(b) <= a held TC's view)
    protect_prepare: bool  # the block of the recorded Prepare is protected
    uc: str  # "none" | "old" | "view" | "view+amplify" | "block+sticky"
    restarts: bool = True

    @property
    def sticky(self) -> bool:
        return self.uc in ("old", "block+sticky")

    @property
    def amplify(self) -> bool:
        return self.uc in ("old", "view+amplify")

    @property
    def per_view(self) -> bool:
        return self.uc in ("view", "view+amplify")


OLD = Rules("old wording (Rule R, eviction, UC of point 5)", True, False, "any", False, "old")
NEW = Rules("rewritten (Rule R, eviction at a TC, per-view UC)", True, True, "tc", True, "view")
R_ONLY = Rules("Rule R with durable y(b), no eviction, no UC", True, True, "none", True, "none")
R_VOLATILE = Rules("Rule R with volatile y(b) (F4)", True, False, "none", True, "none")
TC_EVICT_NO_UC = Rules("eviction at a TC without the UC", True, True, "tc", True, "none")
ANY_EVICT_VIEW_UC = Rules("per-view UC, eviction of any body outside the old protected set",
                          True, True, "any", False, "view")
TC_EVICT_ONLY_VIEW_UC = Rules("per-view UC, eviction at a TC, recorded Prepare unprotected",
                              True, True, "tc", False, "view")
PREP_ONLY_VIEW_UC = Rules("per-view UC, eviction of any unprotected body, recorded Prepare protected",
                          True, True, "any", True, "view")
VIEW_AMPLIFY = Rules("per-view UC that holders sign on f + 1 statements (F2)", True, True, "tc", True, "view+amplify")
BLOCK_STICKY = Rules("per-block UC, non-holders only, sticky (F3)", True, True, "tc", True, "block+sticky")
NO_RECLAIM = Rules("no reclamation (unbounded store)", False, True, "none", True, "none")

# (rules, world) -> expected verdicts with two views before GST. The honest-aggregator stall of
# eviction without the UC needs three views and F4 four; `--schedules` replays both.
EXPECTED = {
    (NO_RECLAIM, "faulty"): set(),
    (NO_RECLAIM, "honest"): set(),
    (OLD, "faulty"): {"unsafe", "stall"},
    # With every member honest: an aggregator without the body and a member that adopts TC(0)
    # after evicting are two non-holders, the holders sign on their two statements, and a fresh
    # block commits beside the delayed CommitQC.
    (OLD, "honest"): {"unsafe", "stall"},
    (NEW, "faulty"): set(),
    (NEW, "honest"): set(),
    (R_ONLY, "faulty"): set(),
    (R_ONLY, "honest"): set(),
    (TC_EVICT_NO_UC, "faulty"): {"stall"},
    (TC_EVICT_NO_UC, "honest"): set(),
    (ANY_EVICT_VIEW_UC, "faulty"): {"unsafe"},
    (TC_EVICT_ONLY_VIEW_UC, "faulty"): set(),
    (PREP_ONLY_VIEW_UC, "faulty"): set(),
    (VIEW_AMPLIFY, "faulty"): {"unsafe"},
    (BLOCK_STICKY, "faulty"): {"stall"},
}

Member = namedtuple("Member", "lock store prep sticky tcv tcn")
# lock: (view, block) | None; store: frozenset((block, y)); prep: (view, block) | None
# sticky: frozenset(block); tcv: highest TC view held (-1); tcn: that TC's high PrepareQC
State = namedtuple(
    "State",
    "phase w prop members pqcs cqcs named best unav restarted votes learners fresh_ok late",
)
# named: the last TC's high PrepareQC; best: per signer, the highest hq view over all TC entries
# (Rule R's statements); unav: frozenset((key, signer)), key = block or (view, block);
# late: the honest member that adopts this view's TC only after the deletions (or None)

EMPTY = Member(None, frozenset(), None, frozenset(), -1, None)


def hi(a, b):
    """The higher of two locks."""
    if a is None:
        return b
    if b is None:
        return a
    return a if a[0] >= b[0] else b


def hqv(lock):
    return -1 if lock is None else lock[0]


def subsets(items, nonempty=False):
    items = sorted(items)
    for k in range(1 if nonempty else 0, len(items) + 1):
        yield from (frozenset(c) for c in itertools.combinations(items, k))


class Model:
    def __init__(self, rules: Rules, world: str, views: int):
        self.r = rules
        self.world = world
        self.views = views
        self.honest = (0, 1, 2) if world == "faulty" else (0, 1, 2, 3)
        self.faulty = world == "faulty"
        self.names = "ABCF" if self.faulty else "ABCD"

    # -- naming ---------------------------------------------------------------------------
    def who(self, ids) -> str:
        return ",".join(self.names[i] for i in sorted(ids)) or "-"

    @staticmethod
    def qc(lock) -> str:
        return "-" if lock is None else f"Q({lock[0]},b{lock[1]})"

    # -- helpers --------------------------------------------------------------------------
    def holds(self, m: Member, b) -> bool:
        return any(x == b for x, _ in m.store)

    def holders(self, st: State, b):
        return frozenset(i for i in self.honest if self.holds(st.members[i], b))

    def signers(self, st: State, key):
        return frozenset(s for k, s in st.unav if k == key)

    def initial(self) -> State:
        return State("vote", 0, 0, (EMPTY,) * 4, frozenset(), frozenset(), None, (-1,) * 4,
                     frozenset(), False, frozenset(), frozenset(), False, None)

    # -- transitions ----------------------------------------------------------------------
    def successors(self, st: State):
        return getattr(self, "step_" + st.phase)(st)

    def step_vote(self, st):
        p, w = st.prop, st.w
        held_somewhere = bool(self.holders(st, p))
        eligible = []
        for i in self.honest:
            m = st.members[i]
            if self.r.sticky and p in m.sticky:
                continue
            if self.holds(m, p) or p == w or held_somewhere or self.faulty:
                eligible.append(i)
        for voters in subsets(eligible):
            for fv in ((False, True) if self.faulty else (False,)):
                members = list(st.members)
                for i in voters:
                    m = members[i]
                    y = max([w] + [y for b, y in m.store if b == p])
                    store = frozenset((b, yy) for b, yy in m.store if b != p) | {(p, y)}
                    members[i] = m._replace(store=store, prep=(w, p))
                votes = voters | ({FAULTY_MEMBER} if fv else frozenset())
                label = f"vote {self.who(voters)}" + (" +F" if fv else "")
                yield label, st._replace(phase="pqc", members=tuple(members), votes=votes)

    def step_pqc(self, st):
        if len(st.votes) < Q:
            yield "no pqc", st._replace(phase="reveal", learners=frozenset())
            return
        q = (st.w, st.prop)
        free = self.faulty and FAULTY_MEMBER in st.votes  # F can form it and withhold it
        for learners in subsets(self.honest, nonempty=not free):
            members = list(st.members)
            for i in learners:
                members[i] = members[i]._replace(lock=hi(members[i].lock, q))
            yield (f"pqc to {self.who(learners)}",
                   st._replace(phase="commit", members=tuple(members), pqcs=st.pqcs | {q},
                               learners=learners))

    def step_commit(self, st):
        p = st.prop
        voters = [i for i in st.learners if not (self.r.sticky and p in st.members[i].sticky)]
        yield "no commit", st._replace(phase="reveal")
        if len(voters) + (1 if self.faulty else 0) >= Q:
            c = (st.w, p)
            yield "commit withheld", st._replace(phase="reveal", cqcs=st.cqcs | {c})
            yield "commit delivered", st._replace(phase="end", cqcs=st.cqcs | {c})

    def step_reveal(self, st):
        yield "reveal none", st._replace(phase="timeout")
        if self.faulty:
            known = st.pqcs
        else:
            known = frozenset(st.members[i].lock for i in self.honest) - {None}
        for q in sorted(known):
            for to in subsets(self.honest, nonempty=True):
                if all(hqv(st.members[i].lock) >= q[0] for i in to):
                    continue
                members = list(st.members)
                for i in to:
                    members[i] = members[i]._replace(lock=hi(members[i].lock, q))
                yield (f"reveal {self.qc(q)} to {self.who(to)}",
                       st._replace(phase="timeout", members=tuple(members)))

    def step_timeout(self, st):
        w = st.w
        hq = {i: st.members[i].lock for i in self.honest}
        f_choices = [None] + sorted(q for q in st.pqcs if q[0] <= w) if self.faulty else [None]
        for fhq in f_choices:
            if self.faulty:
                hq[FAULTY_MEMBER] = fhq
            for tset in itertools.combinations(range(4), Q):
                named = None
                for i in tset:
                    named = hi(named, hq[i])
                best = tuple(max(st.best[i], hqv(hq[i])) if i in tset else st.best[i]
                             for i in range(4))
                # One honest member may adopt the TC only after the deletions (a body arrived
                # for it first): eviction must not rely on a TC it has not yet seen.
                for late in (None,) + self.honest:
                    members = list(st.members)
                    for i in self.honest:
                        if i != late:
                            m = members[i]
                            members[i] = m._replace(lock=hi(m.lock, named), tcv=w, tcn=named)
                    label = (f"tc {self.who(tset)}" + (f" Fhq={self.qc(fhq)}" if self.faulty else "")
                             + ("" if late is None else f" late={self.names[late]}"))
                    yield label, st._replace(phase="restart", members=tuple(members),
                                             named=named, best=best, late=late)

    def step_restart(self, st):
        options = [frozenset()]
        if self.r.restarts and not st.restarted:
            options += list(subsets(self.honest, nonempty=True))
        for group in options:
            members = list(st.members)
            for i in group:
                m = members[i]
                if self.r.durable_y:
                    # Persisted y(b), or y(b) raised to the highest view in the record (the
                    # timeout of view w): never below the true value.
                    store = frozenset((b, max(y, st.w)) for b, y in m.store)
                else:
                    # The body file has no view; the record keeps only the last Prepare.
                    store = frozenset(
                        (b, max(b, m.prep[0] if m.prep and m.prep[1] == b else -1))
                        for b, _ in m.store
                    )
                members[i] = m._replace(store=store)
            st2 = st._replace(members=tuple(members), restarted=st.restarted or bool(group))
            st2 = self.delete(st2)
            if st2.late is not None:
                members = list(st2.members)
                m = members[st2.late]
                members[st2.late] = m._replace(lock=hi(m.lock, st2.named), tcv=st2.w,
                                               tcn=st2.named)
                st2 = st2._replace(members=tuple(members), late=None)
            yield f"restart {self.who(group)}" if group else "restart none", st2._replace(
                phase="statements")

    def delete(self, st):
        best = st.best
        members = list(st.members)
        for i in self.honest:
            m = members[i]
            keep = {x[1] for x in (m.lock, m.tcn) if x is not None}
            if self.r.protect_prepare and m.prep is not None:
                keep.add(m.prep[1])
            store = set()
            for b, y in m.store:
                gone = False
                if b not in keep:
                    if self.r.rule_r and sum(1 for h in best if h > y) >= Q:
                        gone = True
                    if self.r.evict == "any" or (self.r.evict == "tc" and y <= m.tcv):
                        gone = True
                if not gone:
                    store.add((b, y))
            members[i] = m._replace(store=frozenset(store))
        return st._replace(members=tuple(members))

    def step_statements(self, st):
        named = st.named
        if named is None or self.r.uc == "none":
            yield "unavailable none", st._replace(phase="propose", fresh_ok=False)
            return
        b = named[1]
        key = (st.w, b) if self.r.per_view else b
        have = self.signers(st, key)
        candidates = [i for i in self.honest
                      if i not in have and not self.holds(st.members[i], b)]
        for group in subsets(candidates):
            for fs in ((False, True) if self.faulty else (False,)):
                signed = set(have) | set(group) | ({FAULTY_MEMBER} if fs else set())
                if self.r.amplify:
                    grew = True
                    while grew:
                        grew = False
                        for i in self.honest:
                            if i not in signed and len(signed - {i}) >= Q - 1:
                                signed.add(i)
                                grew = True
                members = list(st.members)
                if self.r.sticky:
                    for i in signed:
                        if i in self.honest:
                            members[i] = members[i]._replace(sticky=members[i].sticky | {b})
                unav = st.unav | {(key, s) for s in signed}
                label = ("unavailable none" if not group and not fs else
                         f"unavailable {self.who(group)}" + (" +F" if fs else ""))
                yield label, st._replace(phase="propose", members=tuple(members), unav=unav,
                                         fresh_ok=len(signed) >= Q)

    def step_propose(self, st):
        if st.w + 1 >= self.views:
            return
        named = st.named
        options = [st.w + 1] if named is None else [named[1]]
        if named is not None and st.fresh_ok:
            options.append(st.w + 1)
        # A per-view certificate serves only the proposal of the next view.
        unav = frozenset() if self.r.per_view else st.unav
        for p in options:
            yield f"propose b{p}", st._replace(phase="vote", w=st.w + 1, prop=p, unav=unav,
                                               votes=frozenset(), learners=frozenset(),
                                               fresh_ok=False)

    def step_end(self, st):
        return iter(())

    # -- after GST ------------------------------------------------------------------------
    def after_gst(self, st: State):
        """The verdicts over the faulty member's last choices: "progress", "stall", "unsafe"."""
        out = set()
        committed = {b for _, b in st.cqcs}
        if len(committed) > 1:
            return {"unsafe"}
        if st.phase == "end" or (not self.faulty and committed):
            # A CommitQC reaches every member: they apply it from an honest holder.
            (c,) = committed
            return {"progress" if self.holders(st, c) else "stall"}
        reveals = [None] + sorted(st.pqcs) if self.faulty else [None]
        for rev in reveals:
            top = rev
            for i in self.honest:
                top = hi(top, st.members[i].lock)
            if top is None:
                out.add("unsafe" if committed else "progress")
                continue
            b = top[1]
            have = self.holders(st, b)
            voters = [i for i in self.honest
                      if not (self.r.sticky and b in st.members[i].sticky)]
            if have and len(voters) >= Q:
                out.add("unsafe" if committed - {b} else "progress")
                continue
            if self.r.uc == "none":
                out.add("stall")
                continue
            signed = set() if self.r.per_view else set(self.signers(st, b))
            if not have:
                signed |= set(self.honest)
            if self.r.amplify:
                grew = True
                while grew:
                    grew = False
                    for i in self.honest:
                        if i not in signed and len(signed - {i}) >= Q - 1:
                            signed.add(i)
                            grew = True
            if len(signed) >= Q:
                out.add("unsafe" if committed else "progress")
            else:
                out.add("stall")
        return out

    def committed_holders(self, st: State):
        """The fewest honest holders of a block with a CommitQC (None without one)."""
        counts = [len(self.holders(st, c)) for _, c in st.cqcs]
        return min(counts) if counts else None

    # -- search ---------------------------------------------------------------------------
    def explore(self):
        start = self.initial()
        parent = {start: None}
        frontier = [start]
        bad = {}
        fewest = None
        while frontier:
            nxt = []
            for st in frontier:
                if st.phase in ("propose", "end"):
                    for verdict in self.after_gst(st) - {"progress"}:
                        bad.setdefault(verdict, st)
                    held = self.committed_holders(st)
                    if held is not None:
                        fewest = held if fewest is None else min(fewest, held)
                if st.phase == "commit" or st.phase == "end":
                    if len({b for _, b in st.cqcs}) > 1:
                        bad.setdefault("unsafe", st)
                for label, child in self.successors(st):
                    if child not in parent:
                        parent[child] = (st, label)
                        nxt.append(child)
            frontier = nxt
        return len(parent), bad, fewest, parent

    @staticmethod
    def trace(parent, st):
        labels = []
        while parent[st] is not None:
            st, label = parent[st]
            labels.append(label)
        return list(reversed(labels))

    def replay(self, schedule):
        """Follow `schedule` (labels); return (state, index of the first disabled label)."""
        st = self.initial()
        for k, label in enumerate(schedule):
            options = dict(self.successors(st))
            if label not in options:
                return st, k
            st = options[label]
        return st, None


# -- the reviewer's schedules ---------------------------------------------------------------

SCHEDULES = {
    # F2: A and B hold b0; C commits without it; F withholds CommitQC(b0, 0); C and F sign;
    # A and B sign on f + 1 statements; a fresh block commits at view 1.
    "F2 (holders sign on f + 1 statements)": ("faulty", 2, [
        "vote A,B +F", "pqc to A,C", "commit withheld", "reveal none", "tc A,B,C Fhq=-",
        "restart none", "unavailable C +F", "propose b1",
        "vote A,B,C", "pqc to A,B,C", "commit withheld",
    ]),
    # F3: A forms PrepareQC(b0, 0) from A, B and F; TC(0) forces b0; C cannot fetch it and
    # signs; F crashes. The re-proposal gets two votes for ever.
    "F3 (a signer never votes the block again)": ("faulty", 3, [
        "vote A,B +F", "pqc to A", "no commit", "reveal none", "tc A,B,C Fhq=-",
        "restart none", "unavailable C", "propose b0",
        "vote A,B", "no pqc", "reveal none", "tc A,B,C Fhq=-", "restart none",
        "unavailable none", "propose b0",
        "vote A,B", "no pqc", "reveal none", "tc A,B,C Fhq=-", "restart none",
        "unavailable none",
    ]),
    # F4: A and B vote b0 at view 2 (y = 2) through a TC that F made name Q(0, b0) although
    # F withheld Q(1, b1); F then reveals Q(1, b1) and withholds Q(2, b0). A and B vote b1 at
    # view 3 and restart: y(b0) falls back to 0 and q statements above 0 delete it.
    "F4 (y(b) lost in a restart)": ("faulty", 4, [
        "vote A,B +F", "pqc to -", "no commit", "reveal none", "tc A,B,C Fhq=-",
        "restart none", "unavailable none", "propose b1",
        "vote A,C +F", "pqc to -", "no commit", "reveal none", "tc A,B,F Fhq=Q(0,b0)",
        "restart none", "unavailable none", "propose b0",
        "vote A,B +F", "pqc to -", "no commit", "reveal Q(1,b1) to A,B",
        "tc A,B,F Fhq=Q(1,b1)", "restart none", "unavailable none", "propose b1",
        "vote A,B", "no pqc", "reveal none", "tc A,B,C Fhq=-", "restart A,B",
        "unavailable none",
    ]),
    # The honest aggregator: A, B and C vote b0; D forms Q(0, b0) holding no body and its
    # messages are delayed; A, B and C vote other blocks, evict b0, and after GST D's lock
    # forces it. No member is faulty.
    "honest aggregator stall": ("honest", 3, [
        "vote A,B,C", "pqc to D", "no commit", "reveal none", "tc A,B,C", "restart none",
        "unavailable none", "propose b1",
        "vote A,B", "no pqc", "reveal none", "tc A,B,C", "restart none",
        "unavailable none", "propose b2",
        "vote C", "no pqc", "reveal none", "tc A,B,C", "restart none", "unavailable none",
    ]),
}

SCHEDULE_RULES = {
    "F2 (holders sign on f + 1 statements)": (OLD, NEW),
    "F3 (a signer never votes the block again)": (OLD, NEW),
    "F4 (y(b) lost in a restart)": (R_VOLATILE, R_ONLY),
    "honest aggregator stall": (TC_EVICT_NO_UC, NEW, R_ONLY),
}


def run_schedules() -> bool:
    ok = True
    for name, (world, views, schedule) in SCHEDULES.items():
        print(f"\n{name} ({world} world, {views} views)")
        for k, rules in enumerate(SCHEDULE_RULES[name]):
            model = Model(rules, world, views)
            st, blocked = model.replay(schedule)
            if blocked is not None:
                verdict = f"step {blocked + 1} ({schedule[blocked]!r}) is not enabled"
                fails = False
            else:
                verdicts = model.after_gst(st)
                if st.phase in ("commit", "end") and len({b for _, b in st.cqcs}) > 1:
                    verdicts.add("unsafe")
                fails = bool(verdicts - {"progress"})
                verdict = "after GST: " + ", ".join(sorted(verdicts))
            expect_fail = k == 0
            mark = "ok" if fails == expect_fail else "UNEXPECTED"
            ok &= fails == expect_fail
            print(f"  {rules.name}: {verdict} [{mark}]")
    return ok


def search_one(job):
    rules, world, views, verbose = job
    model = Model(rules, world, views)
    states, bad, fewest, parent = model.explore()
    traces = {verdict: Model.trace(parent, st) for verdict, st in bad.items()}
    return rules, world, states, traces, fewest


def run_search(views: int, verbose: bool, jobs: int) -> bool:
    import multiprocessing

    ok = True
    work = [(rules, world, views, verbose) for rules, world in EXPECTED]
    with multiprocessing.Pool(jobs) as pool:
        for rules, world, states, traces, fewest in pool.imap(search_one, work):
            expected = EXPECTED[(rules, world)]
            found = set(traces)
            status = "ok" if found == expected else "UNEXPECTED"
            ok &= found == expected
            print(f"{rules.name} [{world}]: {states} states; violations: "
                  f"{', '.join(sorted(found)) or 'none'}; fewest honest holders of a committed "
                  f"block: {fewest} [{status}]", flush=True)
            if verbose or found != expected:
                for verdict, labels in sorted(traces.items()):
                    print(f"    {verdict}: " + " | ".join(labels))
    return ok


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--views", type=int, default=2, help="views before GST (default 2)")
    ap.add_argument("--jobs", type=int, default=4, help="rule sets searched at once (default 4)")
    ap.add_argument("--schedules", action="store_true", help="replay the named schedules only")
    ap.add_argument("--verbose", action="store_true", help="print a trace of every violation")
    args = ap.parse_args()
    ok = run_schedules()
    if not args.schedules:
        print()
        ok &= run_search(args.views, args.verbose, args.jobs)
    print("\nall verdicts as expected" if ok else "\nSOME VERDICTS DIFFER")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
