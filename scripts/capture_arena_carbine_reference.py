#!/usr/bin/env python3
"""Capture the bounded carbine candidate's canonical two-tick World outputs.

Requires an explicit Arena checkout, Rust 1.93.1 and cached sha2 rlib. Uses the
existing append-only preparation observer; no computational reference body is
modified. Writes a fresh directory; --update-fixtures installs only this suite's
new fixture/metadata. No Cargo/native proof, network or staged bridge operation.
"""
from __future__ import annotations
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import capture_arena_prepare_reference as base

ROOT = Path(__file__).resolve().parents[1]


def build_cases(maps_text):
    cases = []
    def boundary(m=0):
        b = base.boundary(m, 301)
        for slot, p in enumerate(b[1]):
            p[3:7] = [slot*1000, 0, 0, 0]
            p[13] = 0
            p[15:19] = [0, 255, 24, 0]
            p[21] = 0
            p[25:27] = [0, 0]
        return b
    def controls(a=1, b=0, c=0, d=0):
        return [[base.ctl(a,0,0,0,0),base.ctl(b,0,0,32768,0)],
                [base.ctl(c,0,0,0,0),base.ctl(d,0,0,32768,0)]]
    for m in range(4):
        for name, cs in [('single', controls()),('both', controls(1,1,1,1)),
                         ('second-slot-next-tick', controls(1,0,0,1)),
                         ('idle', controls(0,0,0,0))]:
            cases.append((f'map{m}-{name}',boundary(m),cs))
        b=boundary(m); b[1][0][21]=2; b[1][1][21]=2
        cases.append((f'map{m}-protection-order',b,controls(1,1)))
        b=boundary(m);b[1][1][0]=0
        cases.append((f'map{m}-same-team-ffa',b,controls()))
        b=boundary(m);cs=controls();cs[0][0]=base.ctl(1,127,-83,0,0)
        cases.append((f'map{m}-move-before-shot',b,cs))
        # Real opaque wall, not an empty substitute scene. Keep player capsules
        # outside the wall and the shot crossing its whole x interval.
        words=list(map(int,maps_text.splitlines()[m].split()))
        w=words[38+4*6:44+4*6]
        b=boundary(m);y=(w[1]+w[4])//2
        b[1][0][3:5]=[w[0]-1000,y];b[1][1][3:5]=[w[3]+1000,y]
        cases.append((f'map{m}-wall-block',b,controls()))
    for tick,sta in [(0,100),(7,22),(8,100),(30,12),(30,11),(30,10),(0,21),(0,20)]:
        b=boundary();b[1][1][20]=tick;b[1][1][10]=sta
        cases.append((f'guard-{tick}-{sta}',b,controls(1,4,0,4)))
    for marked in [0,1,2,65535]:
        b=boundary();b[1][1][26]=marked
        cases.append((f'mark-{marked}',b,controls(1,0,0,1)))
    for label,yaw,pitch in [('rear-guard',0,0),('pitch-miss',32768,16384),('perpendicular',16384,0)]:
        b=boundary();cs=controls(1,4)
        if label=='pitch-miss':cs[0][0]=base.ctl(1,0,0,0,pitch)
        else:cs[0][1]=base.ctl(4,0,0,yaw,pitch)
        cases.append((label,b,cs))
    b=boundary();b[1][1][3:5]=[0,0]
    cases.append(('zero-distance',b,[[base.ctl(1,0,0,0,0),base.ctl(4,0,0,16384,0)],[base.ctl(),base.ctl()]]))
    # Captured actual unsupported outcomes, not invented expected values.
    b=boundary();b[1][1][9]=20
    cases.append(('reject-lethal',b,controls()))
    b=boundary();b[1][0][25]=8
    cases.append(('reject-stance',b,controls(1,1)))
    b=boundary();cases.append(('reject-melee',b,controls(2)))
    b=boundary();b[3][:]=[[301,i%2,1-i%2,1+i] for i in range(32)]
    cases.append(('reject-history-cap',b,controls()))
    return cases


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--arena-root',type=Path,required=True)
    p.add_argument('--output',type=Path,required=True)
    p.add_argument('--sha2-rlib',type=Path,required=True)
    p.add_argument('--toolchain',default='1.93.1')
    p.add_argument('--update-fixtures',action='store_true')
    args=p.parse_args()
    arena=args.arena_root.resolve(); source=arena/'crates/arena-core/src'
    dependency=args.sha2_rlib.resolve()
    if not dependency.is_file():p.error('sha2 rlib is missing')
    out=args.output.resolve();out.mkdir(parents=True,exist_ok=False)
    canonical=out/'canonical';canonical.mkdir()
    hashes={n:base.digest(source/n) for n in base.SOURCES}
    for name in base.SOURCES:
        target=canonical/name;target.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(source/name,target)
    with (canonical/'simulation/tick.rs').open('a') as f:
        f.write('\npub(super) fn observe_prepare(w:&mut World, inputs:&[Input]) { w.prepare_players(inputs); }\n')
    with (canonical/'simulation.rs').open('a') as f:
        f.write('\nimpl World { pub fn observed_prepare(&mut self, inputs:&[Input]) { tick::observe_prepare(self,inputs); } }\n')
    lib=(canonical/'lib.rs').read_text();marker='pub const ABI_VERSION:'
    if lib.count(marker)!=1:raise ValueError('canonical constants marker changed')
    observer=ROOT/'scripts/arena_prepare_observer.rs'
    main=canonical/'main.rs'
    main.write_text('pub mod catalog; pub mod economy; pub mod math; pub mod maps; pub mod simulation;\n'+lib[lib.index(marker):]+observer.read_text().replace('//!','//'))
    command=['rustc',f'+{args.toolchain}','--edition=2024','-C','opt-level=1','-C','debug-assertions=yes','-C','overflow-checks=yes',str(main),'-L',f'dependency={dependency.parent}','--extern',f'sha2={dependency}','-o',str(canonical/'observe')]
    with (out/'compile.log').open('wb') as log:subprocess.run(command,stdout=log,stderr=subprocess.STDOUT,check=True,timeout=120)
    maps=subprocess.run([str(canonical/'observe'),'--maps'],capture_output=True,text=True,check=True,timeout=30).stdout
    compiled_maps=ROOT/'crates/iroha_core_privacy/tests/fixtures/arena_prepare_maps.txt'
    if maps.encode()!=compiled_maps.read_bytes():raise ValueError('canonical maps differ from compiled geometry')
    cases=build_cases(maps)
    text=''.join(name+' '+' '.join(map(str,sum(sum(cs,[]),[])+base.flat(b)))+'\n' for name,b,cs in cases)
    (out/'inputs.txt').write_text(text)
    result=subprocess.run([str(canonical/'observe')],input=text,text=True,capture_output=True,timeout=30)
    (out/'observer-stderr.log').write_text(result.stderr);result.check_returncode()
    if len(result.stdout.splitlines())!=len(cases):raise ValueError('incomplete capture')
    if hashes!={n:base.digest(source/n) for n in base.SOURCES}:raise ValueError('canonical source changed during capture')
    fixture=out/'arena_carbine_reference.txt';fixture.write_text(result.stdout)
    meta={'schema':'iroha.arena.carbine-reference.v1','arena_revision':subprocess.check_output(['git','-C',str(arena),'rev-parse','HEAD'],text=True).strip(),
          'canonical_sources':hashes,'cases':len(cases),'supported_cases':sum(not n.startswith('reject-') for n,_,_ in cases),
          'rejected_cases':[n for n,_,_ in cases if n.startswith('reject-')],
          'fixture_sha256':base.digest(fixture),'maps_fixture_sha256':base.digest(compiled_maps),
          'observer_source_sha256':base.digest(observer),'capture_script_sha256':base.digest(Path(__file__)),
          'capture_base_sha256':base.digest(Path(base.__file__)), 'observer_main_sha256':base.digest(main),
          'observer_binary_sha256':base.digest(canonical/'observe'),'sha2_rlib_sha256':base.digest(dependency),'command':command,
          'transforms':['append prepare_players observer wrapper; original computational bodies byte unchanged'],
          'layout':'name; 32 controls; five complete boundaries in preparation observer layout',
          'scope':'canonical observations only; no native proof, admission or full match qualification'}
    (out/'arena_carbine_reference.json').write_text(json.dumps(meta,indent=2)+'\n')
    if args.update_fixtures:
        destination=ROOT/'crates/iroha_core_privacy/tests/fixtures'
        for name in ('arena_carbine_reference.txt','arena_carbine_reference.json'):shutil.copyfile(out/name,destination/name)
    print(json.dumps({'cases':len(cases),'output':str(out)}))
    return 0

if __name__=='__main__':raise SystemExit(main())
