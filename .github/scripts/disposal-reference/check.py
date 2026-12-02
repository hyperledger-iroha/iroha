"""Verify the exact Rust input/executable and all samples from the isolated three-way replay."""
import hashlib, json, os, re, runpy, sys, shutil, subprocess
from pathlib import Path
h=Path(__file__).resolve().parent; ws=Path(os.environ['GITHUB_WORKSPACE']); out=ws/'report'; criterion=Path(os.environ['CRITERION_HOME'])
w=runpy.run_path(str(h/'wrapper.py'))
names=['kotodama_runtime_phase_dirty_reset','kotodama_runtime_phase_execute_prepared']
sha=lambda path:hashlib.sha256(path.read_bytes()).hexdigest()
def save(path,data):
 with path.open('x') as f:json.dump(data,f,indent=2,sort_keys=True)
def evidence(slot):
 for n in names:
  new=criterion/n/'new'; selected=criterion/n/slot
  assert (new/'estimates.json').read_bytes()==(selected/'estimates.json').read_bytes()
  assert len(json.loads((new/'sample.json').read_bytes())['iters'])==100
  target=out/'criterion'/n/slot;shutil.copytree(selected,target)
 if slot!='candidate':
  for new in criterion.glob('*/new'):shutil.rmtree(new)
def build_receipt(slot,stage):
 root=ws/('september' if slot=='disposal-base' else 'baseline')
 froot=Path(os.environ['CARGO_TARGET_DIR'])/'release/deps'
 lines=(out/(slot+'-'+stage+'.log')).read_text().splitlines()
 cargo=[json.loads(x) for x in lines if x.startswith('{"reason":')]
 rows=[r for r in cargo if r['reason']=='compiler-artifact' and r['target']['name']=='bench_kotodama']
 assert len(rows)==1 and cargo[-1]=={'reason':'build-finished','success':True}
 r,=rows;exe=Path(r['executable']); original=root/'crates/ivm/benches/bench_kotodama.rs'; effective=Path(os.environ['FROZEN_FIXTURE']) if slot=='disposal-base' else original
 assert r['fresh']==(stage=='measurement') and r['target']['kind']==['bench'] and r['target']['src_path']==str(original) and r['manifest_path']==str(root/'crates/ivm/Cargo.toml') and exe.parent==froot and r['filenames']==[str(exe)]
 dep=exe.with_suffix('.d');rules=[x for x in dep.read_text().splitlines() if x.startswith(str(exe)+': ')]
 assert len(rules)==1
 inputs={Path(p) if Path(p).is_absolute() else root/p for p in rules[0].split(': ',1)[1].split()}
 assert effective in inputs
 if slot=='disposal-base':
  assert original not in inputs and effective.read_bytes()==w['verify'](root)
 rev=subprocess.check_output(['git','-C',root,'rev-parse','HEAD'],text=True).strip()
 assert rev==(w['REV'] if slot=='disposal-base' else 'fc09b635df385d0488067f09baaa92a8d16fa124')
 record={'revision':rev,'lock_sha256':sha(root/'Cargo.lock'),'original_sha256':sha(original),'effective_sha256':sha(effective),'executable':str(exe),'executable_sha256':sha(exe),'dep_info_sha256':sha(dep),'features':r['features'],'profile':r['profile']}
 target=out/(slot+'-artifact.json')
 if stage=='build':
  save(target,record);shutil.copyfile(dep,out/(slot+'.d'));shutil.copyfile(original,out/(slot+'-original.rs'));shutil.copyfile(effective,out/(slot+'-effective.rs'))
 else:
  assert json.loads(target.read_bytes())==record
  for n in names:assert any(f'Benchmarking {n}: Analyzing' in ln for ln in lines)
  evidence(slot)
def finish():
 policy=runpy.run_path(str(ws/'candidate/scripts/check_kotodama_perf.py'))
 evidence('candidate')
 medians={slot:{n:policy['read_criterion_median'](out/'criterion'/n/slot/'estimates.json') for n in names} for slot in ['base','disposal-base','candidate']}
 rows=policy['compare_samples'](medians['disposal-base'],medians['candidate'])
 save(out/'three-way.json',{'medians_ns':medians,'change':{r.name:r.change for r in rows},'threshold':.05,'source':json.loads((out/'provenance.json').read_bytes()),'historical_builds':{slot:json.loads((out/(slot+'-artifact.json')).read_bytes()) for slot in ('base','disposal-base')}})
 print(json.dumps(medians,indent=2),flush=True);print(policy['render'](rows),flush=True);policy['enforce'](rows,.05)
if sys.argv[1]=='finish':finish()
else:build_receipt(*sys.argv[1:])
