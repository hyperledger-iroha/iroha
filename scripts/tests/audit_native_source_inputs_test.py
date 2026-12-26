"""Native source containment failure controls; no mocked build qualifies an artifact."""
import io
import json
import re
import tarfile
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import audit_native_source_inputs as audit
import run_mobile_hermetic_command as hermetic


def runtime_trust_build(tmp_path, monkeypatch, selection, directory='debug'):
    """One successful bridge build whose generator wrote the selection under target/<directory>."""
    monkeypatch.setattr(audit, 'ROOT', tmp_path)
    root = tmp_path / 'crates' / 'connect_norito_bridge'
    root.mkdir(parents=True)
    census = {root / 'Cargo.toml', root / 'build.rs'}
    for path in census:
        path.touch()
    out = tmp_path / 'target' / directory / 'build/connect_norito_bridge-aabbccdd/out'
    out.mkdir(parents=True)
    output = out / 'kagemusha_wallet_runtime_trust.rs'
    output.write_text(
        '// Immutable public authority and key selected by the native artifact build owner.\n'
        'const INSTALLED_RUNTIME_TRUST: Option<(RuntimeAuthority, [u8; 32])> = '
        f'{selection};\n'
    )
    package_id = f'path+file://{root}#connect_norito_bridge@1'
    events = [
        dict(reason='build-script-executed', package_id=package_id, out_dir=str(out), cfgs=[], env=[]),
        dict(reason='compiler-artifact', package_id=package_id, manifest_path=str(root / 'Cargo.toml'),
             target=dict(kind=['custom-build'], src_path=str(root / 'build.rs')), features=[], filenames=[]),
    ]
    return events, census, output


BUILD_SCRIPT = Path(__file__).resolve().parents[2] / 'crates/connect_norito_bridge/build.rs'
MATCH_START = 'let (authority, value) = match (authority, value) {'


def split_arms(match_body):
    """The (pattern, expression) of every arm, with each run of white space as one space."""
    tokens = re.findall(r'"(?:[^"\\]|\\.)*"|//[^\n]*|=>|[A-Za-z0-9_]+|\s+|.', match_body)
    arms, depth, parts, side = [], 0, ['', ''], 0
    def finish():
        if side:
            arms.append(tuple(' '.join(part.split()) for part in parts))
    for token in tokens:
        if token.startswith('//'):
            continue
        if token == '=>' and depth == 0:
            assert side == 0, f'two arrows in one arm: {parts}'
            side = 1
            continue
        block = side and depth == 0 and parts[1].strip().endswith('}')
        if depth == 0 and side and (token == ',' or block and token.strip()):
            finish()
            parts, side = ['', ''], 0
            if token == ',':
                continue
        depth += (token in '([{') - (token in ')]}') if len(token) == 1 else 0
        parts[side] += token
    finish()
    assert depth == 0 and (side or not parts[0].strip()), f'unfinished arm: {parts}'
    return arms


def build_script_authorities(source=None):
    """The authority name and variant of every arm of the bridge build script's selection.

    An arm, or any other way to select an authority, that is not understood here is an error.
    """
    source = BUILD_SCRIPT.read_text() if source is None else source
    body = source[source.index('fn parse_wallet_runtime_trust('):source.index('fn wallet_runtime_trust()')]
    before, match_body = body.split(MATCH_START)
    assert before.rstrip().endswith("&'static str> {"), 'a selection before the match'
    match_body, after = match_body.split('\n    };\n', 1)
    assert re.findall(r'\bOk\(.*', after) == ['Ok(Some((authority, key)))'], 'a selection after the match'
    assert not re.search(r'\b(let|if|match) [^=]*\bauthority\b', after), 'the selected authority is changed'
    arms, (last, refusal) = split_arms(match_body), ('_', r'return Err\(".*"\)')
    assert arms[0] == ('(None, None)', 'return Ok(None)')
    assert arms[-1][0] == last and re.fullmatch(refusal, arms[-1][1]), arms[-1]
    authorities = {}
    for pattern, expression in arms[1:-1]:
        names = re.fullmatch(r'\( ?Some\(((?:"[^"]+"(?: \| )?)+)\), Some\(value\),? ?\)', pattern)
        variant = re.fullmatch(r'(?:\{ )?\( ?"([A-Za-z0-9]+)", value,? ?\)(?: \})?', expression)
        assert names and variant, f'unknown arm form: {pattern} => {expression}'
        for name in re.findall(r'"([^"]+)"', names[1]):
            assert name not in authorities, f'{name} is selected twice'
            authorities[name] = variant[1]
    assert authorities
    return authorities


def with_arm(arm, before='        _ => return Err('):
    source = BUILD_SCRIPT.read_text()
    assert source.count(before) == 1
    return source.replace(before, arm + before)


@pytest.mark.parametrize('arm', [
    '        (Some("new-v1"), Some(value)) => ("NewV1", value),\n',
    '        (Some("new-v1"), Some(value)) => {\n            ("NewV1", value)\n        }\n',
    '        (Some("new-v1"), Some(value)) => { ("NewV1", value) },\n',
    '        (\n            Some("new-v1"),\n            Some(value),\n        ) => (\n'
    '            "NewV1",\n            value,\n        ), // => ("Other", value)\n',
])
def test_an_added_authority_is_seen_in_every_arm_form(arm):
    authorities = build_script_authorities(with_arm(arm))
    assert authorities == {**build_script_authorities(), 'new-v1': 'NewV1'}
    # This is the comparison that the drift test makes.
    assert set(authorities.values()) != audit.ANDROID_WALLET_RUNTIME_SELECTIONS


def test_an_added_name_of_a_known_authority_is_seen():
    changed = BUILD_SCRIPT.read_text().replace('Some("boi-taira-v1"), Some(value)',
                                               'Some("boi-taira-v1" | "boi"), Some(value)', 1)
    assert build_script_authorities(changed) == {**build_script_authorities(), 'boi': 'BoiTairaV1'}


@pytest.mark.parametrize('source', [
    with_arm('        (Some(NEW), Some(value)) => ("NewV1", value),\n'),
    with_arm('        (Some(name), Some(value)) if name == "new-v1" => ("NewV1", value),\n'),
    with_arm('        (Some("new-v1"), Some(value)) => new_authority(value),\n'),
    with_arm('        (Some("new-v1"), Some(value)) => {\n            log();\n            ("NewV1", value)\n        }\n'),
    with_arm('        (Some("new-v1"), Some(value)) => return select("NewV1", value),\n'),
    with_arm('        (Some("boi-taira-v1"), Some(value)) => ("NewV1", value),\n'),
    with_arm('    if authority == Some("new-v1") {\n        return Ok(None);\n    }\n', '    ' + MATCH_START),
    with_arm('    let authority = rename(authority);\n', '    let mut key = [0_u8; 32];\n'),
    with_arm('    if value == "1" {\n        return Ok(Some(("NewV1", [1; 32])));\n    }\n', '    let mut key = [0_u8; 32];\n'),
], ids=['constant', 'guard', 'call', 'statements', 'early-return', 'twice', 'before', 'renamed', 'after'])
def test_a_selection_in_an_unknown_form_is_an_error(source):
    with pytest.raises(AssertionError):
        build_script_authorities(source)


def test_runtime_trust_selections_are_exactly_those_the_build_owners_can_make():
    authorities = build_script_authorities()
    assert set(authorities.values()) == audit.ANDROID_WALLET_RUNTIME_SELECTIONS
    for profile, selections in [('android-cargo', audit.ANDROID_WALLET_RUNTIME_SELECTIONS),
                                ('android-armv7-diagnostic-cargo', audit.ANDROID_WALLET_RUNTIME_SELECTIONS),
                                ('apple-ios-device', audit.WALLET_RUNTIME_SELECTIONS),
                                ('apple-ios-simulator', audit.WALLET_RUNTIME_SELECTIONS),
                                ('apple-macos', audit.WALLET_RUNTIME_SELECTIONS)]:
        accepted = set()
        for authority, variant in authorities.items():
            try:
                hermetic.wallet_runtime_authority(authority, profile=profile)
            except RuntimeError:
                continue
            accepted.add(variant)
        assert accepted == selections, profile


@pytest.mark.parametrize('authority', sorted(audit.ANDROID_WALLET_RUNTIME_SELECTIONS))
@pytest.mark.parametrize('directory', [
    'debug', 'aarch64-apple-ios/release', 'aarch64-apple-ios-sim/release', 'aarch64-apple-darwin/release',
    'x86_64-unknown-linux-gnu/release', 'aarch64-linux-android/release',
    'armv7-linux-androideabi/release', 'x86_64-linux-android/release', 'lane/aarch64-linux-android/release',
])
def test_generated_runtime_trust_matches_supported_build_authorities(tmp_path, monkeypatch, authority, directory):
    events, census, output = runtime_trust_build(
        tmp_path, monkeypatch, f'Some((RuntimeAuthority::{authority}, {[3] * 32}))', directory)
    if authority == 'BoiTairaV2' and 'android' not in directory:
        with pytest.raises(ValueError, match='BoiTairaV2 is built for Android only'):
            audit.canonical_generated_inputs(events, census)
    else:
        recorded = audit.canonical_generated_inputs(events, census)[output]
        assert recorded['publicInputSelectionFromGeneratedOutput'] == {
            'authority': authority, 'publicKeyHex': '03' * 32,
        }


@pytest.mark.parametrize('directory', ['debug', 'aarch64-linux-android/release'])
@pytest.mark.parametrize('authority', ['BpngTairaV7', 'BoiTairaV3', 'boi-taira-v2', 'BoiTairaV2 '])
def test_generated_runtime_trust_refuses_unknown_authorities(tmp_path, monkeypatch, authority, directory):
    events, census, _ = runtime_trust_build(
        tmp_path, monkeypatch, f'Some((RuntimeAuthority::{authority}, {[3] * 32}))', directory)
    with pytest.raises(ValueError, match='Unknown canonical runtime trust selection'):
        audit.canonical_generated_inputs(events, census)


