#!/usr/bin/env python3
"""Compile the immutable September IVM graph with the one lifetime-only bench fixture change."""
import hashlib, json, os, subprocess, sys
from pathlib import Path
REV="5b5d64dd58fa0aa39f2a388a3e1b276b14f51e23"
LOCK="cc312df5ec9c8ec771872da579ddce6812fef007ec4c53812c069120859baf0f"
ORIGINAL="5d057b93fd06948d36ff8a2559d1e019ff860c7e2ab3f2cfe26b9f492ac85513"
EFFECTIVE="7c4f0e08245da0dbe7377723a758017bd02b621d8163afbdf50442cb7c6d8ad4"
PATH=Path("crates/ivm/benches/bench_kotodama.rs")
MARKER=b'.expect("dirty-reset benchmark geometry must match");\n                std::hint::black_box(dirty.register(10));\n'
def digest(data):return hashlib.sha256(data).hexdigest()
def verify(root):
 assert subprocess.check_output(['git','-C',root,'rev-parse','HEAD'],text=True).strip()==REV
 assert not subprocess.check_output(['git','-C',root,'status','--porcelain','--untracked-files=all'])
 assert digest((root/'Cargo.lock').read_bytes())==LOCK
 p=root/PATH;raw=p.read_bytes()
 assert (p.resolve()==p and digest(raw)==ORIGINAL and raw.count(MARKER)==1)
 effective=raw.replace(MARKER,MARKER+b'                template\n');assert digest(effective)==EFFECTIVE
 return effective
def main():
 root=Path(os.environ['FROZEN_ROOT']).resolve(strict=True); fixture=Path(os.environ['FROZEN_FIXTURE']).resolve()
 assert not fixture.is_relative_to(root)
 if sys.argv[1:]==['--prepare']:
  data=verify(root)
  with fixture.open('xb') as fp:fp.write(data)
  return
 compiler,*args=sys.argv[1:]
 options=set(zip(args,args[1:]))
 if ('--crate-name','iroha_telemetry_derive') in options and ('--crate-type','proc-macro') in options:
  package=root/'crates/iroha_telemetry_derive'
  source=package/'src/lib.rs'
  assert Path(os.environ['CARGO_MANIFEST_DIR']).resolve()==package
  assert [Path(arg).resolve() for arg in args if arg.endswith('.rs')]==[source]
  verify(root)
  assert digest(source.read_bytes())=='7dd5c888769da8a3a64a9ae60158c24082650a33c21e4334df76c43a24ac7ae3'
  assert digest((package/'Cargo.toml').read_bytes())=='4b7b6c5a26a7d372ec555b47fde0cf15fe4aa07255d5f34861218fe199c0d360'
  assert subprocess.check_output([compiler,'--version'],text=True).split()[:2]==['rustc','1.99.1']
  args.append('-Wsemicolon-in-expressions-from-non-local-macros')
 if '--crate-name' in args and args[args.index('--crate-name')+1]=='bench_kotodama':
  assert '--test' not in args and ('--cfg', 'test') in zip(args, args[1:])
  assert Path(os.environ['CARGO_MANIFEST_DIR']).resolve()==root/'crates/ivm'
  sources=[(i,Path(arg).resolve()) for i,arg in enumerate(args) if arg.endswith('.rs')]
  assert len(sources)==1 and sources[0][1]==root/PATH
  assert fixture.is_file() and not fixture.is_symlink() and fixture.read_bytes()==verify(root)
  args[sources[0][0]]=str(fixture)
 os.execvp(compiler,[compiler,*args])
if __name__=='__main__':main()
