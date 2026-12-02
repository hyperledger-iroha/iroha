"""Record every observed row, even if the canonical unchanged gate reports regressions."""
import json, os, runpy
from pathlib import Path
p=runpy.run_path('candidate/scripts/check_kotodama_perf.py')
criterion=Path(os.environ['CRITERION_HOME'])
names=p['REPRESENTATIVE_BENCHMARKS']
assert len(set(names))==len(names)==46
orig=p['read_criterion_base'](criterion,names); current=p['read_current_samples'](criterion,names)
rows=p['compare_samples'](orig,current)
print(p['render'](rows),flush=True)
failures=[]
for fn,args in [(p['enforce'],(rows,p['MAX_REGRESSION'])),(p['enforce_list_sugar'],(current,))]:
    try: fn(*args)
    except p['GateError'] as e: failures.append(str(e))
result=dict(max_regression=p['MAX_REGRESSION'],list_sugar_ceiling=p['LIST_SUGAR_MAX_SLOWDOWN'],failures=failures,rows=[])
import hashlib
roots={slot:{'revision':rev,'cargo_lock_sha256':hashlib.sha256(Path(folder,'Cargo.lock').read_bytes()).hexdigest()} for slot,rev,folder in [('base','fc09b635df385d0488067f09baaa92a8d16fa124','baseline'),('query-base',p['QUERY_BASELINE_SHA'],'query-baseline')]}
for row in rows:
    slot=p['_baseline_slot'](row.name)
    result['rows'].append(dict(vars(row),change=row.change,slot=slot,baseline=roots[slot]))
with Path('transfer/comparison.json').open('x') as f: json.dump(result,f,indent=2)