@pytest.mark.parametrize('stem', ['build', 'main'])
@pytest.mark.parametrize('mutation', [None, 'target', 'alias', 'hash', 'bytes', 'output', 'source', 'symlink'])
def test_custom_build_mapping_binds_only_selected_source_owner_and_bytes(tmp_path, stem, mutation):
    owner = tmp_path / 'build' / 'dependency-0123456789abcdef'
    owner.mkdir(parents=True)
    source = tmp_path / (stem + '.rs')
    source.write_text('fn main() {}')
    target_name = 'build-script-' + stem
    alias = owner / target_name
    compiled = owner / (target_name.replace('-', '_') + '-0123456789abcdef')
    depfile = Path(str(compiled) + '.d')
    alias.write_bytes(b'inert original build executable')
    compiled.write_bytes(alias.read_bytes())
    depfile.write_text(f'{depfile}: {source}\n\n{compiled}: {source}\n')
    # A tempting same-directory sibling must never enter the selected closure.
    (owner / 'build_script_build-0000000000000000.d').write_text('/other: /unrelated.rs\n')
    message = {'reason': 'compiler-artifact', 'target': {'kind': ['custom-build'], 'crate_types': ['bin'], 'name': target_name, 'src_path': str(source)},
               'filenames': [str(alias)]}
    if mutation == 'target':
        message['target']['name'] = 'build-script-unrelated'
    elif mutation == 'alias':
        other = alias.with_name('build-script-unrelated')
        alias.rename(other)
        message['filenames'] = [str(other)]
    elif mutation == 'hash':
        other = owner.with_name('dependency-not-an-owner-hash')
        owner.rename(other)
        message['filenames'] = [str(other / alias.name)]
    elif mutation == 'bytes':
        compiled.write_bytes(b'substituted')
    elif mutation == 'output':
        depfile.write_text(f'/unrelated/build: {source}\n')
    elif mutation == 'source':
        depfile.write_text(f'{compiled}: /unrelated.rs\n')
    elif mutation == 'symlink':
        compiled.unlink()
        compiled.symlink_to(alias)
    if mutation is None:
        assert audit.artifact_depfiles(message) == {depfile}
    else:
        with pytest.raises(ValueError):
            audit.artifact_depfiles(message)


@pytest.fixture
def selected(tmp_path, monkeypatch):
    root = tmp_path / 'source'
    root.mkdir()
    (root / 'Cargo.lock').write_text('')
    monkeypatch.setattr(audit, 'ROOT', root)
    for name, relative in [('HELPER', 'crates/iroha_plonk/build_support/source_identity.rs'),
                           ('GENERATED', 'crates/iroha_plonk/src/keys/keygen/builtin/generated.rs'),
                           ('DRIVER', 'scripts/native_source_snapshot.rs')]:
        path = root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(name)
        monkeypatch.setattr(audit, name, path)
    source = root / 'crates/example/src/lib.rs'
    source.parent.mkdir(parents=True)
    source.write_text('pub fn example() {}')
    watched = {audit.HELPER, audit.GENERATED, audit.DRIVER, source}
    digest = 'ab' * 32
    depfile = tmp_path / 'selected.d'
    depfile.write_text('artifact: ' + ' '.join(str(p) for p in
                      [source, audit.GENERATED]) + '\n')
    tool = tmp_path / 'source-snapshot'
    tool.write_text('unused mocked tool')
    tool.with_name('source-snapshot-build.json').write_text('{}')
    monkeypatch.setattr(audit, 'actual_snapshot', lambda _: (digest, watched))
    args = SimpleNamespace(output=tmp_path / 'audit.json')
    def run(events=None):
        return audit.audit(args, events or [], {depfile}, [], tool,
                           digest, digest, watched)
    return SimpleNamespace(root=root, source=source, watched=watched,
                           digest=digest, depfile=depfile, args=args, run=run)


def test_selected_inputs_and_exact_generated_exceptions_pass(selected):
    selected.run()
    result = json.loads(selected.args.output.read_text())
    assert result['passed'] is True
    assert result['sourceDigest'] == selected.digest
    assert result['canonicalInputs'] == [str(selected.source)]
    assert {x['path'] for x in result['generatedExceptions']} == {
        str(audit.GENERATED)}
    assert result['registryDataSha256'] == audit.sha(audit.GENERATED)


@pytest.mark.parametrize('relative', ['python/unrelated/input.json',
                                     'target/release/build/unknown/out/source.rs'])
def test_omitted_canonical_or_unknown_generated_input_fails(selected, relative):
    missing = selected.root / relative
    missing.parent.mkdir(parents=True, exist_ok=True)
    missing.write_text('compiler consumed this')
    selected.depfile.write_text(selected.depfile.read_text().rstrip() + ' ' + str(missing) + '\n')
    with pytest.raises(SystemExit, match='1'):
        selected.run()
    result = json.loads(selected.args.output.read_text())
    assert result['passed'] is False
    assert result['omittedCanonicalInputs'] == [str(missing)]


@pytest.mark.parametrize('name', ['HELPER', 'DRIVER', 'GENERATED'])
def test_provenance_census_requires_its_maintained_inputs(selected, name):
    selected.watched.remove(getattr(audit, name))
    with pytest.raises(ValueError, match='provenance omits'):
        selected.run()


def test_registry_data_changes_are_detected_independently_of_source_digest(selected, monkeypatch):
    def snapshot(_):
        audit.GENERATED.write_text('changed registry data')
        return selected.digest, selected.watched
    monkeypatch.setattr(audit, 'actual_snapshot', snapshot)
    with pytest.raises(ValueError, match='registry DATA changed'):
        selected.run()


def test_excluded_owner_symlink_cannot_become_external_dependency(selected, tmp_path):
    external = tmp_path / 'outside.rs'
    external.write_text('external')
    link = selected.root / 'python/omitted-link.rs'
    link.parent.mkdir()
    link.symlink_to(external)
    selected.depfile.write_text('artifact: ' + str(link) + '\n')
    with pytest.raises(ValueError, match='compiler input traverses a symlink'):
        selected.run()


def test_regular_lexical_parent_alias_and_generated_paths_are_preserved(selected):
    alias = selected.source.parent / '../src/lib.rs'
    assert audit.resolved(alias) == selected.source
    assert audit.resolved(audit.GENERATED) == audit.GENERATED


def test_parent_segment_cannot_hide_a_symlink_escape(selected, tmp_path):
    outside = tmp_path / 'outside'
    (outside / 'nested').mkdir(parents=True)
    (outside / 'Cargo.lock').write_text('different input')
    (selected.root / 'link').symlink_to(outside / 'nested', target_is_directory=True)
    with pytest.raises(ValueError, match='compiler input traverses a symlink'):
        audit.resolved(selected.root / 'link/../Cargo.lock')


def test_source_changes_during_audit_fail(selected, monkeypatch):
    monkeypatch.setattr(audit, 'actual_snapshot', lambda _: ('cd' * 32, selected.watched))
    with pytest.raises(ValueError, match='changed during containment'):
        selected.run()


def test_canonical_generated_source_requires_its_generator_and_asset(selected):
    root = selected.root / 'crates/ivm'
    root.mkdir()
    for name in ['build.rs', 'Cargo.toml']:
        (root / name).write_text(name)
        selected.watched.add(root / name)
    out = selected.root / 'target/release/build/ivm-1234/out'
    out.mkdir(parents=True)
    package = 'path+file://' + str(root) + '#0.1.0'
    events = [
        {'reason': 'build-script-executed', 'package_id': package, 'out_dir': str(out)},
        {'reason': 'compiler-artifact', 'package_id': package,
         'target': {'kind': ['custom-build'], 'src_path': str(root / 'build.rs')},
         'manifest_path': str(root / 'Cargo.toml')},
    ]
    with pytest.raises(ValueError, match='generator input omitted'):
        audit.canonical_generated_inputs(events, selected.watched)


def test_external_generated_dependency_version_is_not_silently_upgraded(selected):
    (selected.root / 'Cargo.lock').write_text('')
    with pytest.raises(ValueError, match='Unreviewed generated dependency version'):
        audit.external_generated_inputs([
            {'reason': 'build-script-executed',
             'package_id': 'registry+https://github.com/rust-lang/crates.io-index#serde@9.9.9'}])


@pytest.fixture
def pinned_snapshot_tool(tmp_path, monkeypatch):
    helper, driver, tool = [tmp_path / name for name in ['helper.rs', 'driver.rs', 'source-snapshot']]
    for path in [helper, driver, tool]:
        path.write_text(path.name)
    monkeypatch.setattr(audit, 'HELPER', helper)
    monkeypatch.setattr(audit, 'DRIVER', driver)
    tool.with_name('source-snapshot-build.json').write_text(json.dumps({
        'helperPath': str(helper), 'helperSha256': audit.sha(helper),
        'driverPath': str(driver), 'driverSha256': audit.sha(driver),
        'binarySha256': audit.sha(tool)}))
    return SimpleNamespace(helper=helper, driver=driver, binary=tool)


@pytest.mark.parametrize('component', ['helper', 'driver', 'binary'])
def test_snapshot_rejects_changed_pinned_input(pinned_snapshot_tool, monkeypatch, capsys, component):
    getattr(pinned_snapshot_tool, component).write_text('changed pinned input')
    monkeypatch.setattr(audit.subprocess, 'run', lambda *a, **k: pytest.fail('must not execute'))
    with pytest.raises(ValueError, match='rebuilt from the current maintained helper'):
        audit.actual_snapshot(pinned_snapshot_tool.binary)
    assert capsys.readouterr().err == ''  # No fabricated evaluator output before execution.


def test_snapshot_uses_explicit_root_and_current_pins(pinned_snapshot_tool, monkeypatch, capsys):
    selected = pinned_snapshot_tool
    def execute(command, **kwargs):
        assert command == [str(selected.binary), str(audit.ROOT)]
        assert kwargs == {'cwd': audit.ROOT, 'capture_output': True}
        return subprocess.CompletedProcess(command, 0,
            ('digest=' + 'ab' * 32 + '\nwatch=' + str(selected.helper)).encode(), b'ordinary diagnostic\n')
    monkeypatch.setattr(audit.subprocess, 'run', execute)
    assert audit.actual_snapshot(selected.binary) == ('ab' * 32, {selected.helper})
    assert capsys.readouterr() == ('', '')


