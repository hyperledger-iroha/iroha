"""Attribute any remaining List regression after all registered Criterion measurements have ended."""
import hashlib, json, os, random, runpy, shutil, statistics, subprocess, sys
from pathlib import Path

ws=Path(os.environ["GITHUB_WORKSPACE"]); report=ws/"report"; paths={}
if not (report/"comparison.json").is_file():
    print("The measurement step ended before publishing its workload comparisons.")
    sys.exit(0)
report_rows=json.loads((report/"comparison.json").read_bytes())["rows"]
remaining=[r["name"] for r in report_rows if r["name"] in {
    "kotodama_list_get_64","kotodama_list_try_set_64","kotodama_list_try_push_pop_64"
} and r["change"]>0.05]
if not remaining: sys.exit(0)
def sha(q):
    with q.open("rb") as f:return hashlib.file_digest(f,"sha256").hexdigest()
for rev, target, old in [
    ("candidate",ws/"target-kotodama-perf/release",ws/"target-kotodama-perf/release"),
    ("frozen",ws/"target-kotodama-baseline/release",ws/"target-kotodama-baseline/release")
]:
    proof=json.loads((report/(rev+"-controls.json")).read_bytes())
    assert proof["boot"]==Path("/proc/sys/kernel/random/boot_id").read_text().strip()
    exe=Path(os.environ["RUNNER_TEMP"])/("ivm-list-controls-"+rev)/"ranges"
    ref=next(x for k,x in proof["controls"].items() if k.endswith(":local"))
    assert sha(exe)==ref["exe"]
    env=dict(os.environ,LD_LIBRARY_PATH=os.pathsep.join([str(target/"deps"),subprocess.check_output(["rustc","--print","target-libdir"],text=True).strip(),os.environ.get("LD_LIBRARY_PATH","")]))
    for lib in ref["loader"].values():
        path=Path(lib["path"])
        if path.is_relative_to(old):path=target/path.relative_to(old);env["LD_LIBRARY_PATH"]+=os.pathsep+str(path.parent)
        assert sha(path)==lib["sha256"]
    transfer=runpy.run_path(str(ws/"candidate/scripts/kotodama_candidate_benches.py"))
    actual=transfer["linked_files"](exe,env)
    assert {n:x["sha256"] for n,x in actual.items()}=={n:x["sha256"] for n,x in ref["loader"].items()}
    paths[rev]=(exe,env)
rng=random.Random(5688);data={}
for task in ["header","load","memory_load","missing","get","memory_store","store","raw_set_trace","set","pushpop","raw_pushpop_trace"]:
    for kind in ["append","reuse"]:
        series=[]
        for i in range(4):
            seq=list(paths);rng.shuffle(seq)
            for pair in (seq,seq[::-1]):
                row={}
                for key in pair:
                    executable,env=paths[key]
                    nums=subprocess.check_output([executable,task,"local",kind],env=env,text=True).split()
                    count=int(nums[0]);assert count>0
                    row[key]={"count":count,"cpu_ns":float(nums[1]),"wall_ns":float(nums[2])}
                assert row["candidate"]["count"]==row["frozen"]["count"]
                series.append(row)
        data[task+":"+kind]=series
        print(task,kind,statistics.median(v["candidate"]["cpu_ns"]/v["frozen"]["cpu_ns"] for v in series),flush=True)
        (report/"post-measure-list-stages.json").write_text(json.dumps(data,sort_keys=True,indent=2)+"\n")
# The numeric wall/CPU profiles above are independent of perf availability.
perf=shutil.which("perf")
if perf:
    profiles={}
    for key,(exe,env) in paths.items():
        for task in ["get","store","set"]:
            dest=Path(os.environ["RUNNER_TEMP"])/(key+"-"+task+".perf")
            args=[perf,"record","--event","cpu-clock:u","--freq","1000","--call-graph","dwarf,4096","--output",dest,"--",exe,task,"local","append"]
            proc=subprocess.run(args,env=env,capture_output=True,text=True)
            profiles[key+":"+task]={"returncode":proc.returncode,"stderr":proc.stderr[-2048:]}
            if proc.returncode==0:
                s=subprocess.run([perf,"report","--stdio","--no-children","-n","--percent-limit","0.5","--input",dest],env=env,capture_output=True,text=True)
                if s.returncode==0:(report/("perf-"+key+"-"+task+".txt")).write_text(s.stdout)
    (report/"post-measure-list-perf.json").write_text(json.dumps(profiles,indent=2)+"\n")
