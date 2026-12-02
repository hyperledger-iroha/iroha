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

def receipt(ws,t,folder,allow_image_change=False):
    r=t["load"](folder/"manifest.json")
    require(t["sha"](folder/"manifest.json")==MANIFEST,"producer manifest digest")
    require(r["lane"]=="ivm" and r["build_attempt"]==1,"producer lane/attempt")
    producer=dict(r["source"]);current=t["source_identity"](ws/"candidate",MERGE)
    require(producer.pop("run")==str(RUN),"producer run")
    require(current.pop("run")==os.environ["GITHUB_RUN_ID"]!=str(RUN),"independent measuring run")
    different={key for key in current.keys()|producer.keys() if current.get(key)!=producer.get(key)}
    require(producer["tree"]==TREE and (not different or (allow_image_change and different=={"image_version"})),f"candidate build environment differs: {sorted(different)}")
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
        record=receipt(ws,t,folder,allow_image_change=True)
        target=Path(os.environ["CARGO_TARGET_DIR"])
        files=t["needed_files"](record,target)
        remaining={"dep-"+d for d in files.values()}|{"executable","dep-info"}
        require(sorted(z.namelist())==sorted(remaining|{"manifest.json"}),"canonical zip file set")
        for name in sorted(remaining):
            with z.open(name) as src,(folder/name).open("xb") as dst:shutil.copyfileobj(src,dst)
    shutil.copyfile(folder/"manifest.json", report/"official-candidate-manifest.json")
    prior_image=record["source"]["image_version"]
    current_image=os.environ["ImageVersion"]
    print(f"Official producer image {prior_image}; measuring image {current_image}", flush=True)
    save(report/"provenance.json",{"producer_image":prior_image,"measuring_image":current_image,"uses_official_executable":prior_image==current_image,"signed_source":SIGNED,"effective_commit":MERGE,"tree":TREE,"producer_run":RUN,"producer_job":JOB,"artifact":ART,"archive_sha256":ARCHIVE,"manifest_sha256":MANIFEST,"measuring_run":os.environ["GITHUB_RUN_ID"],"runner":os.environ["RUNNER_NAME"],"boot_id":Path("/proc/sys/kernel/random/boot_id").read_text().strip()})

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
        argv=r["launch"]["argv"]; require(argv[1:]==["--save-baseline","candidate","--bench"],"canonical candidate launch")
        subprocess.run([argv[0],"^kotodama_runtime_phase_(dirty_reset|execute_prepared)$",*argv[1:]],cwd=r["launch"]["cwd"],env=environment,check=True)
        require(t["sha"](exe)==art["executable_sha256"] and all(t["sha"](Path(p))==d for p,d in r["helpers"].items()),"executed object changed")

def main():
    ws,p,t=initialize(); cmd=sys.argv[1]; report=ws/"report";folder=Path(os.environ["RUNNER_TEMP"])/"authenticated-official-ivm"
    criterion=Path(os.environ["CRITERION_HOME"])
    if cmd=="authenticate":
        report.mkdir();require(not criterion.exists(),"dirty Criterion home")
        archive(ws,t,report,folder)
    elif cmd=="prepare-candidate":
        comparison=t["load"](report/"provenance.json")
        if comparison["uses_official_executable"]:
            print("Official artifact matches the full measuring environment")
        else:
            print("Preparing the exact candidate on the measuring VM after a hosted image change",flush=True)
            target=Path(os.environ["CARGO_TARGET_DIR"]).resolve(); local=folder.with_name("current-image-candidate-ivm")
            require(not (target/"release").exists(),"dirty measuring release target")
            checksum=t["prepare"]("ivm",local,MERGE)
            r=t["load"](local/"manifest.json");original=t["load"](folder/"manifest.json")
            require(r["source"]==t["source_identity"](ws/"candidate",MERGE),"same-VM candidate source receipt")
            require(r["artifact"]["source_sha256"]==original["artifact"]["source_sha256"] and r["artifact"]["profile"]==original["artifact"]["profile"] and r["artifact"]["features"]==original["artifact"]["features"],"canonical benchmark compilation differs")
            require(r["launch"]["argv"]==original["launch"]["argv"] and r["launch"]["cwd"]==original["launch"]["cwd"],"canonical benchmark launch differs")
            shutil.copyfile(local/"manifest.json",report/"measured-candidate-manifest.json")
            save(report/"same-vm.json",{"manifest_sha256":checksum,"boot_id":Path("/proc/sys/kernel/random/boot_id").read_text().strip(),"executable_sha256":r["artifact"]["executable_sha256"],"official_executable_sha256":original["artifact"]["executable_sha256"]})
            require(not any(criterion.glob("*/candidate")),"candidate preparation produced measurements")
            (target/"release").rename(ws/"prepared-kotodama-candidate")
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
    elif cmd=="candidate":
        if t["load"](report/"provenance.json")["uses_official_executable"]:
            replay(ws,t,folder)
        else:
            same_vm=t["load"](report/"same-vm.json")
            require(Path("/proc/sys/kernel/random/boot_id").read_text().strip()==same_vm["boot_id"],"candidate build/measurement VM mismatch")
            root=ws/"candidate"; target=Path(os.environ["CARGO_TARGET_DIR"]); local=folder.with_name("current-image-candidate-ivm")
            require(t["sha"](local/"manifest.json")==same_vm["manifest_sha256"],"same-VM manifest")
            r=t["load"](local/"manifest.json");require(r["source"]==t["source_identity"](root,MERGE),"current source")
            t["verify_launch"](root,target,"ivm",r)
            for path,digest in t["needed_files"](r,target).items():t["install"](Path(path),local/("dep-"+digest),digest,target)
            exe=Path(r["artifact"]["executable"]); t["install"](exe,local/"executable",r["artifact"]["executable_sha256"],target)
            t["install"](exe.with_suffix(".d"),local/"dep-info",r["artifact"]["dep_info_sha256"],target)
            env={**os.environ,**r["launch"]["env"]};require(t["linked_files"](exe,env)==r["libraries"],"local runtime libraries")
            for path,digest in r["helpers"].items():require(t["sha"](Path(path))==digest and t["linked_files"](Path(path),env)==r["helper_libraries"][path],"local helper")
            argv=r["launch"]["argv"];require(argv[1:]==["--save-baseline","candidate","--bench"],"local candidate launch")
            subprocess.run([argv[0],"^kotodama_runtime_phase_(dirty_reset|execute_prepared)$",*argv[1:]],cwd=r["launch"]["cwd"],env=env,check=True)
            require(t["sha"](exe)==r["artifact"]["executable_sha256"] and t["source_identity"](root,MERGE)==r["source"],"post-measure identity")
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