@pytest.mark.parametrize('returncode', [101, -9])
def test_snapshot_nonzero_retains_exact_streams_and_original_exit_without_retry(
        pinned_snapshot_tool, monkeypatch, capsys, returncode):
    selected = pinned_snapshot_tool
    # Even a valid-looking digest cannot turn a failed evaluator into success.
    stdout = ('digest=' + 'ab' * 32 + '\nwatch=' + str(selected.helper)).encode() + b'\r\n'
    stderr = b'original refusal\r\ninvalid text remains exact: \xff\x00\x1b'
    calls = []
    def execute(command, **kwargs):
        calls.append(command)
        assert kwargs == {'cwd': audit.ROOT, 'capture_output': True}
        return subprocess.CompletedProcess(command, returncode, stdout, stderr)
    monkeypatch.setattr(audit.subprocess, 'run', execute)
    with pytest.raises(subprocess.CalledProcessError) as raised:
        audit.actual_snapshot(selected.binary)
    expected_command = [str(selected.binary), str(audit.ROOT)]
    assert calls == [expected_command]
    assert raised.value.cmd == expected_command
    assert raised.value.returncode == returncode
    assert raised.value.stdout == stdout
    assert raised.value.stderr == stderr
    captured = capsys.readouterr()
    assert captured.out == ''
    assert captured.err == (
        f'Snapshot evaluator refusal diagnostics:\ncommand={expected_command!r}\n'
        f'returncode={returncode}\nstdout_bytes={stdout!r}\nstderr_bytes={stderr!r}\n')


def test_snapshot_run_only_process_owner_retains_original_refusal(
        pinned_snapshot_tool, monkeypatch, capsys):
    # compiler_capture.maintained installs exactly this run-only process facade.
    # The exception class must not be looked up through the replaceable owner.
    stdout, stderr = b'partial stdout \xff', b'original evaluator refusal \xfe\r\n'
    calls = []
    def execute(command, **kwargs):
        calls.append(command)
        assert kwargs == {'cwd': audit.ROOT, 'capture_output': True}
        return subprocess.CompletedProcess(command, 101, stdout, stderr)
    monkeypatch.setattr(audit, 'subprocess', SimpleNamespace(run=execute))
    monkeypatch.setattr(audit.locale, 'getpreferredencoding',
                        lambda _setlocale: pytest.fail('nonzero exit must precede stream decoding'))
    with pytest.raises(subprocess.CalledProcessError) as raised:
        audit.actual_snapshot(pinned_snapshot_tool.binary)
    command = [str(pinned_snapshot_tool.binary), str(audit.ROOT)]
    assert calls == [command]
    assert raised.value.cmd == command
    assert raised.value.returncode == 101
    assert raised.value.stdout == stdout
    assert raised.value.stderr == stderr
    captured = capsys.readouterr()
    assert captured.out == ''
    assert captured.err == (
        f'Snapshot evaluator refusal diagnostics:\ncommand={command!r}\n'
        f'returncode=101\nstdout_bytes={stdout!r}\nstderr_bytes={stderr!r}\n')


@pytest.mark.parametrize('stdout,stderr,error', [
    (b'', b'completed with no digest\n', ValueError),
    (b'digest=short\n', b'original malformed digest\r\n', ValueError),
    (b'not a digest\nwatch=/retained', b'original malformed header', ValueError),
    (b'\xff', b'original malformed stdout encoding', UnicodeDecodeError),
    (b'digest=' + b'ab' * 32 + b'\n', b'\xff', UnicodeDecodeError),
    (b'digest=' + b'ab' * 32 + b'\nwatch=\x00', b'original malformed path', ValueError),
])
def test_snapshot_malformed_output_retains_both_streams_without_retry(
        pinned_snapshot_tool, monkeypatch, capsys, stdout, stderr, error):
    monkeypatch.setattr(audit.locale, 'getpreferredencoding', lambda _setlocale: 'utf-8')
    calls = []
    def execute(command, **kwargs):
        calls.append(command)
        return subprocess.CompletedProcess(command, 0, stdout, stderr)
    monkeypatch.setattr(audit.subprocess, 'run', execute)
    with pytest.raises(error):
        audit.actual_snapshot(pinned_snapshot_tool.binary)
    assert len(calls) == 1
    captured = capsys.readouterr()
    assert captured.out == ''
    assert captured.err == (
        f'Snapshot evaluator refusal diagnostics:\ncommand={calls[0]!r}\n'
        f'returncode=0\nstdout_bytes={stdout!r}\nstderr_bytes={stderr!r}\n')


def test_evaluator_without_selected_host_dependency_uses_standalone_acquisition(tmp_path, monkeypatch):
    def acquire():
        raise ValueError('exact standalone dependency acquisition')
    monkeypatch.setattr(audit, 'standalone_host_sha2', acquire)
    with pytest.raises(ValueError, match='exact standalone dependency acquisition'):
        audit.build_snapshot_tool(tmp_path, [])


@pytest.mark.parametrize('kind', ['custom-build', 'proc-macro'])
def test_evaluator_uses_selected_host_dependency_without_plonk_build_script(tmp_path, monkeypatch, kind):
    profile = tmp_path / 'target/release'
    host = profile / ('build/ordinary-1234/build-script-build' if kind == 'custom-build'
                      else 'deps/libordinary_macro.dylib')
    sha2 = profile / 'deps/libsha2-host.rlib'
    target_sha2 = tmp_path / 'target/aarch64-linux-android/release/deps/libsha2-target.rlib'
    helper, driver = tmp_path / 'helper.rs', tmp_path / 'driver.rs'
    for path in (host, sha2, target_sha2, helper, driver):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(path.name)
    monkeypatch.setattr(audit, 'HELPER', helper)
    monkeypatch.setattr(audit, 'DRIVER', driver)
    monkeypatch.delenv('RUSTC', raising=False)
    events = [{'reason': 'compiler-artifact', 'package_id': 'ordinary',
               'target': {'kind': [kind]}, 'filenames': [str(host)]}]
    for path in (target_sha2, sha2):
        events.append({'reason': 'compiler-artifact',
                       'package_id': 'registry+https://github.com/rust-lang/crates.io-index#sha2@0.11.1',
                       'target': {'name': 'sha2', 'kind': ['lib']},
                       'filenames': [str(path)], 'features': ['std']})
    calls = []
    def compile_tool(command, **_kwargs):
        calls.append(command)
        Path(command[-1]).write_bytes(b'standalone source evaluator')
    monkeypatch.setattr(audit.subprocess, 'run', compile_tool)
    tool = audit.build_snapshot_tool(tmp_path, events)
    assert len(calls) == 1
    assert calls[0][0] == 'rustc'
    assert 'sha2=' + str(sha2) in calls[0]
    assert 'sha2=' + str(target_sha2) not in calls[0]
    record = json.loads(tool.with_name('source-snapshot-build.json').read_text())
    assert record['sha2Path'] == str(sha2)
    assert record['sha2Sha256'] == audit.sha(sha2)


def standalone_dependency_files(root, version='0.11.1'):
    manifest = root / 'scripts/native-source-snapshot/Cargo.toml'
    manifest.parent.mkdir(parents=True, exist_ok=True)
    manifest.write_text('[dependencies]\nsha2 = { version = "=' + version
                        + '", default-features = false }\n')
    lock = manifest.with_name('Cargo.lock')
    lock.write_text('version = 4\n[[package]]\nname = "sha2"\nversion = "' + version
                    + '"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n'
                    + 'checksum = "' + 'ab' * 32 + '"\n')
    return manifest, lock


@pytest.mark.parametrize('version', ['0.11.1', '0.12.3'])
def test_standalone_sha2_selection_tracks_exact_manifest_and_lock_pin(tmp_path, version):
    manifest, lock = standalone_dependency_files(tmp_path, version)
    assert audit.standalone_sha2_package(manifest, lock) == (
        'sha2@' + version, 'registry+https://github.com/rust-lang/crates.io-index#sha2@' + version)


@pytest.mark.parametrize('defect', ['unpinned', 'foreign_dependency', 'wrong_lock_version',
                                  'wrong_lock_source', 'duplicate_lock', 'wrong_checksum'])
def test_standalone_sha2_selection_rejects_unpinned_or_mismatched_package(tmp_path, defect):
    manifest, lock = standalone_dependency_files(tmp_path)
    if defect == 'unpinned':
        manifest.write_text(manifest.read_text().replace('=0.11.1', '0.11.1'))
    elif defect == 'foreign_dependency':
        manifest.write_text(manifest.read_text().replace('default-features = false', 'path = "../other"'))
    elif defect == 'wrong_lock_version':
        lock.write_text(lock.read_text().replace('0.11.1', '0.10.9'))
    elif defect == 'wrong_lock_source':
        lock.write_text(lock.read_text().replace('registry+', 'git+'))
    elif defect == 'duplicate_lock':
        lock.write_text(lock.read_text() + lock.read_text().split('version = 4\n', 1)[1])
    elif defect == 'wrong_checksum':
        lock.write_text(lock.read_text().replace('ab' * 32, 'not-a-checksum'))
    with pytest.raises(ValueError, match='Standalone snapshot sha2'):
        audit.standalone_sha2_package(manifest, lock)


def test_standalone_sha2_selection_matches_maintained_current_pin():
    manifest = audit.ROOT / 'scripts/native-source-snapshot/Cargo.toml'
    assert audit.standalone_sha2_package(manifest, manifest.with_name('Cargo.lock')) == (
        'sha2@0.11.1', 'registry+https://github.com/rust-lang/crates.io-index#sha2@0.11.1')


@pytest.mark.parametrize('defect', [None, 'foreign_artifact', 'unfinished', 'changed_lock',
                                  'missing_family', 'wrong_family', 'wrong_package', 'wrong_metadata_package'])
