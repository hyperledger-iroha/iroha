"""Compile and link a release diagnostic against the exact just-built original benchmark graph."""
import os,sys,json,subprocess,hashlib
from pathlib import Path
h=Path(__file__).resolve().parent
ws=Path(os.environ['GITHUB_WORKSPACE']); root=ws/'candidate';out=ws/'report'; t=Path(os.environ['CARGO_TARGET_DIR'])/'release'
frozen=json.loads((out/'official-candidate-manifest.json').read_bytes())
records=[json.loads(line) for line in (out/'build.jsonl').read_bytes().splitlines()]
last,=[r for r in records if r.get('reason')=='compiler-artifact' and r['target']['name']=='bench_kotodama' and r['target']['kind']==['bench']]
assert last['features']==frozen['artifact']['features'] and last['executable']==frozen['artifact']['executable'] and last['profile']==frozen['artifact']['profile']
stem=Path(last['executable']).name.rsplit('-',1)[1]; fp=t/'.fingerprint'; targetfp=fp/('ivm-'+stem)
manifest,=[p for p in targetfp.glob('*.json') if p.name.endswith('bench_kotodama.json')]
deps=json.loads(manifest.read_bytes())['deps']
store={}
for f in fp.glob('*/*'):
 if not f.is_file() or f.suffix or not f.name.startswith(('lib-','proc-macro-')):continue
 try: key=int.from_bytes(bytes.fromhex(f.read_text()),'little')
 except ValueError:continue
 store.setdefault(key,[]).append(f)
needed={'iroha_crypto','iroha_model_base','iroha_primitives','ivm','kotodama_lang','norito','ivm_abi'}
graph={}
for _,n,_,k in deps:
 if n not in needed:continue
 f,=store[k]; name=f.name.removeprefix('lib-');ident=f.parent.name.rsplit('-',1)[1];artifact=t/'deps'/('lib'+name+'-'+ident+'.rlib')
 assert artifact.is_file();graph[n]=str(artifact)
assert set(graph)==needed
# libc was already part of the exact IVM benchmark's dependency graph.
ivmfp=fp/('ivm-'+Path(graph['ivm']).stem.rsplit('-',1)[1])/'lib-ivm.json'
todo=[manifest];seen=set();libcs=set()
while todo:
 f=todo.pop()
 if f in seen:continue
 seen.add(f)
 for _,n,_,k in json.loads(f.read_bytes())['deps']:
  for q in store.get(k,[]):
   if n=='libc':
    path=t/'deps'/('liblibc-'+q.parent.name.rsplit('-',1)[1]+'.rlib')
    if path.exists():libcs.add(str(path))
   todo.append(q.with_suffix('.json'))
assert libcs;graph['libc']=sorted(libcs)[0]
bench=(root/'crates/ivm/benches/bench_kotodama.rs').read_text()
helpers=bench[bench.index('fn kotodama_program()'):bench.index('fn asm_program()')]
source='''use iroha_crypto::Hash;
use iroha_model_base::name::Name;
use iroha_primitives::{json::Json,numeric_abi::IntValueV1};
use ivm::{IVM,ProgramMetadata,host::DefaultHost,pointer_abi::PointerType};
use kotodama_lang::compiler::Compiler;
use std::{collections::BTreeMap,sync::Arc,hint::black_box,time::Instant};
'''+helpers+(h/'runtime-main.inc').read_text()
p=out/'runtime.rs';p.write_text(source)
native={x for r in records if r.get('reason')=='build-script-executed' for x in r.get('linked_paths',[]) if Path(x.split('=',1)[-1]).is_dir()}
cmd=['rustc','--edition=2024','--crate-name=runtime_profile','-C','opt-level=3','-C','debuginfo=0','-L','dependency='+str(t/'deps')]
for n,v in sorted(graph.items()):cmd+=['--extern',n+'='+v]
for v in sorted(native):cmd+=['-L',v]
subprocess.run([*cmd,str(p),'-o',str(out/'runtime')],check=True)
(out/'runtime-graph.json').write_text(json.dumps({'parent':last,'externs':graph,'profile_source_sha256':hashlib.sha256(p.read_bytes()).hexdigest()},indent=2))
with (out/'runtime.csv').open('x') as f:subprocess.run([out/'runtime'],stdout=f,check=True)
