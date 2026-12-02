"""Measure unchanged registered IVM workloads with both pinned checkouts on one hosted runner."""
import hashlib, json, os, runpy, shutil, subprocess, sys
from pathlib import Path
ws=Path(os.environ["GITHUB_WORKSPACE"])
root=ws/"candidate"; report=ws/"report"; target=ws/"target-kotodama-perf"
criterion=Path(os.environ["CRITERION_HOME"]); base=ws/"baseline"
expected=os.environ["CANDIDATE"]
p=runpy.run_path(str(root/"scripts/check_kotodama_perf.py"))
t=runpy.run_path(str(root/"scripts/kotodama_candidate_benches.py"))
disposal={"kotodama_runtime_phase_dirty_reset","kotodama_runtime_phase_execute_prepared"}
names=tuple(n for n in p["REGRESSION_BENCHMARKS"] if n!="kotodama_core_runtime_warm_add" and not n.startswith("typed_core_query_"))
required=set(names)-disposal
assert len(names)==len(set(names))==40 and len(required)==38 and p["MAX_REGRESSION"]==0.05 and p["LIST_SUGAR_MAX_SLOWDOWN"]==0.0
def check():
    p["validate_candidate_provenance"](root,expected)
    inputs=t["load"](ws/"diagnostic/.github/scripts/combined_ivm_38_inputs.json")
    parent=inputs["parent"]
    assert inputs["source"]==expected
    def git(*args):return subprocess.check_output(["git","-C",root,*args])
    assert git("rev-parse","HEAD^").decode().strip()==parent
    assert git("rev-parse","HEAD^{tree}").decode().strip()==inputs["tree"]
    for path,digest in inputs["qualification_sources"].items():assert t["sha"](root/path)==digest
    assert set(git("diff","--name-only",parent,"HEAD").decode().splitlines())==set(inputs["files"])
    for path,seal in inputs["files"].items():
        assert hashlib.sha256(git("show",parent+":"+path)).hexdigest()==seal["preimage_sha256"]
        assert t["sha"](root/path)==seal["postimage_sha256"]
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
        shutil.copyfile(ws/"diagnostic/.github/scripts/combined_ivm_38_inputs.json",report/"source-preimages.json")
        (target/"release").rename(ws/"candidate-build")
    elif mode=="baseline":
        rows=[json.loads(s) for s in (report/"frozen-build.jsonl").read_bytes().splitlines()]
        art=t["artifact"](rows,base,ws/"target-kotodama-baseline","ivm","bench_kotodama",[],False)
        save("frozen-artifact.json",art)
        assert art["source_sha256"]==t["sha"](base/"crates/ivm/benches/bench_kotodama.rs")
    elif mode=="measure":
        # This diagnostic measures only the complete August invocation. The two
        # disposal rows remain explicit evidence pending separate September qualification.
        assert not any(criterion.rglob("erasure-base")) and not any(criterion.rglob("query-base"))
        orig={name:p["read_criterion_median"](criterion/name/"base/estimates.json") for name in names}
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
        save("comparison.json",{"base":p["BASELINE_SHA"],"candidate":expected,"rows":[vars(row)|{"change":row.change,"august_gate":row.name in required} for row in rows]})
        p["enforce_list_sugar"](meas)
        p["enforce"]([r for r in rows if r.name in required],p["MAX_REGRESSION"])
    else:raise ValueError(mode)
main()
