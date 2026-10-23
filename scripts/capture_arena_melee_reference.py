#!/usr/bin/env python3
"""Capture original World/phase outputs for class-zero Katana fallback requests.

Requires an explicit Arena checkout, Rust 1.93.1 and a cached compatible sha2 rlib.
Only append access wrappers to copied canonical files; their original bodies stay
byte identical. No Cargo, native proof, network, signals or old-fixture overwrite.
--update-fixtures installs only the three new melee observation files.
"""
from __future__ import annotations
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import capture_arena_prepare_reference as base

ROOT = Path(__file__).resolve().parents[1]
VIRTUAL_RAY = "No emission: canonical Shot absent and weapon=255; relation uses a constrained virtual non-melee 45000mm ray, with contact effect disabled. Only emitted weapon=0 selects melee 2300mm/180mm body expansion."
TICK_WRAPPER = '''
pub(super) fn observe_melee_phases(w: &mut World, inputs: &[Input]) -> Vec<World> {
    w.activate_abilities(inputs);
    let mut effects = PendingEffects::default();
    w.gather_attacks(inputs, &mut effects);
    assert!(effects.entity_hits.is_empty() && effects.healing.is_empty());
    let mut out = vec![w.clone()];
    for attacker in 0..2 {
        let mut batch = effects.damage.iter().copied().filter(|hit| hit.source == Source::Player(attacker)).collect::<Vec<_>>();
        assert!(batch.len() <= 1);
        w.resolve_damage(&mut batch);
        out.push(w.clone());
    }
    out
}
'''
WORLD_WRAPPER = '''
impl World {
    pub fn observed_melee_phases(&self, inputs: &[Input]) -> Vec<World> {
        tick::observe_melee_phases(&mut self.clone(), inputs)
    }
}
'''


