"""Measure unchanged registered IVM workloads with both pinned checkouts on one hosted runner."""
import json, os, runpy, shutil, sys
from pathlib import Path
ws=Path(os.environ["GITHUB_WORKSPACE"])
root=ws/"candidate"; report=ws/"report"; target=ws/"target-kotodama-perf"
criterion=Path(os.environ["CRITERION_HOME"]); base=ws/"baseline"
expected=os.environ["CANDIDATE"]
p=runpy.run_path(str(root/"scripts/check_kotodama_perf.py"))
t=runpy.run_path(str(root/"scripts/kotodama_candidate_benches.py"))
ssa_names={"kotodama_phase_ssa_construct","kotodama_phase_ssa_optimize","kotodama_phase_de_ssa"}
names=tuple(n for n in p["REGRESSION_BENCHMARKS"] if n!="kotodama_core_runtime_warm_add" and not n.startswith("typed_core_query_"))
assert len(names)==40 and ssa_names <= set(names)
def check():
    p["validate_candidate_provenance"](root,expected)
    p["validate_baseline_provenance"](base,tuple(root/f for f in p["BENCHMARK_SOURCE_PATHS"]))
def save(name,v):
    with (report/name).open("x") as f:json.dump(v,f,indent=2,sort_keys=True)
def main():
    mode=sys.argv[1];check()
    if mode=="prepare":
        report.mkdir()
        digest=t["prepare"]("ivm",ws/"bundle",expected)
        data=t["load"](ws/"bundle/manifest.json")
        assert data["source"]==t["source_identity"](root,expected)
        save("candidate-manifest.json",data)
        save("candidate-receipt.json",{"digest":digest,"boot_id":Path("/proc/sys/kernel/random/boot_id").read_text().strip()})
        (target/"release").rename(ws/"candidate-build")
    elif mode=="baseline":
        rows=[json.loads(s) for s in (report/"frozen-build.jsonl").read_bytes().splitlines()]
        art=t["artifact"](rows,base,ws/"target-kotodama-baseline","ivm","bench_kotodama",[],False)
        save("frozen-artifact.json",art)
    elif mode=="measure":
        orig=p["read_criterion_base"](criterion,names)
        assert not any(criterion.rglob("candidate"))
        for slot in criterion.glob("*/new"):shutil.rmtree(slot)
        receipt=t["load"](report/"candidate-receipt.json")
        assert receipt["boot_id"]==Path("/proc/sys/kernel/random/boot_id").read_text().strip()
        frozen=t["load"](report/"frozen-artifact.json")
        assert t["sha"](Path(frozen["executable"]))==frozen["executable_sha256"]
        actual=t["measure"]("ivm",ws/"bundle",expected,receipt["digest"])
        save("measured.json",actual)
        meas=p["read_current_samples"](criterion,names)
        rows=p["compare_samples"](orig,meas)
        for name in names:
            assert (criterion/name/"candidate/estimates.json").read_bytes()==(criterion/name/"new/estimates.json").read_bytes()
            for slot in ["base","candidate","new"]:shutil.copytree(criterion/name/slot,report/"samples"/name/slot)
        print(p["render"](rows),flush=True)
        save("comparison.json",{"base":p["BASELINE_SHA"],"candidate":expected,"rows":[vars(row)|{"change":row.change} for row in rows]})
        p["enforce"]([r for r in rows if r.name in ssa_names],p["MAX_REGRESSION"])
    else:raise ValueError(mode)
main()
