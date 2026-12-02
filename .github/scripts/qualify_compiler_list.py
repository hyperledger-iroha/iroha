"""Measure the original public IVM launch against the authenticated frozen reference."""
from contextlib import ExitStack
from pathlib import Path
import hashlib
import json
import os
import runpy
import shutil
import subprocess
import sys
import zipfile

SIGNED = "4d17da4bac834de9150be280cf2dfcfe2eb97d4e"
MERGE = "e1e5c7688e15394a558450859072238f3553efe1"
TREE = "ac0b7955f3b175c9d7722846602c2dfbffbb7465"
BASE = "fc09b635df385d0488067f09baaa92a8d16fa124"
RUN, JOB, ART = 46786801772, 143138951114, 15561576014
ARCHIVE = "62ffbd4daa9be3601b1d278a33ed1194d75369fa33e6e50b436c45ab42864a22"
MANIFEST = "6e03265a5068b847ee41075ea79c593f1310eb223f4ec837d8242cf2e29d40a3"
REPO = "hyperledger-iroha/iroha"
NAMES = (
 "kotodama_phase_parse", "kotodama_phase_resolved_hir", "kotodama_phase_semantic",
 "kotodama_phase_interface_summary", "kotodama_phase_typed_effect_hir", "kotodama_phase_ir_lower",
 "kotodama_phase_ssa_construct", "kotodama_phase_ssa_optimize", "kotodama_phase_de_ssa",
 "kotodama_phase_codegen", "kotodama_phase_codegen_end_to_end", "kotodama_list_semantic_64",
 "kotodama_list_lower_64", "kotodama_list_get_64", "kotodama_list_try_set_64",
 "kotodama_list_try_push_pop_64", "kotodama_list_contains_64",
 "kotodama_list_comprehension_runtime_64", "kotodama_list_manual_runtime_64",
)

def require(ok, msg):
    if not ok: raise ValueError(msg)

def api(path):
    return json.loads(subprocess.check_output(["gh","api",f"repos/{REPO}/{path}"]))

def save(path, data):
    path.write_text(json.dumps(data, indent=2, sort_keys=True)+"\n")

def initialize():
    ws=Path(os.environ["GITHUB_WORKSPACE"]).resolve()
    os.chdir(ws/"candidate")
    policy=runpy.run_path("scripts/check_kotodama_perf.py")
    transfer=runpy.run_path("scripts/kotodama_candidate_benches.py")
    base,candidate=ws/"baseline",ws/"candidate"
    p=tuple(policy["BENCHMARK_SOURCE_PATHS"])
    bs,cs=tuple(base/f for f in p),tuple(candidate/f for f in p)
    policy["validate_revision_inventories"](bs,cs)
    policy["validate_baseline_provenance"](baseline_root=base,candidate_sources=cs)
    policy["validate_candidate_provenance"](candidate,MERGE)
    require(tuple(n for n in policy["REPRESENTATIVE_BENCHMARKS"] if n.startswith(("kotodama_phase_","kotodama_list_")))==NAMES,"registered row inventory")
    return ws,policy,transfer

def receipt(ws,t,folder):
    r=t["load"](folder/"manifest.json")
    require(t["sha"](folder/"manifest.json")==MANIFEST,"producer manifest digest")
    require(r["lane"]=="ivm" and r["build_attempt"]==1,"producer lane/attempt")
    producer=dict(r["source"]);current=t["source_identity"](ws/"candidate",MERGE)
    require(producer.pop("run")==str(RUN),"producer run")
    require(current.pop("run")==os.environ["GITHUB_RUN_ID"]!=str(RUN),"independent measuring run")
    require(current==producer and producer["tree"]==TREE,"candidate tree, lock, runner image, package path or toolchain differs")
    return r

def archive(ws,t,report,folder):
    job=api(f"actions/jobs/{JOB}"); ar=api(f"actions/artifacts/{ART}"); run=api(f"actions/runs/{RUN}")
    require((job["run_id"],job["head_sha"],job["conclusion"],job["name"])==(RUN,SIGNED,"success","Prepare candidate benchmark (ivm)"),"producer job")
    require((run["path"],run["event"],run["head_sha"],run["run_attempt"])==(".github/workflows/kotodama_perf.yml","pull_request",SIGNED,1),"producer workflow")
    require(ar["id"]==ART and not ar["expired"] and ar["digest"]=="sha256:"+ARCHIVE,"GitHub artifact digest")
    require(ar["name"]==f"kotodama-candidate-ivm-{MERGE}-{RUN}-1" and ar["workflow_run"]["id"]==RUN and ar["workflow_run"]["head_sha"]==SIGNED,"artifact source")
    merge=api(f"git/commits/{MERGE}"); candidate=api(f"git/commits/{SIGNED}")
    require(merge["tree"]["sha"]==candidate["tree"]["sha"]==TREE and [p["sha"] for p in merge["parents"]]==["40ceeefdba4b27b105f60dceafb86fc168c32a61",SIGNED],"GitHub synthetic merge")
    input_zip=folder.parent/"official-ivm.zip"
    with input_zip.open("xb") as f:subprocess.run(["gh","api",f"repos/{REPO}/actions/artifacts/{ART}/zip"],stdout=f,check=True)
    require(t["sha"](input_zip)==ARCHIVE,"downloaded artifact digest")
    folder.mkdir()
    with zipfile.ZipFile(input_zip) as z:
        content=z.read("manifest.json");require(hashlib.sha256(content).hexdigest()==MANIFEST,"downloaded manifest")
        (folder/"manifest.json").write_bytes(content)
        record=receipt(ws,t,folder)
        target=Path(os.environ["CARGO_TARGET_DIR"])
        files=t["needed_files"](record,target)
        remaining={"dep-"+d for d in files.values()}|{"executable","dep-info"}
        require(sorted(z.namelist())==sorted(remaining|{"manifest.json"}),"canonical zip file set")
        for name in sorted(remaining):
            with z.open(name) as src,(folder/name).open("xb") as dst:shutil.copyfileobj(src,dst)
    shutil.copyfile(folder/"manifest.json", report/"official-candidate-manifest.json")
    save(report/"provenance.json",{"signed_source":SIGNED,"effective_commit":MERGE,"tree":TREE,"producer_run":RUN,"producer_job":JOB,"artifact":ART,"archive_sha256":ARCHIVE,"manifest_sha256":MANIFEST,"measuring_run":os.environ["GITHUB_RUN_ID"],"runner":os.environ["RUNNER_NAME"],"boot_id":Path("/proc/sys/kernel/random/boot_id").read_text().strip()})