def test_cross_build_with_only_target_sha2_uses_locked_standalone_host_lane(tmp_path, monkeypatch, defect):
    monkeypatch.setattr(audit, 'ROOT', tmp_path)
    monkeypatch.delenv('RUSTC', raising=False)
    monkeypatch.setenv('CARGO_BUILD_TARGET', 'aarch64-linux-android')
    monkeypatch.setenv('RUSTFLAGS', '-C target-feature=+device-only')
    host = 'aarch64-apple-darwin'
    manifest, lock = standalone_dependency_files(tmp_path)
    helper, driver = tmp_path / 'helper.rs', tmp_path / 'driver.rs'
    macro = tmp_path / 'target/release/deps/libordinary_macro.dylib'
    target_sha2 = tmp_path / 'target/aarch64-linux-android/release/deps/libsha2-target.rlib'
    host_sha2 = tmp_path / f'target/native-source-snapshot/{host}/debug/deps/libsha2-host.rlib'
    cargo_sha2 = host_sha2.parent.parent / 'libsha2.rlib'
    for path in (helper, driver, macro, target_sha2):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(path.name)
    monkeypatch.setattr(audit, 'HELPER', helper)
    monkeypatch.setattr(audit, 'DRIVER', driver)
    events = [{'reason': 'compiler-artifact', 'package_id': 'ordinary',
               'target': {'kind': ['proc-macro']}, 'filenames': [str(macro)]},
              {'reason': 'compiler-artifact',
               'package_id': 'registry+https://github.com/rust-lang/crates.io-index#sha2@0.11.1',
               'target': {'name': 'sha2', 'kind': ['lib']},
               'filenames': [str(target_sha2)], 'features': ['std']}]
    calls = []
    def execute(command, **kwargs):
        calls.append(command)
        if command == ['rustc', '-vV']:
            return subprocess.CompletedProcess(command, 0, f'rustc fixture\nhost: {host}\n', '')
        if command[0] == 'cargo':
            assert command == ['cargo', 'build', '--offline', '--locked', '--manifest-path', str(manifest),
                '--package', 'sha2@0.11.1', '--target', host,
                '--target-dir', str(tmp_path / 'target/native-source-snapshot'), '--message-format=json']
            assert kwargs['env']['CARGO_ENCODED_RUSTFLAGS'] == ''
            host_sha2.parent.mkdir(parents=True)
            host_sha2.write_bytes(b'locked host dependency')
            cargo_sha2.write_bytes(b'locked host dependency')
            host_sha2.with_suffix('.rmeta').write_bytes(b'compiler metadata')
            output = dict(events[-1])
            output['filenames'] = [str(target_sha2 if defect == 'foreign_artifact' else cargo_sha2)]
            if defect not in ('missing_family', 'wrong_metadata_package'):
                output['filenames'].append(str(host_sha2.with_suffix('.rmeta')))
            if defect == 'wrong_package':
                output['package_id'] = output['package_id'].replace('0.11.1', '0.10.9')
            if defect == 'wrong_family':
                host_sha2.write_bytes(b'different stale library')
            lines = [json.dumps(output)]
            if defect == 'wrong_metadata_package':
                foreign = dict(output, package_id=output['package_id'].replace('0.11.1', '0.10.9'),
                               filenames=[str(host_sha2.with_suffix('.rmeta'))])
                lines.append(json.dumps(foreign))
            if defect != 'unfinished':
                lines.append(json.dumps({'reason': 'build-finished', 'success': True}))
            if defect == 'changed_lock':
                lock.write_text('changed during compilation')
            return subprocess.CompletedProcess(command, 0, '\n'.join(lines), '')
        assert command[0] == 'rustc'
        assert 'sha2=' + str(host_sha2) in command
        Path(command[-1]).write_bytes(b'evaluator')
        return subprocess.CompletedProcess(command, 0, '', '')
    monkeypatch.setattr(audit.subprocess, 'run', execute)
    if defect:
        with pytest.raises(ValueError):
            audit.build_snapshot_tool(tmp_path, events)
        assert len(calls) == 2
    else:
        tool = audit.build_snapshot_tool(tmp_path, events)
        assert len(calls) == 3
        record = json.loads(tool.with_name('source-snapshot-build.json').read_text())
        assert record['sha2Path'] == str(host_sha2)
        assert record['sha2Sha256'] == audit.sha(host_sha2)


@pytest.fixture
def custom_build_artifact(tmp_path, monkeypatch):
    root = tmp_path / 'workspace'
    monkeypatch.setattr(audit, 'ROOT', root)
    source = root / 'crates/build-support/script.rs'
    source.parent.mkdir(parents=True)
    source.write_text('fn main() {}')
    manifest = root / 'crates/ordinary_tool/bins/Cargo.toml'
    manifest.parent.mkdir(parents=True)
    manifest.write_text('[package]\nname = "ordinary_tool"\nversion = "0.1.0"\n'
                        'build = "../../build-support/script.rs"\n')
    alias = manifest.parent / '../../build-support/script.rs'
    def arrange(name='build-script-script', external=False):
        profile = tmp_path / 'fixed-target/debug' if external else root / 'target/debug'
        directory = profile / 'build/ordinary_tool-1234567890abcdef'
        directory.mkdir(parents=True)
        output = directory / name
        companion = directory / (name.replace('-', '_') + '-1234567890abcdef')
        depfile = companion.with_suffix('.d')
        output.write_bytes(b'selected custom-build executable')
        companion.write_bytes(output.read_bytes())
        selected_source = alias.with_name(name.removeprefix('build-script-') + '.rs')
        selected_source.write_bytes(source.read_bytes())
        dependency = str(selected_source.relative_to(root))
        depfile.write_text(''.join(str(path) + ': ' + dependency + '\n\n'
                                   for path in [depfile, companion])
                           + dependency + ':\n# env-dep:SDKROOT=/sdk\n')
        event = {'reason': 'compiler-artifact', 'manifest_path': str(manifest),
                 'package_id': 'path+file://' + str(manifest.parent) + '#ordinary_tool@0.1.0',
                 'target': {'name': name, 'kind': ['custom-build'], 'crate_types': ['bin'],
                            'src_path': str(selected_source)}, 'filenames': [str(output)]}
        return SimpleNamespace(event=event, output=output, companion=companion,
                               depfile=depfile, source=selected_source.resolve(), dependency=dependency)
    return arrange


@pytest.mark.parametrize('name', ['build-script-build', 'build-script-script', 'build-script-custom_build'])
def test_custom_build_target_selects_exact_normalized_family(custom_build_artifact, name):
    selected = custom_build_artifact(name)
    assert audit.artifact_depfiles(selected.event) == {selected.depfile}
    assert audit.inputs(selected.depfile) == [selected.source]


def test_custom_build_can_use_an_external_fixed_target_directory(custom_build_artifact):
    selected = custom_build_artifact(external=True)
    assert not selected.output.is_relative_to(audit.ROOT)
    assert audit.artifact_depfiles(selected.event) == {selected.depfile}


def test_custom_build_never_selects_neighboring_depfile_families(custom_build_artifact):
    selected = custom_build_artifact('build-script-build')
    for name in ['build_script_build-fedcba0987654321.d', 'build-script-build.d', 'arbitrary.d']:
        selected.depfile.with_name(name).write_text('unrelated invalid depfile')
    assert audit.artifact_depfiles(selected.event) == {selected.depfile}
    selected.depfile.unlink()
    with pytest.raises(ValueError, match='Missing native Cargo output'):
        audit.artifact_depfiles(selected.event)


@pytest.mark.parametrize('change', ['bytes', 'missing', 'different_hash', 'symlink'])
def test_custom_build_companion_must_match_selected_executable(custom_build_artifact, change):
    selected = custom_build_artifact()
    if change == 'bytes':
        selected.companion.write_bytes(b'x' * selected.output.stat().st_size)
    elif change == 'different_hash':
        selected.companion.rename(selected.companion.with_name('build_script_script-fedcba0987654321'))
    else:
        selected.companion.unlink()
        if change == 'symlink':
            selected.companion.symlink_to(selected.output)
    with pytest.raises(ValueError):
        audit.artifact_depfiles(selected.event)


@pytest.mark.parametrize('change', ['wrong_target', 'wrong_source', 'different_inputs',
                                  'extra_rule', 'duplicate_rule', 'missing', 'symlink'])
def test_custom_build_depfile_binds_exact_outputs_and_source(custom_build_artifact, change):
    selected = custom_build_artifact()
    text = selected.depfile.read_text()
    other = selected.source.with_name('other.rs')
    other.write_text('fn main() { println!("other"); }')
    if change == 'wrong_target':
        text = text.replace(str(selected.companion) + ': ', str(selected.output) + ': ')
    elif change == 'wrong_source':
        text = text.replace(selected.dependency, str(other))
    elif change == 'different_inputs':
        text = text.replace(str(selected.companion) + ': ' + selected.dependency,
                            str(selected.companion) + ': ' + str(other))
    elif change in {'extra_rule', 'duplicate_rule'}:
        target = selected.output if change == 'extra_rule' else selected.companion
        text += str(target) + ': ' + selected.dependency + '\n'
    else:
        selected.depfile.unlink()
        if change == 'symlink':
            original = selected.depfile.with_name('original.d')
            original.write_text(text)
            selected.depfile.symlink_to(original)
    if change not in {'missing', 'symlink'}:
        selected.depfile.write_text(text)
    with pytest.raises(ValueError):
        audit.artifact_depfiles(selected.event)


@pytest.mark.parametrize('change', ['wrong_name', 'invalid_name', 'extra_kind', 'wrong_type',
                                  'extra_filename', 'non_family_directory', 'symlink_output'])
def test_custom_build_event_must_describe_selected_target(custom_build_artifact, change):
    selected = custom_build_artifact()
    if change == 'wrong_name':
        selected.event['target']['name'] = 'build-script-other'
    elif change == 'invalid_name':
        selected.event['target']['name'] = '../script'
    elif change == 'extra_kind':
        selected.event['target']['kind'].append('bin')
    elif change == 'wrong_type':
        selected.event['target']['crate_types'] = ['lib']
    elif change == 'extra_filename':
        selected.event['filenames'].append(str(selected.companion))
    elif change == 'non_family_directory':
        moved = selected.output.parent.with_name('ordinary_tool-not-a-cargo-hash')
        selected.output.parent.rename(moved)
        selected.event['filenames'] = [str(moved / selected.output.name)]
    else:
        selected.output.unlink()
        selected.output.symlink_to(selected.companion)
    with pytest.raises(ValueError):
        audit.artifact_depfiles(selected.event)


