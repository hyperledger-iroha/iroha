"""Run the unchanged registered IVM benchmarks on stock and the isolated compiler prototype."""
from pathlib import Path
from contextlib import ExitStack
import hashlib,json,os,runpy,shutil,subprocess,sys
ROOT=Path.cwd()
WS=Path(os.environ['GITHUB_WORKSPACE']); OUT=WS/'report'
TRIAL=os.environ['TRIAL']; STOCK=os.environ['STOCK']; TARGET=Path(os.environ['CARGO_TARGET_DIR'])
CRIT=Path(os.environ['CRITERION_HOME'])
LANES={'stock':STOCK,'trial':TRIAL}
NAMES=('kotodama_list_semantic_64','kotodama_list_lower_64','kotodama_phase_semantic','kotodama_phase_ir_lower')
FILES={'crates/kotodama_lang/src/semantic.rs','crates/kotodama_lang/src/semantic/effect_sites.rs','crates/kotodama_lang/src/semantic/specification.rs','crates/kotodama_lang/src/result_use.rs'}
def check(c,msg):
 if not c: raise ValueError(msg)
def git(*cmd):
 return subprocess.check_output(['git',*cmd],text=True).strip()
def save(p,v):
 with p.open('x') as f: json.dump(v,f,indent=2,sort_keys=True)
def tools():return runpy.run_path(str(ROOT/'scripts/kotodama_candidate_benches.py'))
def metrics():return runpy.run_path(str(ROOT/'scripts/check_kotodama_perf.py'))
def checkout(rev):
 git('checkout','-q','--detach',rev);check(git('rev-parse','HEAD')==rev and not git('status','--porcelain','--untracked-files=all'),'dirty or incorrect revision')
def qualify(t,rev):
 p=metrics();p['validate_candidate_provenance'](ROOT,rev)
 check(t['sha'](ROOT/'Cargo.lock')=='ab7e314cc0c9543e0805d319ae090641e7da8cb5fdd586bbcd0a929c3a75fd31','candidate original lock')
 p['validate_baseline_provenance'](baseline_root=WS/'baseline',candidate_sources=tuple(ROOT/f for f in p['BENCHMARK_SOURCE_PATHS']))
def main():
 cmd=sys.argv[1];t=tools()
 if cmd=='prepare':
  OUT.mkdir(); check(set(git('diff','--name-only',STOCK,TRIAL).splitlines())==FILES,'isolated compiler patch inputs')
  receipts={}
  original=t['prepare'].__globals__['cargo_records']
  for name,rev in LANES.items():
   checkout(rev);qualify(t,rev);bundle=WS/('bundle-'+name)
   def capture(args):
    rows=original(args)
    if '--no-run' in args:
     fresh=[r for r in rows if r['reason']=='compiler-artifact' and r['fresh'] is False]
     for n in ['kotodama_lang','bench_kotodama']:
      check(sum(r['target']['name']==n for r in fresh)==1,'missing fresh '+n)
     save(OUT/(name+'-cargo.json'),rows)
    return rows
   t['prepare'].__globals__['cargo_records']=capture
   digest=t['prepare']('ivm',bundle,rev);m=t['load'](bundle/'manifest.json')
   check(m['artifact']['source_sha256']==t['sha'](ROOT/'crates/ivm/benches/bench_kotodama.rs'),'timed source')
   receipts[name]={'manifest_sha256':digest,'binary_sha256':m['artifact']['executable_sha256'],'source':m['source'],'compiler_files':{f:t['sha'](ROOT/f) for f in sorted(FILES)}}
   shutil.copyfile(bundle/'manifest.json',OUT/(name+'-manifest.json'))
  check(receipts['stock']['binary_sha256']!=receipts['trial']['binary_sha256'],'aliased benchmark executable')
  save(OUT/'paired-builds.json',receipts)
  (TARGET/'release').rename(WS/'warm-release')
 elif cmd=='measure':
  receipts=t['load'](OUT/'paired-builds.json')
  for name in ['stock','trial']:
   rev=LANES[name];checkout(rev);qualify(t,rev)
   check(not CRIT.exists(),'stale samples')
   t['measure']('ivm',WS/('bundle-'+name),rev,receipts[name]['manifest_sha256'])
   for n in NAMES:
    estimates=CRIT/n/'candidate/estimates.json'
    check(estimates.read_bytes()==(CRIT/n/'new/estimates.json').read_bytes(),'stale current evidence')
   CRIT.rename(OUT/(name+'-criterion'))
   shutil.rmtree(TARGET/'release')
  p=metrics();read=p['read_current_samples']
  rows=p['compare_samples'](read(OUT/'stock-criterion',NAMES),read(OUT/'trial-criterion',NAMES))
  print(p['render'](rows),flush=True)
  save(OUT/'comparison.json',[vars(x)|{'change':x.change} for x in rows])
 elif cmd=='profile':
  (WS/'warm-release').rename(TARGET/'release')
  for name,rev in LANES.items():
   checkout(rev);qualify(t,rev)
   manifest=ROOT/'crates/ivm/Cargo.toml';lib=ROOT/'crates/kotodama_lang/src/lib.rs';bench=ROOT/'crates/ivm/benches/compiler_list_profile.rs'
   original=ROOT/'crates/ivm/benches/bench_kotodama.rs';registered=original.read_text()
   body=registered[registered.index('fn bounded_list_source()'):].split('\n}\n',1)[0]+'\n}\n'
   addition=(WS/'diagnostic/.github/scripts/compiler_list_profile.rs').read_text()
   with ExitStack() as cleanup:
    lib.write_text(lib.read_text()+'\n#[doc(hidden)] pub fn measure_resident<T: Send>(operation: impl FnOnce()->T+Send)->T { session::run_with_compiler_stack(operation).unwrap() }\n')
    manifest.write_text(manifest.read_text()+'\n[[bench]]\nname="compiler_list_profile"\nharness=false\n')
    bench.write_text("//! Profile real List compiler inputs on the caller and reserved compiler worker.\n"+body+addition);cleanup.callback(bench.unlink);cleanup.callback(git,'restore','--',str(manifest),str(lib))
    with (OUT/(name+'-resident.log')).open('wb') as log:
     subprocess.run(['cargo','bench','--locked','--jobs','1','-p','ivm','--bench','compiler_list_profile'],stdout=log,check=True)
  checkout(STOCK)
if __name__=='__main__':main()
