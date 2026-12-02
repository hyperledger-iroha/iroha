"""Authenticate the signed PR's three completed benchmark job artifacts before any timing."""
import hashlib
import json
import os
import re
import runpy
import shutil
import subprocess
import zipfile
from pathlib import Path

HERE=Path(__file__).resolve().parent
PINS=json.loads((HERE/'pins.json').read_bytes())
REPO="hyperledger-iroha/iroha"
RUN=46786801772
SIGNED="4d17da4bac834de9150be280cf2dfcfe2eb97d4e"
MERGE="e1e5c7688e15394a558450859072238f3553efe1"
TREE="ac0b7955f3b175c9d7722846602c2dfbffbb7465"

def need(ok, why):
    if not ok: raise ValueError(why)
def api(path):
    return json.loads(subprocess.check_output(['gh','api',f'repos/{REPO}/{path}']))

def main():
    root=Path.cwd(); ws=Path(os.environ['GITHUB_WORKSPACE']); tmp=Path(os.environ['RUNNER_TEMP']); target=Path(os.environ['CARGO_TARGET_DIR'])
    t=runpy.run_path(str(HERE/'qualify_builds.py'))
    require=t['check']
    need(root==ws/'candidate' and set(t['SPECS'])==set(PINS),'wrong checkout or source graph')
    need(os.environ['GITHUB_RUN_ID']!=str(RUN),'not an independent measuring workflow')
    source=t['source_identity'](root,MERGE)
    need(source['tree']==TREE,'wrong source tree')
    original=api(f'actions/runs/{RUN}'); merge=api(f'git/commits/{MERGE}'); signed=api(f'git/commits/{SIGNED}')
    need((original['path'],original['event'],original['head_sha'],original['run_attempt'])==('.github/workflows/kotodama_perf.yml','pull_request',SIGNED,1),'wrong original workflow')
    need(merge['tree']['sha']==signed['tree']['sha']==TREE and [p['sha'] for p in merge['parents']]==['40ceeefdba4b27b105f60dceafb86fc168c32a61',SIGNED],'wrong original GitHub merge')
    imported=tmp/'kotodama-candidate'; imported.mkdir(); out=ws/'transfer';out.mkdir()
    t['save'](out/'provenance.json',{'producer_run':RUN,'signed_candidate':SIGNED,'effective_source':MERGE,'tree':TREE,'producer_attempt':1,'measuring_run':os.environ['GITHUB_RUN_ID'],'measuring_head':os.environ['GITHUB_SHA'],'measuring_attempt':os.environ['GITHUB_RUN_ATTEMPT'],'measuring_source':source,'boot_id':Path('/proc/sys/kernel/random/boot_id').read_text().strip(),'bundles':PINS})
    for lane in t['SPECS']:
        p=PINS[lane]; job=api(f"actions/jobs/{p['job']}"); meta=api(f"actions/artifacts/{p['id']}")
        need((job['run_id'],job['head_sha'],job['conclusion'],job['name'])==(RUN,SIGNED,'success',f'Prepare candidate benchmark ({lane})'),'wrong producer job')
        need(meta['id']==p['id'] and not meta['expired'] and meta['name']==f'kotodama-candidate-{lane}-{MERGE}-{RUN}-1','wrong artifact')
        need(meta['workflow_run']['id']==RUN and meta['workflow_run']['head_sha']==SIGNED and meta['digest']=='sha256:'+p['zip'],'wrong artifact origin or digest')
        archive=tmp/f'official-{lane}.zip'
        with archive.open('xb') as f: subprocess.run(['gh','api',f"repos/{REPO}/actions/artifacts/{p['id']}/zip"],stdout=f,check=True)
        need(t['sha'](archive)==p['zip'] and archive.stat().st_size==meta['size_in_bytes'],'wrong download')
        dest=imported/lane;dest.mkdir()
        with zipfile.ZipFile(archive) as z:
            raw=z.read('manifest.json')
            need(hashlib.sha256(raw).hexdigest()==p['manifest'],'wrong producer manifest')
            (dest/'manifest.json').write_bytes(raw); record=t['load'](dest/'manifest.json')
            need(record['build_attempt']==1 and record['lane']==lane and record['source']['run']==str(RUN),'wrong embedded producer')
            files={'manifest.json','executable','dep-info',*('dep-'+d for d in t['needed_files'](record,target).values())}
            need(sorted(z.namelist())==sorted(files),'unexpected/duplicate ZIP member')
            for member in sorted(files-{'manifest.json'}):
                with z.open(member) as src,(dest/member).open('xb') as dst:shutil.copyfileobj(src,dst)
        t['read_bundle'](lane,dest,p['manifest'],root,target)
        t['save'](out/f'{lane}-github-artifact.json',meta)
        t['save'](out/f'{lane}-producer-job.json',{'id':job['id'],'run':job['run_id'],'commit':job['head_sha'],'url':job['html_url'],'conclusion':job['conclusion']})
        print('Authenticated',lane,p['id'],p['zip'],p['manifest'],flush=True)
if __name__=='__main__':main()