def test_missing_local_depfile_diagnostic_identifies_package_and_manifest(tmp_path, monkeypatch):
    monkeypatch.setattr(audit, 'ROOT', tmp_path)
    manifest = str(tmp_path / 'crates/ordinary_tool/Cargo.toml')
    package = 'path+file://' + str(tmp_path / 'crates/ordinary_tool') + '#ordinary_tool@0.1.0'
    events = [{'reason': 'compiler-artifact', 'package_id': package, 'manifest_path': manifest,
               'target': {'name': 'ordinary_tool', 'kind': ['lib'], 'crate_types': ['rlib']},
               'filenames': [str(tmp_path / 'target/debug/deps/libordinary_tool-1234.rlib')]},
              {'reason': 'build-finished', 'success': True}]
    cargo_json = tmp_path / 'cargo.jsonl'
    cargo_json.write_text(''.join(json.dumps(event) + '\n' for event in events))
    monkeypatch.setattr(sys, 'argv', ['audit_native_source_inputs.py', '--cargo-json', str(cargo_json),
                                    '--output', str(tmp_path / 'audit.json')])
    with pytest.raises(ValueError, match='No exact depfile') as error:
        audit.main()
    assert package in str(error.value) and manifest in str(error.value)


@pytest.fixture
def native_artifact(tmp_path, monkeypatch):
    root = tmp_path / 'workspace'
    monkeypatch.setattr(audit, 'ROOT', root)
    source = root / 'crates/ordinary_sdk/src/lib.rs'
    source.parent.mkdir(parents=True)
    source.write_text('pub fn sdk() {}')
    manifest = source.parent.parent / 'Cargo.toml'
    manifest.write_text('[package]\nname = "ordinary_sdk"\nversion = "0.1.0"\n')
    name = 'ordinary_sdk'
    def arrange(types=('staticlib',), tag='-1234abcd', dynamic='.dylib', external=False):
        profile = tmp_path / 'fixed-native-lane/release' if external else root / 'target/warm/target/release'
        (profile / 'deps').mkdir(parents=True)
        extensions = {'staticlib': '.a', 'cdylib': dynamic, 'rlib': '.rlib'}
        outputs, deps = [], []
        for kind in types:
            output = profile / ('lib' + name + extensions[kind])
            dependency = profile / 'deps' / ('lib' + name + tag + extensions[kind])
            output.write_bytes(b'native fixture for ' + kind.encode())
            dependency.write_bytes(output.read_bytes())
            outputs.append(output)
            deps.append(dependency)
        direct = profile / 'deps' / (name + tag + '.d')
        aggregate = profile / ('lib' + name + '.d')
        direct.write_text(''.join(str(path) + ': ' + str(source) + '\n\n'
                                 for path in [direct, *deps]) + str(source) + ':\n# env-dep:SDKROOT=/sdk\n')
        aggregate.write_text(str(outputs[-1]) + ': ' + str(source) + '\n')
        event = {'reason': 'compiler-artifact', 'manifest_path': str(manifest),
                 'target': {'name': name, 'kind': list(types), 'crate_types': list(types), 'src_path': str(source)},
                 'filenames': [str(path) for path in outputs]}
        return SimpleNamespace(event=event, outputs=outputs, deps=deps, direct=direct,
                               aggregate=aggregate, source=source, profile=profile)
    return arrange


@pytest.mark.parametrize('types,tag,dynamic', [
    (('staticlib',), '-1234abcd', '.dylib'),
    (('cdylib', 'staticlib', 'rlib'), '', '.dylib'),
    (('cdylib', 'staticlib', 'rlib'), '-fedc4321', '.so'),
])
def test_top_level_native_outputs_use_exact_direct_and_aggregate(native_artifact, types, tag, dynamic):
    selected = native_artifact(types, tag, dynamic)
    records = []
    assert audit.artifact_depfiles(selected.event, records) == {selected.direct, selected.aggregate}
    assert len(records) == 1 and len(records[0]['outputs']) == len(types)
    assert {row['output'] for row in records[0]['outputs']} == set(selected.event['filenames'])
    assert audit.native_artifact_depfiles(selected.event)[1] == records[0]


def test_ordinary_depfile_selection_is_unchanged(native_artifact):
    selected = native_artifact()
    selected.event['filenames'] = [str(selected.deps[0])]
    records = []
    assert audit.artifact_depfiles(selected.event, records) == {selected.direct}
    assert records == []


def test_native_outputs_can_use_an_external_fixed_target_directory(native_artifact):
    selected = native_artifact(external=True)
    assert not selected.profile.is_relative_to(audit.ROOT)
    assert audit.artifact_depfiles(selected.event) == {selected.direct, selected.aggregate}


def test_unrelated_nonmatching_native_output_is_not_selected(native_artifact):
    selected = native_artifact()
    (selected.profile / 'deps/libordinary_sdk-deadbeef.a').write_bytes(b'stale')
    assert audit.artifact_depfiles(selected.event) == {selected.direct, selected.aggregate}


@pytest.mark.parametrize('change', ['mismatch', 'missing', 'ambiguous', 'symlink', 'different_family'])
def test_every_native_companion_must_bind_uniquely(native_artifact, change):
    selected = native_artifact(('cdylib', 'staticlib', 'rlib'), '')
    companion = selected.deps[1]
    if change == 'mismatch':
        companion.write_bytes(b'stale archive')
    elif change == 'missing':
        companion.unlink()
    elif change == 'ambiguous':
        companion.with_name('libordinary_sdk-deadbeef.a').write_bytes(companion.read_bytes())
    elif change == 'different_family':
        companion.rename(companion.with_name('libordinary_sdk-deadbeef.a'))
    else:
        companion.unlink()
        companion.symlink_to(selected.outputs[1])
    with pytest.raises(ValueError):
        audit.artifact_depfiles(selected.event)


@pytest.mark.parametrize('change', ['wrong_target', 'missing_source', 'different_inputs', 'extra_rule',
                                  'duplicate_rule', 'malformed', 'unknown_phony', 'missing', 'symlink'])
def test_native_direct_depfile_cannot_drop_or_guess_inputs(native_artifact, change):
    selected = native_artifact()
    text = selected.direct.read_text()
    if change == 'wrong_target':
        text = text.replace(str(selected.deps[0]), str(selected.outputs[0]))
    elif change == 'missing_source':
        text = text.replace(str(selected.source), str(selected.source.with_name('other.rs')))
    elif change == 'different_inputs':
        text = text.replace(str(selected.deps[0]) + ': ' + str(selected.source),
                            str(selected.deps[0]) + ': other.rs')
    elif change == 'extra_rule':
        text += str(selected.outputs[0]) + ': ' + str(selected.source) + '\n'
    elif change == 'duplicate_rule':
        text += str(selected.deps[0]) + ': ' + str(selected.source) + '\n'
    elif change == 'malformed':
        text += 'not a dependency rule\n'
    elif change == 'unknown_phony':
        text += 'not-an-input.rs:\n'
    elif change == 'missing':
        selected.direct.unlink()
    else:
        selected.direct.unlink()
        selected.direct.symlink_to(selected.aggregate)
    if change not in {'missing', 'symlink'}:
        selected.direct.write_text(text)
    with pytest.raises(ValueError):
        audit.artifact_depfiles(selected.event)


@pytest.mark.parametrize('change', ['wrong_target', 'missing_source', 'different_inputs', 'missing'])
def test_native_aggregate_is_supplemental_but_must_match_event(native_artifact, change):
    selected = native_artifact()
    if change == 'missing':
        selected.aggregate.unlink()
    else:
        text = selected.aggregate.read_text()
        if change == 'wrong_target':
            text = text.replace(str(selected.outputs[0]), str(selected.deps[0]))
        elif change == 'missing_source':
            text = text.replace(str(selected.source), 'other.rs')
        else:
            text += str(selected.outputs[0]) + ': other.rs\n'
        selected.aggregate.write_text(text)
    with pytest.raises(ValueError):
        audit.artifact_depfiles(selected.event)


@pytest.mark.parametrize('change', ['extra_filename', 'wrong_kind', 'wrong_name', 'wrong_source'])
def test_native_event_declaration_must_match_all_outputs(native_artifact, change):
    selected = native_artifact()
    if change == 'extra_filename':
        selected.event['filenames'].append(str(selected.aggregate))
    elif change == 'wrong_kind':
        selected.event['target']['kind'] = ['rlib']
    elif change == 'wrong_name':
        selected.event['target']['name'] = 'different_sdk'
    else:
        selected.event['target']['src_path'] = str(selected.source.with_name('missing.rs'))
    with pytest.raises(ValueError):
        audit.artifact_depfiles(selected.event)


def test_native_output_guards_remain_active_with_optimized_python(native_artifact):
    selected = native_artifact()
    selected.deps[0].write_bytes(b'different artifact')
    command = [sys.executable, '-O', '-B', '-c',
               'import json,runpy,sys; from pathlib import Path; '
               'm=runpy.run_path(sys.argv[1]); f=m["artifact_depfiles"]; '
               'f.__globals__["ROOT"]=Path(sys.argv[2]); f(json.loads(sys.argv[3]))',
               str(Path(audit.__file__).resolve()), str(audit.ROOT), json.dumps(selected.event)]
    result = subprocess.run(command, text=True, capture_output=True)
    assert result.returncode != 0 and 'ValueError: Need one byte-identical' in result.stderr


def test_native_mapping_changes_during_containment_are_rejected(native_artifact):
    artifact = native_artifact()
    _, mapping = audit.native_artifact_depfiles(artifact.event)
    artifact.deps[0].write_bytes(b'changed after selection')
    with pytest.raises(ValueError, match='byte-identical'):
        audit.recheck_native_artifact_mappings([mapping])


def test_native_mapping_failure_prevents_a_passing_audit_output(selected, monkeypatch):
    def changed(_event):
        raise ValueError('Native outputs changed during audit')
    monkeypatch.setattr(audit, 'native_artifact_depfiles', changed)
    with pytest.raises(ValueError, match='outputs changed'):
        audit.audit(selected.args, [], {selected.depfile}, [],
                    selected.args.output.parent / 'source-snapshot',
                    selected.digest, selected.digest, selected.watched, [{'event': {}}])
    assert not selected.args.output.exists()


