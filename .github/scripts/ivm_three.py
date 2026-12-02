"""Measure the exact three in-order registered List workloads against August on one VM."""
import hashlib,json,os,runpy,shutil,statistics,math,subprocess,sys
from pathlib import Path
ws=Path(os.environ['GITHUB_WORKSPACE']); root=ws/'candidate'; hist=ws/'baseline'; report=ws/'report'; scripts=ws/'diagnostic/.github/scripts'
inputs=json.loads((scripts/'ivm_three_inputs.json').read_bytes())
p=runpy.run_path(str(root/'scripts/check_kotodama_perf.py')); t=runpy.run_path(str(root/'scripts/kotodama_candidate_benches.py')); cf=runpy.run_path(str(scripts/'ivm_list_controls.py'))
names=['kotodama_list_get_64','kotodama_list_try_set_64','kotodama_list_try_push_pop_64']
base='fc09b635df385d0488067f09baaa92a8d16fa124'
def git(c,*a):return subprocess.check_output(['git','-C',c,*a],text=True).strip()
def save(f,obj):
    with (report/f).open('x') as fp:json.dump(obj,fp,indent=2,sort_keys=True)
def sha(q):
    with q.open('rb') as fp:return hashlib.file_digest(fp,'sha256').hexdigest()
def check():
    assert git(root,'rev-parse','HEAD')==inputs['source']==os.environ['CANDIDATE'] and git(root,'rev-parse','HEAD^{tree}')==inputs['tree'] and git(root,'rev-parse','HEAD^')==inputs['parent']
    for f,h in inputs['inputs'].items():assert sha(root/f)==h
    assert git(hist,'rev-parse','HEAD')==base and git(hist,'rev-parse','HEAD^{tree}')==inputs['baseline_tree']
    p['validate_candidate_provenance'](root,inputs['source']);p['validate_baseline_provenance'](hist,tuple(root/f for f in p['BENCHMARK_SOURCE_PATHS']))
    assert p['MAX_REGRESSION']==0.05 and set(names).issubset(p['REGRESSION_BENCHMARKS'])
    for c in [hist,root]:
        s=(c/'crates/ivm/benches/bench_kotodama.rs').read_text()
        pos=[s.index('c.bench_function("'+n+'"') for n in names]
        assert pos==sorted(pos) and 'let mut vm' in s[s.index('fn bench_bounded_lists('):pos[0]]
def build(rev):
    check();current=rev=='candidate';c=root if current else hist
    if not current:
        report.mkdir()
        save('boot.json',{'id':Path('/proc/sys/kernel/random/boot_id').read_text().strip(),'rustc':subprocess.check_output(['rustc','-vV'],text=True),'runner':os.environ['RUNNER_NAME'],'image':os.environ['ImageVersion']})
        shutil.copyfile(scripts/'ivm_three_inputs.json',report/'source-preimages.json')
    assert Path('/proc/sys/kernel/random/boot_id').read_text().strip()==json.loads((report/'boot.json').read_bytes())['id']
    target=Path(os.environ['CARGO_TARGET_DIR']);criterion=ws/('criterion-'+rev);env={**os.environ,'CRITERION_HOME':str(criterion)}
    assert not criterion.exists()
    command=['cargo','bench','--locked','--jobs','1','-p','ivm','--bench','bench_kotodama']
    with (report/(rev+'-build.jsonl')).open('xb') as fp:
        subprocess.run([*command,'--no-run','--message-format=json-render-diagnostics'],cwd=c,env=env,stdout=fp,check=True)
    rows=[json.loads(line) for line in (report/(rev+'-build.jsonl')).read_bytes().splitlines()]
    art=t['artifact'](rows,c,target,'ivm','bench_kotodama',[],False)
    save(rev+'-artifact.json',art)
    cf['qualify'](c,target,report,rev,art,rows)
    slot='candidate' if current else 'base'
    subprocess.run([*command,'--','^kotodama_list_(get|try_set|try_push_pop)_64$','--save-baseline',slot],env=env,cwd=c,check=True)
    assert {q.parent.parent.name for q in criterion.glob('*/'+slot+'/sample.json')}==set(names)
    for n in names:
        saved=criterion/n/slot
        for f in ['sample.json','estimates.json','benchmark.json']:assert (saved/f).read_bytes()==(criterion/n/'new'/f).read_bytes()
        shutil.copytree(saved,report/'samples'/rev/n)
    assert sha(Path(art['executable']))==art['executable_sha256'] and sha(Path(art['executable']).with_suffix('.d'))==art['dep_info_sha256']
    assert not git(c,'status','--porcelain=v1','--untracked-files=all')
def compare():
    check();values={}
    for rev in ['frozen','candidate']:
        values[rev]={}
        for n in names:
            q=report/'samples'/rev/n;raw=json.loads((q/'sample.json').read_bytes());est=json.loads((q/'estimates.json').read_bytes())['median']['point_estimate']
            assert len(raw['times'])==len(raw['iters'])==100
            med=statistics.median(t/i for i,t in zip(raw['iters'],raw['times'],strict=True));assert math.isclose(med,est,rel_tol=1e-12)
            values[rev][n]=med
    rows=p['compare_samples'](values['frozen'],values['candidate']);save('comparison.json',{'source':inputs['source'],'baseline':base,'rows':[vars(x)|{'change':x.change} for x in rows]})
    print(p['render'](rows),flush=True);p['enforce'](rows,p['MAX_REGRESSION'])
if sys.argv[1]=='compare':compare()
else:build(sys.argv[1])