def build_cases(maps_text):
    cases = []
    def boundary(m=0):
        b = base.boundary(m, 301)
        for slot, p in enumerate(b[1]):
            p[3:7] = [slot * 1000, 0, 0, 0]
            p[13] = 0
            p[15:19] = [0, 255, 24, 0]
            p[21] = 0
            p[25:27] = [0, 0]
        return b
    def controls(a=2, b=0, c=2, d=0):
        return [[base.ctl(a, 0, 0, 0, 0), base.ctl(b, 0, 0, 32768, 0)],
                [base.ctl(c, 0, 0, 0, 0), base.ctl(d, 0, 0, 32768, 0)]]
    for m in range(4):
        for name, cs in [('single', controls()), ('both', controls(2, 2, 2, 2)),
                         ('melee-carbine', controls(2, 1)), ('carbine-melee', controls(1, 2)),
                         ('next-tick-slot', controls(2, 0, 0, 2))]:
            cases.append((f'melee-map{m}-{name}', boundary(m), cs))
        b = boundary(m); b[1][0][21] = 2; b[1][1][21] = 2
        cases.append((f'melee-map{m}-protection-order', b, controls(2, 2)))
        b = boundary(m); cs = controls(); cs[0][0] = base.ctl(2, 127, -83, 0, 0)
        cases.append((f'melee-map{m}-move', b, cs))
        w = list(map(int, maps_text.splitlines()[m].split()))[38+4*6:44+4*6]
        b = boundary(m); y = (w[1]+w[4])//2
        b[1][0][3:5] = [w[0]-700, y]; b[1][1][3:5] = [w[3]+700, y]
        cases.append((f'melee-map{m}-wall', b, controls()))
    for distance in (2829, 2830, 2831):
        b = boundary(); b[1][1][3] = distance
        cases.append((f'melee-reach-{distance}', b, controls()))
    for lateral in (529, 530, 531):
        b = boundary(); b[1][1][4] = lateral
        cases.append((f'melee-width-{lateral}', b, controls()))
    for ticks, stamina in ((0,100),(7,22),(8,100),(30,12),(30,11),(30,10),(0,21),(0,20)):
        b = boundary(); b[1][1][20] = ticks; b[1][1][10] = stamina
        cases.append((f'melee-guard-{ticks}-{stamina}', b, controls(2,4,2,4)))
    for mark in (0,1,2,65535):
        b = boundary(); b[1][1][26] = mark
        cases.append((f'melee-mark-{mark}', b, controls()))
    for name, buttons in (('priority',3),('reload-button',34),('guard-refusal',6)):
        b=boundary(); b[1][0][17]=0
        cases.append((f'melee-{name}',b,controls(buttons,0,buttons)))
    for reload in (1,2,95):
        b=boundary(); b[1][0][17]=3; b[1][0][18]=reload
        cases.append((f'melee-reload-interrupt-{reload}',b,controls()))
    for stamina in (0,23,24,25):
        b=boundary(); b[1][0][10]=stamina
        cases.append((f'melee-stamina-{stamina}',b,controls()))
    for cooldown in (1,2,65535):
        b=boundary(); b[1][0][13]=cooldown; b[1][0][15:17]=[5,1]
        cases.append((f'melee-cooldown-{cooldown}',b,controls()))
    for ability in (0,119,120,121,65535):
        b=boundary(); b[1][1][14]=ability
        cases.append((f'melee-parry-refund-{ability}',b,controls(2,4,2,4)))
    for name,yaw,pitch in (('rear-guard',0,0),('pitch-miss',32768,16384),('perpendicular',16384,0)):
        b=boundary(); cs=controls(2,4,0,4)
        if name=='pitch-miss':cs[0][0]=base.ctl(2,0,0,0,pitch)
        else:cs[0][1]=base.ctl(4,0,0,yaw,pitch)
        cases.append((f'melee-{name}',b,cs))
    b=boundary(); b[1][1][3:5]=[0,0]
    cases.append(('melee-zero-distance',b,controls(2,4,0,4)))
    b=boundary(); b[1][1][9]=60
    cases.append(('reject-melee-lethal',b,controls()))
    b=boundary(); b[1][0][25]=8
    cases.append(('reject-melee-stance',b,controls()))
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
    out=args.output.resolve(); out.mkdir(parents=True,exist_ok=False)
    canonical=out/'canonical'; canonical.mkdir()
    hashes={n:base.digest(source/n) for n in base.SOURCES}
    revision=subprocess.check_output(['git','-C',str(arena),'rev-parse','HEAD'],text=True).strip()
    for name in base.SOURCES:
        target=canonical/name; target.parent.mkdir(parents=True,exist_ok=True); shutil.copyfile(source/name,target)
        committed=subprocess.check_output(['git','-C',str(arena),'show',revision+':crates/arena-core/src/'+name])
        if committed != target.read_bytes():raise ValueError('canonical source is not committed: '+name)
    with (canonical/'simulation/tick.rs').open('a') as f:
        f.write('\npub(super) fn observe_prepare(w:&mut World, inputs:&[Input]) { w.prepare_players(inputs); }\n'+TICK_WRAPPER)
    with (canonical/'simulation.rs').open('a') as f:
        f.write('\nimpl World { pub fn observed_prepare(&mut self, inputs:&[Input]) { tick::observe_prepare(self,inputs); } }\n'+WORLD_WRAPPER)
    lib=(canonical/'lib.rs').read_text(); marker='pub const ABI_VERSION:'
    if lib.count(marker)!=1:raise ValueError('canonical constants marker changed')
    observer=ROOT/'scripts/arena_prepare_observer.rs'; supplement=ROOT/'scripts/arena_melee_observer.rs'
    driver=observer.read_text().replace('//!','//')
    needle='            values.extend(snapshot(&prep));'
    if driver.count(needle)!=1:raise ValueError('observer insertion marker changed')
    driver=driver.replace(needle,needle+'\n            observe_melee_phases(name, t, &prep, &inputs);')
    main=canonical/'main.rs'
    main.write_text('pub mod catalog; pub mod economy; pub mod math; pub mod maps; pub mod simulation;\n'+lib[lib.index(marker):]+driver+supplement.read_text().replace('//!','//'))
    command=['rustc',f'+{args.toolchain}','--edition=2024','-C','opt-level=1','-C','debug-assertions=yes','-C','overflow-checks=yes',str(main),'-L',f'dependency={dependency.parent}','--extern',f'sha2={dependency}','-o',str(canonical/'observe')]
    with (out/'compile.log').open('wb') as log:subprocess.run(command,stdout=log,stderr=subprocess.STDOUT,check=True)
    maps=subprocess.run([str(canonical/'observe'),'--maps'],capture_output=True,text=True,check=True).stdout
    fixtures=ROOT/'crates/iroha_core_privacy/tests/fixtures'
    if maps.encode()!=(fixtures/'arena_prepare_maps.txt').read_bytes():raise ValueError('canonical maps differ')
    cases=build_cases(maps)
    text=''.join(name+' '+' '.join(map(str,sum(sum(cs,[]),[])+base.flat(b)))+'\n' for name,b,cs in cases)
    (out/'inputs.txt').write_text(text)
    result=subprocess.run([str(canonical/'observe')],input=text,text=True,capture_output=True)
    (out/'observer-stderr.log').write_text(result.stderr); result.check_returncode()
    supported=[n for n,_,_ in cases if not n.startswith('reject-')]
    if len(result.stdout.splitlines())!=len(cases):raise ValueError('incomplete boundary capture')
    phase_lines=result.stderr.splitlines()
    if [(l.split()[0],int(l.split()[1])) for l in phase_lines] != [(n,t) for n in supported for t in range(2)]:raise ValueError('phase inventory differs')
    if any(len(l.split())!=130 for l in phase_lines):raise ValueError('phase field inventory differs')
    if hashes!={n:base.digest(source/n) for n in base.SOURCES}:raise ValueError('canonical source changed during capture')
    for n in base.SOURCES:
        if not (canonical/n).read_bytes().startswith((source/n).read_bytes()):raise ValueError('canonical body changed')
    fixture=out/'arena_melee_reference.txt'; fixture.write_text(result.stdout)
    phases=out/'arena_melee_intermediates.txt'; phases.write_text(result.stderr)
    meta={'schema':'iroha.arena.melee-reference.v1','arena_revision':revision,'canonical_sources':hashes,
          'cases':len(cases),'supported_cases':len(supported),'rejected_cases':[n for n,_,_ in cases if n.startswith('reject-')],
          'fixture_sha256':base.digest(fixture),'intermediates_sha256':base.digest(phases),'maps_fixture_sha256':base.digest(fixtures/'arena_prepare_maps.txt'),
          'observer_source_sha256':base.digest(observer),'supplement_source_sha256':base.digest(supplement),'capture_script_sha256':base.digest(Path(__file__)),
          'capture_base_sha256':base.digest(Path(base.__file__)),'observer_main_sha256':base.digest(main),'observer_binary_sha256':base.digest(canonical/'observe'),
          'sha2_rlib_sha256':base.digest(dependency),'command':command,'virtual_ray_convention':VIRTUAL_RAY,
          'transforms':['append access wrappers to original prepare/gather/resolve methods; original computational bodies byte unchanged','insert independent phase observation in the observer driver only'],
          'intermediate_layout':'name tick; gather[2][9]; ordered contact players[2][2][27]; dealt[2]',
          'scope':'independent original World and phase observations; no native proof, Core authority, admission or full match qualification'}
    (out/'arena_melee_reference.json').write_text(json.dumps(meta,indent=2)+'\n')
    if args.update_fixtures:
        for name in ('arena_melee_reference.txt','arena_melee_intermediates.txt','arena_melee_reference.json'):shutil.copyfile(out/name,fixtures/name)
    print(json.dumps({'cases':len(cases),'supported':len(supported),'output':str(out)}))
    return 0

if __name__=='__main__':raise SystemExit(main())