@pytest.fixture
def kotodama_generator(selected):
    root = selected.root / 'crates/kotodama_lang'
    # Explicit expected originals: do not derive the fixture from the allowlist.
    originals = ['Cargo.toml', 'build.rs', 'grammar/v1.lex', 'src/i18n/generator.rs',
                 'src/i18n/translations/messages.v1.tsv',
                 'src/assets/diagnostics_v1/diagnostic_explanations_v1.tsv',
                 'src/assets/diagnostics_v1/compile_fail_cases_v1.tsv',
                 'src/assets/diagnostics_v1/secret_reject_cases_v1.tsv']
    for name in originals:
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('canonical original: ' + name)
        selected.watched.add(path)
    out = selected.root / 'target/debug/build/kotodama_lang-1234abcd/out'
    out.mkdir(parents=True)
    outputs = [out / name for name in ('kotodama_diagnostic_explanations.rs',
               'kotodama_i18n_v1.rs', 'kotodama_v1_lexical.rs')]
    for path in outputs:
        path.write_bytes(('actual generated fixture: ' + path.name).encode())
    package = 'path+file://' + str(root) + '#2.0.0-rc.2.0'
    events = [
        {'reason': 'build-script-executed', 'package_id': package,
         'out_dir': str(out), 'cfgs': [], 'env': []},
        {'reason': 'compiler-artifact', 'package_id': package,
         'target': {'kind': ['custom-build'], 'src_path': str(root / 'build.rs')},
         'manifest_path': str(root / 'Cargo.toml'), 'features': [], 'filenames': []},
    ]
    selected.depfile.write_text(selected.depfile.read_text().rstrip() + ' '
                               + ' '.join(map(str, outputs)) + '\n')
    return SimpleNamespace(root=root, originals=originals, out=out,
                           outputs=outputs, events=events)


def test_kotodama_exact_outputs_bind_all_generator_originals(selected, kotodama_generator):
    item = kotodama_generator
    selected.run(item.events)
    result = json.loads(selected.args.output.read_text())
    assert result['passed'] and result['omittedCanonicalInputs'] == []
    records = result['canonicalGeneratedInputs']
    assert {Path(row['path']) for row in records} == set(item.outputs)
    for row in records:
        assert row['sha256'] == audit.sha(Path(row['path']))
        assert {Path(value['path']) for value in row['maintainedGeneratorInputs']} == {
            item.root / name for name in item.originals}
    assert result['externalDependencyGeneratedInputs'] == []


@pytest.mark.parametrize('missing', [
    'Cargo.toml', 'build.rs', 'grammar/v1.lex', 'src/i18n/generator.rs', 'src/i18n/translations/messages.v1.tsv',
    'src/assets/diagnostics_v1/diagnostic_explanations_v1.tsv',
    'src/assets/diagnostics_v1/compile_fail_cases_v1.tsv',
    'src/assets/diagnostics_v1/secret_reject_cases_v1.tsv',
])
def test_kotodama_cannot_admit_output_without_each_original(selected, kotodama_generator, missing):
    selected.watched.remove(kotodama_generator.root / missing)
    with pytest.raises(ValueError, match='generator input omitted'):
        audit.canonical_generated_inputs(kotodama_generator.events, selected.watched)


@pytest.mark.parametrize('change', ['missing-builder', 'wrong-builder', 'wrong-out-dir',
                                  'missing-output', 'symlink-output'])
def test_kotodama_requires_exact_selected_producer_and_regular_output(
        selected, kotodama_generator, tmp_path, change):
    item = kotodama_generator
    if change == 'missing-builder':
        item.events.pop()
    elif change == 'wrong-builder':
        wrong = item.root / 'other.rs'; wrong.write_text('different producer')
        item.events[1]['target']['src_path'] = str(wrong)
    elif change == 'wrong-out-dir':
        item.events[0]['out_dir'] = str(item.root)
    else:
        item.outputs[0].unlink()
        if change == 'symlink-output':
            external = tmp_path / 'other.rs'; external.write_text('outside')
            item.outputs[0].symlink_to(external)
    with pytest.raises(ValueError):
        audit.canonical_generated_inputs(item.events, selected.watched)


def test_kotodama_does_not_admit_other_files_in_same_out_dir(selected, kotodama_generator):
    unexpected = kotodama_generator.out / 'unreviewed.rs'
    unexpected.write_text('not one of the three selected generated inputs')
    selected.depfile.write_text(selected.depfile.read_text().rstrip() + ' ' + str(unexpected) + '\n')
    with pytest.raises(SystemExit, match='1'):
        selected.run(kotodama_generator.events)
    assert json.loads(selected.args.output.read_text())['omittedCanonicalInputs'] == [str(unexpected)]


def test_kotodama_generated_output_cannot_change_during_audit(selected, kotodama_generator, monkeypatch):
    def changed(_tool):
        kotodama_generator.outputs[0].write_text('changed during audit')
        return selected.digest, selected.watched
    monkeypatch.setattr(audit, 'actual_snapshot', changed)
    with pytest.raises(ValueError, match='generated output changed during audit'):
        selected.run(kotodama_generator.events)
    assert not selected.args.output.exists()


@pytest.fixture
def oid_generator(selected, tmp_path):
    root = tmp_path / 'cargo/registry/src/index-fixture/oid-registry-0.8.1'
    originals = ['Cargo.toml', 'build.rs', 'src/load.rs', 'assets/oid_db.txt']
    archive = root.parents[2] / 'cache/index-fixture/oid-registry-0.8.1.crate'
    archive.parent.mkdir(parents=True)
    with tarfile.open(archive, 'w:gz') as package:
        for name in originals:
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            data = ('pinned registry original: ' + name).encode()
            path.write_bytes(data)
            info = tarfile.TarInfo('oid-registry-0.8.1/' + name); info.size = len(data)
            package.addfile(info, io.BytesIO(data))
    checksum = audit.sha(archive)
    (selected.root / 'Cargo.lock').write_text('[[package]]\nname = "oid-registry"\n'
        'version = "0.8.1"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n'
        'checksum = "' + checksum + '"\n')
    out = selected.root / 'target/debug/build/oid-registry-1234abcd/out'
    out.mkdir(parents=True)
    output = out / 'oid_db.rs'; output.write_text('actual generated OID fixture')
    package = 'registry+https://github.com/rust-lang/crates.io-index#oid-registry@0.8.1'
    events = [
        {'reason': 'build-script-executed', 'package_id': package,
         'out_dir': str(out), 'cfgs': [], 'env': []},
        {'reason': 'compiler-artifact', 'package_id': package,
         'target': {'kind': ['custom-build'], 'src_path': str(root / 'build.rs')},
         'manifest_path': str(root / 'Cargo.toml'), 'features': ['registry'], 'filenames': []},
    ]
    selected.depfile.write_text(selected.depfile.read_text().rstrip() + ' ' + str(output) + '\n')
    return SimpleNamespace(root=root, originals=originals, archive=archive,
                           output=output, events=events, checksum=checksum)


def test_oid_output_binds_exact_archive_build_include_and_data(selected, oid_generator):
    item = oid_generator
    selected.run(item.events)
    result = json.loads(selected.args.output.read_text())
    assert result['passed'] and result['omittedCanonicalInputs'] == []
    [record] = result['externalDependencyGeneratedInputs']
    assert record['path'] == str(item.output)
    assert record['sha256'] == audit.sha(item.output)
    assert record['cargoLockChecksum'] == record['registryArchiveSha256'] == item.checksum
    assert {Path(row['path']) for row in record['maintainedGeneratorInputs']} == {
        item.root / name for name in item.originals}
    assert result['canonicalGeneratedInputs'] == []


@pytest.mark.parametrize('changed', ['Cargo.toml', 'build.rs', 'src/load.rs', 'assets/oid_db.txt'])
def test_oid_cannot_borrow_archive_for_changed_generator_original(oid_generator, changed):
    (oid_generator.root / changed).write_text('changed since pinned archive')
    with pytest.raises(ValueError, match='differs from pinned registry archive'):
        audit.external_generated_inputs(oid_generator.events)


@pytest.mark.parametrize('change', ['checksum', 'version', 'missing-builder', 'missing-output', 'symlink-output'])
def test_oid_requires_pinned_version_archive_producer_and_output(selected, oid_generator, tmp_path, change):
    item = oid_generator
    if change == 'checksum':
        path = selected.root / 'Cargo.lock'
        path.write_text(path.read_text().replace(item.checksum, '00' * 32))
    elif change == 'version':
        item.events[0]['package_id'] = item.events[0]['package_id'].replace('@0.8.1', '@0.8.2')
    elif change == 'missing-builder':
        item.events.pop()
    else:
        item.output.unlink()
        if change == 'symlink-output':
            external = tmp_path / 'other.rs'; external.write_text('outside')
            item.output.symlink_to(external)
    with pytest.raises(ValueError):
        audit.external_generated_inputs(item.events)


def test_oid_does_not_admit_other_files_in_same_out_dir(selected, oid_generator):
    unexpected = oid_generator.output.with_name('unreviewed.rs')
    unexpected.write_text('not the selected OID output')
    selected.depfile.write_text(selected.depfile.read_text().rstrip() + ' ' + str(unexpected) + '\n')
    with pytest.raises(SystemExit, match='1'):
        selected.run(oid_generator.events)
    assert json.loads(selected.args.output.read_text())['omittedCanonicalInputs'] == [str(unexpected)]


@pytest.fixture(params=[('serde', '1.0.229', '229'),
                        ('serde_core', '1.0.229', '229'),
                        ('thiserror', '2.0.21', '21')])
