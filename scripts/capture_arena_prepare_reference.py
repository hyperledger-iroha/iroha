#!/usr/bin/env python3
"""Capture full canonical preparation/tick boundaries without a Cargo/native rebuild.

Requires an explicit SORA Arena checkout, Rust 1.93.1 and a compatible cached sha2
rlib. Copies and hashes original reference source; appends only an observer access
wrapper. Never edits the Arena tree. Creates a fresh output directory and writes
candidate fixtures there; --update-fixtures explicitly installs them in this tree.
No native proof or consensus authority is claimed by these observations.
"""
from __future__ import annotations
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]
SOURCES = ('catalog.rs','economy.rs','math.rs','maps.rs','simulation.rs',
           'simulation/abilities.rs','simulation/respawn.rs','simulation/hazards.rs',
           'simulation/state.rs','simulation/tick.rs','simulation/objectives.rs','lib.rs')

def digest(path):
 return hashlib.sha256(path.read_bytes()).hexdigest()

def ctl(button=0,x=0,y=0,yaw=12345,pitch=-6789):
 return [button,0,x%256,y%256,yaw%256,yaw//256,pitch%256,(pitch%65536)//256]
def boundary(map=0,tick=300):
 g=[0,map,36000,1000,0,0,tick,0,0,117,0,73,91,1,-17,1,1234,2,57,0,0]
 ps=[]
 for s in range(2):
  ps.append([s,0,1,-1800 if s==0 else 1800,400 if s==0 else -400,24,-16,32000+s,-1357,119,71-s,1,0,11+s,177+s,7,1,7,0,0,17+s,9+s,12,255,255,0,35+s])
 aa=[[1000,4,800,4,200,0,13+s,7+s,3+s] for s in range(2)]
 hist=[[max(0,tick-301),0,1,9],[max(0,tick-300),1,0,11],[tick,0,1,13],[tick,1,0,17]]
 return g,ps,aa,hist

def build_cases(maps_text):
 cases=[]
 def add(name,b,controls):cases.append((name,b,controls))
 for m in range(4):
  for c in range(6):
   b=boundary(m)
   for s in range(2):
    q=b[1][s];q[1]=c;q[2]=c*2+1;q[9]=[125,100,100,150,125,110][c]-3;q[22]=12+c
   add(f'map{m}-class{c}-motion',b,[[ctl(8,127,-83,65535),ctl(4,-127,127,1)],[ctl(1,-91,127,32769,16384),ctl(0,127,127,49152,-16384)]])
 for field,values in {13:[0,1,65535],14:[0,1,65535],18:[1,2,65535],20:[0,65534,65535],21:[0,1],25:[1,2,65535],26:[0,1,65535],10:[0,1,99,100],6:[-500,-499,0,180]}.items():
  for v in values:
   b=boundary();b[1][0][field]=v
   add(f'boundary-f{field}-{v}',b,[[ctl(4,127,0),ctl()],[ctl(0,0,127),ctl()]])
 for button in [0,2,4,6,32,36,34]:
  b=boundary();b[1][0][18]=1
  add(f'reload-interrupt-{button}',b,[[ctl(button),ctl()],[ctl(button),ctl()]])
 for weapon in [5,6,14,15]:
  b=boundary();c=weapon//2 if weapon<12 else weapon-12;q=b[1][0];q[1]=c;q[2]=weapon;q[22]=12+c;q[9]=[125,100,100,150,125,110][c]-2;q[13]=0;q[15]=0;q[16]=255
  add(f'charge-{weapon}',b,[[ctl(1),ctl()],[ctl(1),ctl()]])
 for yaw in [0,1,8191,8192,16383,16384,32767,32768,32769,49151,49152,65535]:
  b=boundary();b[1][0][5]=0;b[1][0][6]=0
  add(f'jump-yaw{yaw}',b,[[ctl(8,127,127,yaw),ctl()],[ctl(0,-127,0,yaw),ctl()]])
 # Actual wall faces and corners, plus each map's boundary clamp.
 for line in maps_text.splitlines():
  a=list(map(int,line.split()));m=a[0];bounds=a[1:5];n=a[37];walls=[a[38+i*6:44+i*6] for i in range(n)]
  for i,w in enumerate(walls[4:12]):
   b=boundary(m);q=b[1][0];q[3]=max(bounds[0]+350,min(bounds[2]-350,w[0]-370));q[4]=max(bounds[1]+350,min(bounds[3]-350,w[1]-370));q[5]=0;q[6]=0
   add(f'wall-m{m}-{i}',b,[[ctl(0,127,-127,0),ctl()],[ctl(0,127,-127,0),ctl()]])
  b=boundary(m);b[1][0][3]=bounds[2]-351;b[1][0][4]=bounds[3]-351
  add(f'clamp-m{m}',b,[[ctl(0,127,-127,0),ctl()],[ctl(0,127,-127,0),ctl()]])

 b=boundary();b[1][1][0]=0
 add('same-team-ffa',b,[[ctl(),ctl()],[ctl(),ctl()]])
 # Exact expiry thresholds and non-default carry fields.
 b=boundary(tick=301);b[3][:]=[[0,0,1,7],[1,1,0,9],[2,0,1,11],[301,1,0,13]]
 add('history-ages301-300-299',b,[[ctl(),ctl()],[ctl(),ctl()]])
 b=boundary(tick=0);b[3][:]=[];b[0][3:5]=[4,1];b[0][9]=0xffffffff
 add('u64-basebond-and-id-limbs',b,[[ctl(),ctl()],[ctl(),ctl()]])
 b=boundary(tick=1);b[0][5]=1;b[0][3:5]=[0,0];b[2][:]=[[0]*9,[0]*9]
 add('offline-zero-economic-state',b,[[ctl(),ctl()],[ctl(),ctl()]])
 # Actual emitted ray/melee attacks with otherwise coherent canonical outputs.
 for button in [1,2]:
  b=boundary();b[1][0][13]=0;b[1][0][21]=9
  add(f'reject-emitted-{button}',b,[[ctl(button,0,0,0,0),ctl()],[ctl(),ctl()]])
 # Close, unprotected ray hit adds a genuine new nonlethal history record.
 b=boundary();b[1][0][3:7]=[0,0,0,0];b[1][1][3:7]=[1000,0,0,0]
 b[1][0][13]=0;b[1][0][21]=0;b[1][1][21]=0
 add('reject-new-nonlethal-history',b,[[ctl(1,0,0,0,0),ctl(0,0,0,32768,0)],[ctl(),ctl()]])
 # Every real hazard: pulse rejects, protected/off-pulse positions are supported.
 for line in maps_text.splitlines():
  a=list(map(int,line.split()));m=a[0];i=38+6*a[37];n=a[i]
  for j in range(n):
   h=a[i+1+7*j:i+8+7*j]
   for label,tick,protection in [('reject-hazard',h[6]*20,1),('protected-hazard',h[6]*20,2),('off-pulse-hazard',h[6]*20+1,0)]:
    b=boundary(m,tick);q=b[1][0];q[3:7]=[(h[0]+h[3])//2,(h[1]+h[4])//2,0,0];q[21]=protection
    add(f'{label}-{m}-{j}',b,[[ctl(),ctl()],[ctl(),ctl()]])
 return cases

def flat(b):
 g,ps,aa,h=b
 return g+sum(ps,[])+sum(aa,[])+[len(h)]+sum(h,[])

def main():
 parser=argparse.ArgumentParser(description=__doc__)
 parser.add_argument('--arena-root',type=Path,required=True)
 parser.add_argument('--output',type=Path,required=True,help='New artifact directory, never overwritten')
 parser.add_argument('--sha2-rlib',type=Path,required=True)
 parser.add_argument('--toolchain',default='1.93.1')
 parser.add_argument('--update-fixtures',action='store_true')
 args=parser.parse_args()
 arena=args.arena_root.resolve(); source=arena/'crates/arena-core/src'
 dependency=args.sha2_rlib.resolve()
 if not dependency.is_file(): parser.error('sha2 rlib is missing')
 out=args.output.resolve();out.mkdir(parents=True,exist_ok=False)
 canonical=out/'canonical';canonical.mkdir()
 hashes={name:digest(source/name) for name in SOURCES}
 for name in SOURCES:
  target=canonical/name;target.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(source/name,target)
 with (canonical/'simulation/tick.rs').open('a') as f:
  f.write('\npub(super) fn observe_prepare(w:&mut World, inputs:&[Input]) { w.prepare_players(inputs); }\n')
 with (canonical/'simulation.rs').open('a') as f:
  f.write('\nimpl World { pub fn observed_prepare(&mut self, inputs:&[Input]) { tick::observe_prepare(self,inputs); } }\n')
 lib=(canonical/'lib.rs').read_text()
 marker='pub const ABI_VERSION:'
 if lib.count(marker)!=1: raise ValueError('canonical constants marker changed')
 observer=ROOT/'scripts/arena_prepare_observer.rs'
 # The observer starts with module docs; turn them into ordinary comments when appended.
 helper=observer.read_text().replace('//!','//')
 main=canonical/'main.rs'
 main.write_text('pub mod catalog; pub mod economy; pub mod math; pub mod maps; pub mod simulation;\n'+lib[lib.index(marker):]+helper)
 command=['rustc',f'+{args.toolchain}','--edition=2024','-C','opt-level=1','-C','debug-assertions=yes','-C','overflow-checks=yes',str(main),'-L',f'dependency={dependency.parent}','--extern',f'sha2={dependency}','-o',str(canonical/'observe')]
 with (out/'compile.log').open('wb') as log:
  subprocess.run(command,stdout=log,stderr=subprocess.STDOUT,check=True,timeout=120)
 maps=subprocess.run([str(canonical/'observe'),'--maps'],capture_output=True,text=True,check=True,timeout=30).stdout
 slabs=subprocess.run([str(canonical/'observe'),'--slabs'],capture_output=True,text=True,check=True,timeout=30).stdout
 (out/'arena_prepare_motion_reference.txt').write_text(slabs)
 cases=build_cases(maps)
 text=''.join(name+' '+' '.join(map(str,sum(sum(cs,[]),[])+flat(b)))+'\n' for name,b,cs in cases)
 (out/'inputs.txt').write_text(text)
 result=subprocess.run([str(canonical/'observe')],input=text,text=True,capture_output=True,timeout=30)
 (out/'observer-stderr.log').write_text(result.stderr)
 result.check_returncode()
 if len(result.stdout.splitlines())!=len(cases):raise ValueError('incomplete capture')
 if hashes!={name:digest(source/name) for name in SOURCES}:raise ValueError('canonical source changed during capture')
 (out/'arena_prepare_maps.txt').write_text(maps)
 (out/'arena_prepare_reference.txt').write_text(result.stdout)
 meta={'schema':'iroha.arena.prepare-reference.v1',
       'arena_revision':subprocess.check_output(['git','-C',str(arena),'rev-parse','HEAD'],text=True).strip(),
       'canonical_sources':hashes,'cases':len(cases),'supported_cases':sum(not name.startswith('reject-') for name,_,_ in cases),
       'rejected_cases':[name for name,_,_ in cases if name.startswith('reject-')],
       'fixture_sha256':digest(out/'arena_prepare_reference.txt'),'maps_fixture_sha256':digest(out/'arena_prepare_maps.txt'),
       'motion_fixture_sha256':digest(out/'arena_prepare_motion_reference.txt'),'motion_cases':len(slabs.splitlines()),
       'observer_source_sha256':digest(observer),'capture_script_sha256':digest(Path(__file__)),
       'observer_main_sha256':digest(main),'observer_binary_sha256':digest(canonical/'observe'),
       'sha2_rlib_sha256':digest(dependency),'command':command,
       'transforms':['append prepare_players observer wrapper; original computational bodies byte unchanged'],
       'layout':'name; 32 control bytes; five boundaries each globals21 + players2x27 + accounts2x9 + history_length + ordered records4',
       'scope':'canonical source observations only; no CPU/native proof or Core admission claim',
       'full_world_profile_qualified':False}
 (out/'arena_prepare_reference.json').write_text(json.dumps(meta,indent=2)+'\n')
 if args.update_fixtures:
  destination=ROOT/'crates/iroha_core_privacy/tests/fixtures'
  for name in ('arena_prepare_maps.txt','arena_prepare_motion_reference.txt','arena_prepare_reference.txt','arena_prepare_reference.json'):shutil.copyfile(out/name,destination/name)
 print(json.dumps({'cases':len(cases),'supported':meta['supported_cases'],'rejected':len(meta['rejected_cases']),'output':str(out)}))
 return 0

if __name__=='__main__':
 raise SystemExit(main())
