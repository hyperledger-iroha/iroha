"""A/B source-identified compiler variants and original IVM baseline on a single runner."""
from pathlib import Path
import hashlib,json,os,runpy,shutil,subprocess,sys
ws=Path(os.environ['GITHUB_WORKSPACE']);root=ws/'candidate';report=ws/'report';target=ws/'target-kotodama-perf';base=ws/'baseline';criterion=Path(os.environ['CRITERION_HOME'])
plan=json.loads((ws/'diagnostic/.github/scripts/list_ir_provenance.json').read_bytes()); stock=plan['stock'];inline=plan['inline'];hir=plan['hir'];trial=plan['trial'];lanes=[('stock',stock),('inline',inline),('hir',hir),('trial',trial)]
p=runpy.run_path(str(root/'scripts/check_kotodama_perf.py'));t=runpy.run_path(str(root/'scripts/kotodama_candidate_benches.py'))
names=tuple(n for n in p['REGRESSION_BENCHMARKS'] if n!='kotodama_core_runtime_warm_add' and not n.startswith('typed_core_query_'))
required={'kotodama_list_lower_64','kotodama_list_semantic_64','kotodama_phase_ir_lower'}
assert len(names)==40 and required.issubset(names) and p['MAX_REGRESSION']==0.05
def g(*args):return subprocess.check_output(['git','-C',root,*args])
def sha(x):return hashlib.sha256(x).hexdigest()
def save(name,content):
 with (report/name).open('x') as f:json.dump(content,f,indent=2,sort_keys=True)
def source(rev):
 g('checkout','--detach','-q',rev);p['validate_candidate_provenance'](root,rev);p['validate_baseline_provenance'](base,tuple(root/f for f in p['BENCHMARK_SOURCE_PATHS']))
 assert g('rev-parse','HEAD^{tree}').decode().strip()==plan['trees'][rev]
 for f,n in plan['sources'][rev].items():assert t['sha'](root/f)==n
 assert g('rev-parse',trial+'^').decode().strip()==hir and g('rev-parse',hir+'^').decode().strip()==inline and g('rev-parse',inline+'^').decode().strip()==stock and set(g('diff','--name-only',stock,trial).decode().splitlines())==set(plan['changed'])
def main():
 mode=sys.argv[1];boot=Path('/proc/sys/kernel/random/boot_id').read_text().strip();os.chdir(root)
 if mode=='prepare':
  report.mkdir();save('source-preimages.json',plan);record={}
  original=t['prepare'].__globals__['cargo_records']
  for name,rev in lanes:
   source(rev)
   def capture(args):
    records=original(args)
    if '--no-run' in args:
     fresh=[row['target']['name'] for row in records if row['reason']=='compiler-artifact' and not row['fresh']]
     assert fresh.count('kotodama_lang')==1 and fresh.count('bench_kotodama')==1
     save(name+'-fresh.json',fresh)
    return records
   t['prepare'].__globals__['cargo_records']=capture
   digest=t['prepare']('ivm',ws/('bundle-'+name),rev)
   m=t['load'](ws/('bundle-'+name)/'manifest.json');assert m['source']==t['source_identity'](root,rev)
   record[name]={'digest':digest,'sha':m['artifact']['executable_sha256'],'boot':boot};save(name+'-manifest.json',m)
  assert len({v['sha'] for v in record.values()})==4;save('pair.json',record);(target/'release').rename(ws/'warm-release')
 elif mode=='baseline':
  source(trial)
  rows=[json.loads(s) for s in (report/'frozen-build.jsonl').read_bytes().splitlines()]
  artifact=t['artifact'](rows,base,ws/'target-kotodama-baseline','ivm','bench_kotodama',[],False);assert artifact['source_sha256']==t['sha'](base/'crates/ivm/benches/bench_kotodama.rs')
  save('frozen-artifact.json',artifact)
 elif mode=='measure':
  receipt=t['load'](report/'pair.json');frozen=t['load'](report/'frozen-artifact.json');assert t['sha'](Path(frozen['executable']))==frozen['executable_sha256'];baseline=p['read_criterion_base'](criterion,names);assert not any(criterion.rglob('candidate'))
  for n in names:shutil.copytree(criterion/n/'base',report/'base'/n/'base')
  shutil.rmtree(criterion);all_rows={}
  for name,rev in lanes:
   source(rev);assert receipt[name]['boot']==boot and not criterion.exists();measured=t['measure']('ivm',ws/('bundle-'+name),rev,receipt[name]['digest']);save(name+'-measured.json',measured)
   current=p['read_current_samples'](criterion,names);rows=p['compare_samples'](baseline,current);all_rows[name]=rows
   for n in names:assert (criterion/n/'candidate/estimates.json').read_bytes()==(criterion/n/'new/estimates.json').read_bytes()
   criterion.rename(report/name);shutil.rmtree(target/'release');print(name,p['render'](rows),flush=True)
  save('comparison.json',{n:[vars(row)|{'change':row.change} for row in rows] for n,rows in all_rows.items()})
  p['enforce']([r for r in all_rows['trial'] if r.name in required],p['MAX_REGRESSION'])
 else:raise ValueError(mode)
if __name__=='__main__':main()