def replay(ws,t,folder):
    root=ws/"candidate";target=Path(os.environ["CARGO_TARGET_DIR"]);r=receipt(ws,t,folder)
    exe=t["verify_launch"](root,target,"ivm",r);files=t["needed_files"](r,target)
    require({p.name for p in folder.iterdir()}=={"manifest.json","executable","dep-info",*("dep-"+d for d in files.values())},"transferred file set")
    for path,digest in files.items():
        if path not in r["helpers"]:t["install"](Path(path),folder/("dep-"+digest),digest,target)
    art=r["artifact"]; t["install"](exe,folder/"executable",art["executable_sha256"],target)
    t["install"](exe.with_suffix(".d"),folder/"dep-info",art["dep_info_sha256"],target)
    environment={**os.environ,**r["launch"]["env"]}
    with ExitStack() as cleanup:
        for path,digest in r["helpers"].items():
            helper=Path(path);require(not os.path.lexists(helper),"helper collision")
            t["install"](helper,folder/("dep-"+digest),digest,target);cleanup.callback(helper.unlink)
            require(t["linked_files"](helper,environment)==r["helper_libraries"][path],"helper loader")
        require(t["linked_files"](exe,environment)==r["libraries"],"candidate dynamic loader")
        subprocess.run(r["launch"]["argv"],cwd=r["launch"]["cwd"],env=environment,check=True)
        require(t["sha"](exe)==art["executable_sha256"] and all(t["sha"](Path(p))==d for p,d in r["helpers"].items()),"executed object changed")

def main():
    ws,p,t=initialize(); cmd=sys.argv[1]; report=ws/"report";folder=Path(os.environ["RUNNER_TEMP"])/"authenticated-official-ivm"
    criterion=Path(os.environ["CRITERION_HOME"])
    if cmd=="authenticate":
        report.mkdir();require(not criterion.exists(),"dirty Criterion home")
        archive(ws,t,report,folder)
    elif cmd=="base-receipt":
        target=ws/"target-kotodama-baseline";os.chdir(ws/"baseline")
        rows=[json.loads(line) for line in (report/"frozen-build.jsonl").read_bytes().splitlines()]
        art=t["artifact"](rows,ws/"baseline",target,"ivm","bench_kotodama",[],False)
        save(report/"frozen-artifact.json",art)
    elif cmd=="clear":
        art=t["load"](report/"frozen-artifact.json");exe=Path(art["executable"])
        require(t["sha"](exe)==art["executable_sha256"] and t["sha"](exe.with_suffix(".d"))==art["dep_info_sha256"],"frozen executable changed")
        p["read_criterion_base"](criterion,NAMES)
        require(all(not (criterion/name/"candidate").exists() for name in NAMES),"stale candidate evidence")
        for current in criterion.glob("*/new"):shutil.rmtree(current)
        require(not any(criterion.rglob("new")),"stale current evidence")
    elif cmd=="candidate":replay(ws,t,folder)
    elif cmd=="compare":
        orig=p["read_criterion_base"](criterion,NAMES);meas=p["read_current_samples"](criterion,NAMES)
        for n in NAMES:
            require((criterion/n/"candidate/estimates.json").read_bytes()==(criterion/n/"new/estimates.json").read_bytes(),"current/saved mismatch: "+n)
            for slot in ["base","new","candidate"]:
                shutil.copytree(criterion/n/slot,report/"criterion"/n/slot)
        comparisons=p["compare_samples"](orig,meas); print(p["render"](comparisons),flush=True)
        failures=[]
        for fn,args in [(p["enforce"],(comparisons,p["MAX_REGRESSION"])),(p["enforce_list_sugar"],(meas,))]:
            try:fn(*args)
            except p["GateError"] as ex:failures.append(str(ex))
        save(report/"comparison.json",{"signed_source":SIGNED,"candidate":MERGE,"reference":BASE,"threshold":p["MAX_REGRESSION"],"sugar_threshold":p["LIST_SUGAR_MAX_SLOWDOWN"],"rows":[vars(c)|{"change":c.change} for c in comparisons],"failures":failures})
        require(not failures,"\n".join(failures))
    else:raise ValueError(cmd)
if __name__=="__main__":main()