def private_module_generator(selected, tmp_path, request):
    """Synthetic archive exercises custody guards, not registry qualification."""
    name, version, suffix = request.param
    identity = f'{name}-{version}'
    root = tmp_path / 'cargo/registry/src/index-fixture' / identity
    originals = ['Cargo.toml', 'build.rs']
    if name == 'thiserror':
        originals.append('build/probe.rs')
    archive = root.parents[2] / 'cache/index-fixture' / f'{identity}.crate'
    archive.parent.mkdir(parents=True)
    with tarfile.open(archive, 'w:gz') as package:
        for relative in originals:
            path = root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            data = f'synthetic pinned {identity}/{relative}'.encode()
            path.write_bytes(data)
            info = tarfile.TarInfo(f'{identity}/{relative}')
            info.size = len(data)
            package.addfile(info, io.BytesIO(data))
    checksum = audit.sha(archive)
    (selected.root / 'Cargo.lock').write_text(
        f'[[package]]\nname = "{name}"\nversion = "{version}"\n'
        'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
        f'checksum = "{checksum}"\n')
    out = selected.root / f'target/debug/build/{name}-1234abcd/out'
    out.mkdir(parents=True)
    output = out / 'private.rs'
    # Independent reviewed output literal, including serde's extra core import.
    module = ('#[doc(hidden)]\npub mod __privatePATCH {\n'
              '    #[doc(hidden)]\n    pub use crate::private::*;\n}\n')
    if name == 'serde':
        module += 'use serde_core::__privatePATCH as serde_core_private;\n'
    output.write_text(module.replace('PATCH', suffix))
    package_id = f'registry+https://github.com/rust-lang/crates.io-index#{name}@{version}'
    events = [
        {'reason': 'build-script-executed', 'package_id': package_id,
         'out_dir': str(out), 'cfgs': [], 'env': []},
        {'reason': 'compiler-artifact', 'package_id': package_id,
         'target': {'kind': ['custom-build'], 'src_path': str(root / 'build.rs')},
         'manifest_path': str(root / 'Cargo.toml'), 'features': [], 'filenames': []},
    ]
    selected.depfile.write_text(selected.depfile.read_text().rstrip() + ' ' + str(output) + '\n')
    return SimpleNamespace(name=name, version=version, root=root, originals=originals,
                           archive=archive, output=output, events=events, checksum=checksum)


def test_reviewed_private_module_binds_exact_archive_and_output(selected, private_module_generator):
    item = private_module_generator
    selected.run(item.events)
    result = json.loads(selected.args.output.read_text())
    assert result['passed'] and result['omittedCanonicalInputs'] == []
    [record] = result['externalDependencyGeneratedInputs']
    assert record['path'] == str(item.output)
    assert record['sha256'] == audit.sha(item.output)
    assert record['cargoLockChecksum'] == record['registryArchiveSha256'] == item.checksum
    assert {Path(row['path']) for row in record['maintainedGeneratorInputs']} == {
        item.root / relative for relative in item.originals}


@pytest.mark.parametrize('changed', ['Cargo.toml', 'build.rs', 'probe', 'archive',
                                     'lock-checksum', 'output-suffix', 'output-code',
                                     'missing-builder', 'extra-output'])
def test_reviewed_private_module_rejects_changed_custody_or_output(
        selected, private_module_generator, changed):
    item = private_module_generator
    if changed in ('Cargo.toml', 'build.rs', 'probe'):
        relative = item.originals[-1] if changed == 'probe' else changed
        (item.root / relative).write_text('changed generator source')
        message = 'differs from pinned registry archive'
    elif changed == 'archive':
        item.archive.write_bytes(item.archive.read_bytes() + b'changed archive')
        message = 'registry archive checksum mismatch'
    elif changed == 'lock-checksum':
        lock = selected.root / 'Cargo.lock'
        lock.write_text(lock.read_text().replace(item.checksum, '00' * 32))
        message = 'registry archive checksum mismatch'
    elif changed in ('output-suffix', 'output-code'):
        original = item.output.read_text()
        item.output.write_text(original.replace('__private', '__private0')
                               if changed == 'output-suffix' else original + 'pub fn injected() {}\n')
        message = 'Unexpected private module generation'
    elif changed == 'missing-builder':
        item.events.pop()
        message = 'Missing or ambiguous exact dependency generator'
    else:
        extra = item.output.with_name('unreviewed.rs')
        extra.write_text('not the single reviewed private module')
        selected.depfile.write_text(selected.depfile.read_text().rstrip() + ' ' + str(extra) + '\n')
        with pytest.raises(SystemExit, match='1'):
            selected.run(item.events)
        assert json.loads(selected.args.output.read_text())['omittedCanonicalInputs'] == [str(extra)]
        return
    with pytest.raises(ValueError, match=message):
        audit.external_generated_inputs(item.events)


@pytest.mark.parametrize('name,version', [
    ('serde', '1.0.228'), ('serde', '1.0.230'),
    ('serde_core', '1.0.228'), ('serde_core', '1.0.230'),
    ('thiserror', '2.0.18'), ('thiserror', '2.0.22'),
])
def test_private_module_admission_rejects_retired_and_unreviewed_versions(selected, name, version):
    with pytest.raises(ValueError, match='Unreviewed generated dependency version'):
        audit.external_generated_inputs([
            {'reason': 'build-script-executed',
             'package_id': f'registry+https://github.com/rust-lang/crates.io-index#{name}@{version}'}])


@pytest.fixture
def reviewed_external_generator(selected, tmp_path, monkeypatch):
    """Archive-backed fixtures with explicit producer inputs, independent of policy."""
    def arrange(name):
        versions = {'mime_guess': '2.0.5', 'rustversion': '1.0.23'}
        version = versions[name]
        root = tmp_path / f'cargo/registry/src/index-fixture/{name}-{version}'
        if name == 'mime_guess':
            inputs = ['Cargo.toml', 'build.rs', 'src/mime_types.rs']
            generated, filename, source = b'', 'mime_types_generated.rs', 'build.rs'
        else:
            inputs = ['Cargo.toml', 'build/build.rs', 'build/rustc.rs']
            generated = (b'crate::version::Version {\n    minor: 93,\n    patch: 1,\n'
                         b'    channel: crate::version::Channel::Stable,\n}\n')
            filename, source = 'version.expr', 'build/build.rs'
        archive = root.parents[2] / f'cache/index-fixture/{name}-{version}.crate'
        archive.parent.mkdir(parents=True, exist_ok=True)
        with tarfile.open(archive, 'w:gz') as package:
            for relative in inputs:
                path = root / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                data = b'zebra\nable able\t' if relative.startswith('words/') else relative.encode()
                path.write_bytes(data)
                info = tarfile.TarInfo(f'{name}-{version}/{relative}')
                info.size = len(data)
                package.addfile(info, io.BytesIO(data))
        checksum = audit.sha(archive)
        (selected.root / 'Cargo.lock').write_text('[[package]]\nname = "' + name + '"\nversion = "'
            + version + '"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n'
            + 'checksum = "' + checksum + '"\n')
        out = selected.root / f'target/debug/build/{name}-1234abcd/out'
        out.mkdir(parents=True)
        output = out / filename
        output.write_bytes(generated)
        package_id = f'registry+https://github.com/rust-lang/crates.io-index#{name}@{version}'
        events = [
            {'reason': 'build-script-executed', 'package_id': package_id, 'out_dir': str(out),
             'cfgs': [], 'env': [['MIME_TYPES_GENERATED_PATH', str(output)]] if name == 'mime_guess' else []},
            {'reason': 'compiler-artifact', 'package_id': package_id,
             'manifest_path': str(root / 'Cargo.toml'),
             'target': {'kind': ['custom-build'], 'src_path': str(root / source)},
             'features': [], 'filenames': []},
        ]
        compiler = tmp_path / 'rustc-fixture'
        compiler.write_bytes(b'actual compiler executable fixture')
        compiler.chmod(0o700)
        monkeypatch.setenv('RUSTC', str(compiler))
        verbose = ('rustc 1.93.1 (01f6ddf75 2026-02-11)\nbinary: rustc\n'
                   'commit-hash: 01f6ddf7588f42ae2d7eb0a2f21d44e8e96674cf\n'
                   'commit-date: 2026-02-11\nhost: aarch64-apple-darwin\n'
                   'release: 1.93.1\nLLVM version: 21.1.8\n')
        identity = {'path': str(compiler), 'sha256': audit.sha(compiler), 'versionVerbose': verbose}
        cargo_json = tmp_path / 'successful-cargo.jsonl'
        cargo_json.write_text('\n'.join(json.dumps(event) for event in events)
                              + '\n' + json.dumps({'reason': 'build-finished', 'success': True}) + '\n')
        selected.args.cargo_json = cargo_json
        selected.args.cargo_json_sha256 = audit.sha(cargo_json)
        evidence = tmp_path / 'compiler-evidence.json'
        evidence.write_text(json.dumps({'schema': 'iroha-rustc-build-evidence-v1',
                                       'before': identity, 'after': identity, 'cargoJsonSha256': audit.sha(cargo_json)}))
        def execute(command, **kwargs):
            assert command == [str(compiler), '--version', '--verbose']
            assert kwargs['cwd'] == selected.root
            return subprocess.CompletedProcess(command, 0, verbose, '')
        monkeypatch.setattr(audit.subprocess, 'run', execute)
        selected.args.rustc_evidence = evidence
        selected.depfile.write_text(selected.depfile.read_text().rstrip() + ' ' + str(output) + '\n')
        return SimpleNamespace(root=root, originals=inputs, archive=archive, output=output,
                               events=events, checksum=checksum, compiler=compiler, evidence=evidence,
                               verbose=verbose, identity=identity, cargo_json=cargo_json)
    return arrange


@pytest.mark.parametrize('name', ['mime_guess', 'rustversion'])
def test_reviewed_generators_bind_every_archive_original_and_exact_output(selected, reviewed_external_generator, name):
    item = reviewed_external_generator(name)
    selected.run(item.events)
    result = json.loads(selected.args.output.read_text())
    assert result['passed'] and result['omittedCanonicalInputs'] == []
    [record] = result['externalDependencyGeneratedInputs']
    assert record['cargoLockChecksum'] == record['registryArchiveSha256'] == item.checksum
    assert {Path(row['path']) for row in record['maintainedGeneratorInputs']} == {
        item.root / relative for relative in item.originals}
    if name == 'rustversion':
        evidence = record['compilerEvidence']
        assert evidence['before'] == evidence['after'] == item.identity
        assert evidence['evidenceSha256'] == audit.sha(item.evidence)
    else:
        assert 'compilerEvidence' not in record


