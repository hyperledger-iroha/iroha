"""Verify real tracked reads/writes, pressure, and SCALL outcomes on the measured release graph."""
import hashlib, json, os, subprocess, runpy
from pathlib import Path

def require(v, message):
    if not v: raise ValueError(message)

def rust_library(records, root, target, name):
    manifests = [r for r in records if r["reason"] == "compiler-artifact" and r["manifest_path"] == str(root / "crates" / name / "Cargo.toml") and r["target"]["name"] == name and r["target"]["src_path"] == str(root / "crates" / name / "src/lib.rs")]
    paths = [Path(f) for r in manifests for f in r["filenames"] if f.endswith(".rlib")]
    require(len(paths) == 1 and paths[0].resolve(strict=True).parent == target / "release/deps", f"expected actual {name} release rlib, found {paths}")
    return paths[0]


def probe_environment(target, paths):
    directories = [str(target / "release/deps"), subprocess.check_output(["rustc", "--print", "target-libdir"], text=True).strip()]
    for value in paths:
        directory = value.split("=", 1)[-1]
        if Path(directory).is_dir():
            directories.append(directory)
    if os.environ.get("LD_LIBRARY_PATH"):
        directories.append(os.environ["LD_LIBRARY_PATH"])
    return {**os.environ, "LD_LIBRARY_PATH": ":".join(directories)}



def qualify(root, target, report, revision, expected_artifact, records):
    ws=Path(os.environ["GITHUB_WORKSPACE"]); scripts=ws/"diagnostic/.github/scripts"
    transfer=runpy.run_path(str(ws/"candidate/scripts/kotodama_candidate_benches.py"))
    source=transfer["artifact"](records,root,target,"ivm","bench_kotodama",[],False)
    assert source==expected_artifact, (source,expected_artifact)
    assert transfer["sha"](Path(source["executable"]))==source["executable_sha256"]
    paths=sorted({x for r in records if r["reason"]=="build-script-executed" for x in r.get("linked_paths",[])})
    libraries={n:rust_library(records,root,target,n) for n in (["ivm"] if revision=="frozen" else ["ivm","iroha_allocation"])}
    env=probe_environment(target,paths)
    work=Path(os.environ["RUNNER_TEMP"])/("ivm-list-controls-"+revision);work.mkdir()
    receipts={}
    anchors=json.loads((scripts/"original_controls.json").read_bytes())
    def sha(data):return hashlib.sha256(data).hexdigest()
    receipt={"source":subprocess.check_output(["git","rev-parse","HEAD"],cwd=root,text=True).strip(),"boot":Path("/proc/sys/kernel/random/boot_id").read_text().strip(),"linked_libraries":{n:{"path":str(q),"sha256":transfer["sha"](q)} for n,q in libraries.items()},"controls":receipts}
    for probe in (["ranges"] if revision=="frozen" else ["ranges","scall","push"]):
        src=scripts/("ivm_list_"+probe+".rs");exe=work/probe
        args=["rustc","--edition=2024","-C","opt-level=3","-C","debuginfo=0","--crate-name","ivm_list_control",str(src),"-L","dependency="+str(target/"release/deps")]
        if revision=="frozen":args+=["--cfg","frozen"]
        for n,q in libraries.items():args+=["--extern",n+"="+str(q)]
        for path in paths:args+=["-L",path]
        subprocess.run(args+["-o",str(exe)],cwd=root,env=env,check=True)
        hashes={"src":transfer["sha"](src),"exe":transfer["sha"](exe),"loader":transfer["linked_files"](exe,env)}
        if probe=="ranges":
            cases=[("frozen:concrete:local",["controls","local","append"])] if revision=="frozen" else [
                ("combined:concrete:local",["controls","local","append"]),
                ("combined:concrete:funded",["controls","funded","append"]),
                ("combined:concrete:funded:tight",["tight","funded","append"])]
        elif probe=="scall":cases=[("scall:"+str(cap),[str(cap)]) for cap in (0,7,15,23,31,39,47,2048)]
        else:cases=[("push-portable",[])]
        for case,argv in cases:
            data=subprocess.check_output([exe,*argv],env=env,cwd=root)
            (report/(revision+"-"+case.replace(":","-")+".log")).write_bytes(data)
            if probe=="push":
                rows=data.decode().splitlines(); assert len(rows)==246 and all(s.startswith("step ") and t.startswith("audit ") for s,t in zip(rows[::2],rows[1::2],strict=True))
                portable=walk_push(rows)
                checked=sha(portable)
            else:checked=sha(data)
            receipts[case]=dict(hashes,semantic_sha256=checked,output_sha256=sha(data))
            assert checked==anchors[case], (revision,case,checked,anchors[case])
    (report/(revision+"-controls.json")).write_text(json.dumps(receipt,sort_keys=True,indent=2)+"\n")

def walk_push(rows):
    portable=[line.split(" reserved ")[0] if line.startswith("step ") else line.rsplit(" ",1)[0] for line in rows]
    return ("\n".join(portable)+"\n").encode()