@pytest.mark.parametrize('name,relative', [
    ('mime_guess', 'Cargo.toml'), ('mime_guess', 'build.rs'), ('mime_guess', 'src/mime_types.rs'),
    ('rustversion', 'Cargo.toml'), ('rustversion', 'build/build.rs'), ('rustversion', 'build/rustc.rs'),
])
def test_reviewed_producer_original_cannot_differ_from_archive(reviewed_external_generator, name, relative):
    item = reviewed_external_generator(name)
    (item.root / relative).write_text('changed producer input')
    with pytest.raises(ValueError, match='differs from pinned registry archive'):
        audit.external_generated_inputs(item.events, rustc_evidence=item.evidence, cargo_json=item.cargo_json)


@pytest.mark.parametrize('name', ['mime_guess', 'rustversion'])
def test_reviewed_generator_rejects_changed_output_and_unreviewed_siblings(selected, reviewed_external_generator, name):
    item = reviewed_external_generator(name)
    original = item.output.read_bytes()
    item.output.write_bytes(original + b' ')
    with pytest.raises(ValueError, match='Unexpected'):
        audit.external_generated_inputs(item.events, rustc_evidence=item.evidence, cargo_json=item.cargo_json)
    item.output.write_bytes(original)
    sibling = item.output.with_name('unreviewed.rs')
    sibling.write_text('not reviewed')
    selected.depfile.write_text(selected.depfile.read_text().rstrip() + ' ' + str(sibling) + '\n')
    with pytest.raises(SystemExit, match='1'):
        selected.run(item.events)
    assert json.loads(selected.args.output.read_text())['omittedCanonicalInputs'] == [str(sibling)]


@pytest.mark.parametrize('feature', ['rev-mappings', 'phf', 'default', 'unknown'])
def test_mime_feature_branches_require_separate_producer_review(reviewed_external_generator, feature):
    item = reviewed_external_generator('mime_guess')
    item.events[1]['features'] = [feature]
    with pytest.raises(ValueError, match='Unreviewed mime_guess generator feature'):
        audit.external_generated_inputs(item.events)


def test_rustversion_evidence_cannot_choose_an_executable(reviewed_external_generator, monkeypatch):
    item = reviewed_external_generator('rustversion')
    other = item.compiler.with_name('other')
    other.write_bytes(item.compiler.read_bytes())
    other.chmod(0o700)
    record = json.loads(item.evidence.read_text())
    for field in ('before', 'after'):
        record[field]['path'] = str(other)
    item.evidence.write_text(json.dumps(record))
    monkeypatch.setattr(audit.subprocess, 'run', lambda *a, **k: pytest.fail('untrusted command'))
    with pytest.raises(ValueError, match='selected rustc'):
        audit.rustversion_compiler_evidence(item.evidence, item.cargo_json)


def test_rustversion_resolves_default_toolchain_behind_proxy(reviewed_external_generator, monkeypatch):
    item = reviewed_external_generator('rustversion')
    monkeypatch.delenv('RUSTC')
    toolchain = item.compiler.parent / 'toolchain'
    compiler = toolchain / 'bin' / ('rustc.exe' if audit.os.name == 'nt' else 'rustc')
    compiler.parent.mkdir(parents=True)
    item.compiler.rename(compiler)
    record = json.loads(item.evidence.read_text())
    for field in ('before', 'after'):
        record[field]['path'] = str(compiler)
    item.evidence.write_text(json.dumps(record))

    def run(command, **kwargs):
        if command == ['rustc', '--print', 'sysroot']:
            return subprocess.CompletedProcess(command, 0, str(toolchain) + '\n', '')
        assert command == [str(compiler), '--version', '--verbose']
        return subprocess.CompletedProcess(command, 0, item.verbose, '')

    monkeypatch.setattr(audit.subprocess, 'run', run)
    generated, _ = audit.rustversion_compiler_evidence(item.evidence, item.cargo_json)
    assert generated == audit.rustversion_generated_bytes(item.verbose)


@pytest.mark.parametrize('change', ['absent', 'before-after', 'bytes', 'version', 'schema', 'symlink'])
def test_rustversion_requires_matching_build_compiler_evidence(reviewed_external_generator, monkeypatch, change):
    item = reviewed_external_generator('rustversion')
    evidence = item.evidence
    if change == 'absent':
        evidence = None
    elif change == 'bytes':
        item.compiler.write_bytes(b'changed compiler')
    elif change == 'version':
        monkeypatch.setattr(audit.subprocess, 'run', lambda *a, **k:
            subprocess.CompletedProcess(a[0], 0, item.verbose.replace('1.93.1', '1.93.2'), ''))
    elif change == 'symlink':
        evidence = evidence.with_name('linked-evidence.json')
        evidence.symlink_to(item.evidence)
    else:
        record = json.loads(evidence.read_text())
        if change == 'before-after':
            record['after']['sha256'] = '00' * 32
        else:
            record['schema'] = 'unreviewed'
        evidence.write_text(json.dumps(record))
    with pytest.raises(ValueError):
        audit.external_generated_inputs(item.events, rustc_evidence=evidence, cargo_json=item.cargo_json)


@pytest.mark.parametrize('change', ['duplicate-builder', 'wrong-source', 'wrong-manifest', 'source-link',
                                  'output-link', 'archive-link', 'archive-checksum'])
def test_nested_rustversion_source_has_exact_package_binding(selected, reviewed_external_generator, change):
    item = reviewed_external_generator('rustversion')
    if change == 'duplicate-builder':
        item.events.append(item.events[1])
    elif change == 'wrong-source':
        item.events[1]['target']['src_path'] = str(item.root / 'build/rustc.rs')
    elif change == 'wrong-manifest':
        item.events[1]['manifest_path'] = str(item.root / 'build/build.rs')
    elif change == 'archive-checksum':
        item.archive.write_bytes(b'changed archive')
    else:
        path = {'source-link': item.root / 'build/rustc.rs', 'output-link': item.output,
                'archive-link': item.archive}[change]
        actual = path.with_name(path.name + '.original')
        path.rename(actual)
        path.symlink_to(actual)
    with pytest.raises(ValueError):
        audit.external_generated_inputs(item.events, rustc_evidence=item.evidence, cargo_json=item.cargo_json)


@pytest.mark.parametrize('name', ['mime_guess', 'rustversion'])
def test_reviewed_external_output_drift_prevents_audit_result(selected, reviewed_external_generator, monkeypatch, name):
    item = reviewed_external_generator(name)
    def changed(_tool):
        item.output.write_bytes(b'changed after initial validation')
        return selected.digest, selected.watched
    monkeypatch.setattr(audit, 'actual_snapshot', changed)
    with pytest.raises(ValueError, match='changed during audit'):
        selected.run(item.events)
    assert not selected.args.output.exists()


@pytest.mark.parametrize('release,channel', [('1.93.1', 'Stable'), ('1.94.0-beta.2', 'Beta'),
                                           ('1.94.0-dev', 'Dev'), ('1.94.0-nightly', 'Dev')])
def test_rustversion_renderer_matches_pinned_channel_forms(release, channel):
    version = f'rustc {release}\nbinary: rustc\nrelease: {release}\n'
    minor, patch = (93, 1) if channel == 'Stable' else (94, 0)
    expected = (f'crate::version::Version {{\n    minor: {minor},\n    patch: {patch},\n'
                f'    channel: crate::version::Channel::{channel},\n}}\n').encode()
    assert audit.rustversion_generated_bytes(version) == expected


def test_rustversion_renderer_matches_pinned_nightly_date_shape():
    version = 'rustc 1.94.0-nightly (abcdef012 2026-03-09)\nrelease: 1.94.0-nightly\n'
    expected = (b'crate::version::Version {\n    minor: 94,\n    patch: 0,\n'
                b'    channel: crate::version::Channel::Nightly(\n'
                b'        crate::date::Date {\n            year: 2026,\n'
                b'            month: 3,\n            day: 9,\n        },\n    ),\n}\n')
    assert audit.rustversion_generated_bytes(version) == expected


@pytest.mark.parametrize('version', ['', 'clippy 1.93.1\n',
    'rustc 2.0.0\nrelease: 2.0.0\n', 'rustc 1.999999.1\nrelease: 1.999999.1\n',
    'rustc 1.93.1\nrelease: 1.93.2\n', 'rustc 1.93.1-unknown\nrelease: 1.93.1-unknown\n'])
def test_rustversion_renderer_refuses_unreviewed_or_inconsistent_versions(version):
    with pytest.raises(ValueError):
        audit.rustversion_generated_bytes(version)


@pytest.mark.parametrize('change', ['missing', 'different', 'stale-digest'])
def test_rustversion_evidence_binds_exact_successful_cargo_json(reviewed_external_generator, change):
    item = reviewed_external_generator('rustversion')
    cargo_json = item.cargo_json
    if change == 'missing':
        cargo_json = None
    elif change == 'different':
        cargo_json = cargo_json.with_name('unrelated-successful-cargo.jsonl')
        cargo_json.write_text('{"reason":"build-finished","success":true}\n')
    else:
        record = json.loads(item.evidence.read_text())
        record['cargoJsonSha256'] = '00' * 32
        item.evidence.write_text(json.dumps(record))
    with pytest.raises(ValueError, match='Cargo JSON|cargo-json'):
        audit.external_generated_inputs(item.events, rustc_evidence=item.evidence, cargo_json=cargo_json)


def test_rustversion_cargo_json_drift_prevents_audit_result(selected, reviewed_external_generator, monkeypatch):
    item = reviewed_external_generator('rustversion')
    def changed(_tool):
        item.cargo_json.write_text(item.cargo_json.read_text() + ' ')
        return selected.digest, selected.watched
    monkeypatch.setattr(audit, 'actual_snapshot', changed)
    with pytest.raises(ValueError, match='changed during audit'):
        selected.run(item.events)
    assert not selected.args.output.exists()


def test_cargo_json_drift_after_main_selection_is_rejected(selected, reviewed_external_generator):
    item = reviewed_external_generator('rustversion')
    item.cargo_json.write_text(item.cargo_json.read_text() + ' ')
    with pytest.raises(ValueError, match='Cargo JSON changed after artifact selection'):
        selected.run(item.events)
    assert not selected.args.output.exists()
