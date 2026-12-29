"""Pure source custody tests; inert dictionaries never qualify a native artifact."""
import copy
import hashlib
from pathlib import Path
import subprocess
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts'))
import native_sdk_source_custody as custody


def test_only_exact_device_fixture_cargo_output_is_pruned(tmp_path):
    root = tmp_path / 'worktree'
    package = root / 'experiments/kagemusha-spartan'
    fixture = package / 'device/runtime'
    metadata = {'target_directory': str(root / 'target/native-host')}
    assert custody._source_directories(
        ['src', 'target', 'include'], fixture, package, root, metadata
    ) == ['include', 'src']
    # A Rust source namespace named target and other unrecognized nested target
    # paths remain captured; the rule does not erase source by basename.
    for owner in (fixture / 'src', package / 'other-fixture'):
        assert custody._source_directories(
            ['src', 'target'], owner, package, root, metadata
        ) == ['src', 'target']


def test_only_exact_experiment_artifact_output_is_pruned(tmp_path):
    root = tmp_path / 'worktree'
    package = root / 'experiments/kagemusha-spartan'
    metadata = {'target_directory': str(root / 'target/native-host')}
    assert custody._source_directories(
        ['src', 'output', 'device'], package, package, root, metadata
    ) == ['device', 'src']
    for owner in (package / 'src', package / 'device', root / 'crates/another'):
        assert custody._source_directories(
            ['output', 'src'], owner, package, root, metadata
        ) == ['output', 'src']


def custom_build_fixture(tmp_path, stem):
    """Retain inert Cargo alias, exact rustc owner and emitted output rule."""
    owner = tmp_path / 'build' / 'dependency-0123456789abcdef'
    owner.mkdir(parents=True)
    target = 'build-script-' + stem
    alias = owner / target
    compiled = owner / (target.replace('-', '_') + '-0123456789abcdef')
    depfile = Path(str(compiled) + '.d')
    alias.write_bytes(b'inert custom build bytes')
    compiled.write_bytes(alias.read_bytes())
    depfile.write_text(f'{compiled}: /source/builder/{stem}.rs\n')
    message = {'target': {'kind': ['custom-build'], 'name': target,
                          'src_path': f'/source/builder/{stem}.rs'},
               'filenames': [str(alias)]}
    return message, alias, compiled, depfile


@pytest.mark.parametrize('stem', ['build', 'main'])
def test_custom_build_alias_binds_exact_selected_target_and_bytes(tmp_path, stem):
    message, alias, _, depfile = custom_build_fixture(tmp_path, stem)
    assert custody.dep_files(message) == [depfile]
    assert custody.dep_info_names(message) == {str(alias) + '.d', str(depfile)}


@pytest.mark.parametrize('mutation', ['target', 'source', 'alias', 'hash', 'bytes', 'output', 'symlink'])
def test_custom_build_alias_refuses_wrong_owner_or_substituted_bytes(tmp_path, mutation):
    message, alias, compiled, depfile = custom_build_fixture(tmp_path, 'main')
    if mutation == 'target':
        message['target']['name'] = 'build-script-build'
    elif mutation == 'source':
        message['target']['src_path'] = '/source/other.rs'
    elif mutation == 'alias':
        other = alias.with_name('build-script-build')
        alias.rename(other)
        message['filenames'] = [str(other)]
    elif mutation == 'hash':
        other = alias.parent.with_name('dependency-wrong-owner')
        alias.parent.rename(other)
        message['filenames'] = [str(other / alias.name)]
    elif mutation == 'bytes':
        compiled.write_bytes(b'substituted executable')
    elif mutation == 'output':
        depfile.write_text('/unrelated/build_script_main: /source/builder/main.rs\n')
    else:
        compiled.unlink()
        compiled.symlink_to(alias)
    with pytest.raises(RuntimeError):
        custody.dep_files(message)
    if mutation in {'target', 'source', 'alias', 'hash'}:
        with pytest.raises(RuntimeError):
            custody.dep_info_names(message)


@pytest.fixture(autouse=True)
def no_children(monkeypatch):
    def forbidden(*args, **kwargs):
        raise AssertionError('Pure source custody attempted a compiler or native child')
    monkeypatch.setattr(subprocess, 'run', forbidden)
    monkeypatch.setattr(subprocess, 'Popen', forbidden)


def fixture(tmp_path, kind='local', dependency_name='pqcrypto-internals'):
    root = tmp_path / 'worktree'; root.mkdir()
    owner = root / 'crates/iroha_js_host'; owner.mkdir(parents=True)
    manifest = owner / 'Cargo.toml'; manifest.write_text('[package]\nname="iroha_js_host"\n')
    outside = tmp_path / 'external'; outside.mkdir()
    dependency_manifest = outside / 'Cargo.toml'; dependency_manifest.write_text('[package]\nname="inert-dependency"\n')
    source = None if kind == 'local' else ('registry+https://github.com/rust-lang/crates.io-index'
                                          if kind == 'registry' else 'git+https://github.com/zcash/orchard.git?rev=9d07047d32c4787e1b7964b4cf4fa0286c93824c#9d07047d32c4787e1b7964b4cf4fa0286c93824c')
    if kind == 'local':
        dependency = root / 'crates/inert-dependency'; dependency.mkdir()
        dependency_manifest = dependency / 'Cargo.toml'; dependency_manifest.write_text('[package]\nname="inert-dependency"\n')
        prefix = 'crates/inert-dependency/'
    else:
        prefix = ('registry:' if kind == 'registry' else 'git:') + str(outside) + '/'
    metadata = {'workspace_root': str(root), 'workspace_members': ['native'],
                'packages': [{'id': 'native', 'name': 'iroha_js_host', 'source': None,
                              'manifest_path': str(manifest)},
                             {'id': 'dependency', 'name': dependency_name, 'source': source,
                              'manifest_path': str(dependency_manifest)}],
                'resolve': {'nodes': [{'id': 'native', 'deps': [{'pkg': 'dependency'}]},
                                      {'id': 'dependency', 'deps': []}]}}
    originals = {'crates/iroha_js_host/Cargo.toml': hashlib.sha256(manifest.read_bytes()).hexdigest(),
                 prefix + 'Cargo.toml': hashlib.sha256(dependency_manifest.read_bytes()).hexdigest(),
                 'crates/iroha_js_host/src/lib.rs': 'a' * 64,
                 'crates/iroha_js_host/README.md': 'b' * 64,
                 'crates/iroha_js_host/src/native_tests.rs': 'c' * 64}
    receipts = [{'dep_info': [{'matched_originals': [{'path': 'crates/iroha_js_host/src/lib.rs', 'sha256': 'a' * 64}]}]}]
    return root, metadata, originals, receipts, prefix


NATIVE_INPUTS = ('pqclean/sign.c', 'pqclean/sign.cc', 'pqclean/sign.cpp', 'pqclean/sign.cxx',
                 'include/native.h', 'include/native.hpp', 'src/feat.S', 'src/feat.s', 'src/feat.asm',
                 'include/native.inc', 'include/native.inl', 'metal/kernel.metal', 'cuda/kernel.cu',
                 'cuda/kernel.cuh', 'src/metal.m', 'src/metal.mm', 'build/generate.pl',
                 'build/common.pm', 'build/generate.py', 'build/native.sh', 'build/native.cmake',
                 'build/native.mk', 'build/native.in', 'build/CMakeLists.txt', 'build/Makefile',
                 'build/configure', 'build/exports.def', 'build/exports.map', 'build/link.ld',
                 'pregenerated/kernel.ptx', 'pregenerated/libnative.a', 'pregenerated/native.o')


@pytest.mark.parametrize('kind', ('local', 'registry', 'git'))
@pytest.mark.parametrize('name', NATIVE_INPUTS)
def test_native_and_build_inputs_outside_rust_dep_info_refuse_changed_originals(tmp_path, kind, name):
    root, metadata, originals, receipts, prefix = fixture(tmp_path, kind)
    key = prefix + name; originals[key] = 'd' * 64
    current = dict(originals); current[key] = 'e' * 64
    expected = 'Unreviewed external source identity' if kind == 'git' else 'source custody differs'
    with pytest.raises(RuntimeError, match=expected):
        custody.consumed_source_projection(metadata, root, originals, current, receipts, 'iroha_js_host')


def test_registry_release_source_is_the_only_admitted_external_namespace():
    assert custody.external_source_prefix(custody.REGISTRY_SOURCE) == 'registry:'
    for source in ('git+https://github.com/zcash/orchard.git#8190e4d9b7e9c0140964e88b71f95276d2b50470',
                   'registry+https://unreviewed.example/index', None):
        with pytest.raises(RuntimeError, match='Unreviewed external source identity'):
            custody.external_source_prefix(source)


@pytest.mark.parametrize('change', ('add', 'remove'))
def test_native_source_membership_changes_cannot_be_resealed(tmp_path, change):
    root, metadata, originals, receipts, prefix = fixture(tmp_path, 'registry')
    key = prefix + 'pqclean/additional.c'; current = dict(originals)
    if change == 'add': current[key] = 'd' * 64
    else: originals[key] = 'd' * 64
    with pytest.raises(RuntimeError, match='source custody differs'):
        custody.consumed_source_projection(metadata, root, originals, current, receipts, 'iroha_js_host')


def test_unchanged_native_inputs_are_in_the_consumed_projection_with_docs_and_cfgtest_diagnostic(tmp_path):
    root, metadata, originals, receipts, prefix = fixture(tmp_path, 'registry')
    key = prefix + 'pqclean/sign.c'; originals[key] = 'd' * 64
    current = dict(originals)
    current['crates/iroha_js_host/README.md'] = 'e' * 64
    current['crates/iroha_js_host/src/native_tests.rs'] = 'f' * 64
    selected = custody.consumed_source_projection(metadata, root, originals, current, receipts, 'iroha_js_host')
    assert selected[key] == 'd' * 64
    assert 'crates/iroha_js_host/README.md' not in selected
    assert 'crates/iroha_js_host/src/native_tests.rs' not in selected
    assert originals['crates/iroha_js_host/README.md'] == 'b' * 64


def test_native_file_outside_selected_metadata_graph_is_diagnostic_only(tmp_path):
    root, metadata, originals, receipts, prefix = fixture(tmp_path)
    key = 'crates/unselected/native.c'; originals[key] = 'd' * 64
    current = dict(originals); current[key] = 'e' * 64
    selected = custody.consumed_source_projection(metadata, root, originals, current, receipts, 'iroha_js_host')
    assert key not in selected


def test_root_package_cannot_claim_external_native_file_outside_selected_graph(tmp_path):
    root, metadata, originals, receipts, prefix = fixture(tmp_path)
    manifest = root / 'Cargo.toml'; manifest.write_text('[package]\nname="iroha_js_host"\n')
    metadata['packages'][0]['manifest_path'] = str(manifest)
    originals['Cargo.toml'] = hashlib.sha256(manifest.read_bytes()).hexdigest()
    key = 'registry:/unselected/native.c'; originals[key] = 'd' * 64
    current = dict(originals); current[key] = 'e' * 64
    selected = custody.consumed_source_projection(metadata, root, originals, current, receipts, 'iroha_js_host')
    assert key not in selected


@pytest.mark.parametrize('change', ('changed', 'removed', 'outside-owner'))
def test_actual_custom_build_target_source_is_explicit_and_owned(tmp_path, change):
    root, metadata, originals, receipts, prefix = fixture(tmp_path)
    path = root / 'crates/iroha_js_host/native_build_recipe.rs'; path.write_text('// inert build recipe\n')
    metadata['packages'][0]['targets'] = [{'kind': ['custom-build'], 'src_path': str(path)}]
    key = str(path.relative_to(root)); originals[key] = hashlib.sha256(path.read_bytes()).hexdigest()
    current = dict(originals)
    if change == 'changed': current[key] = 'd' * 64
    elif change == 'removed': del current[key]
    else:
        outside = tmp_path / 'outside-build.rs'; outside.write_text('// inert outside recipe\n')
        metadata['packages'][0]['targets'][0]['src_path'] = str(outside)
    with pytest.raises(RuntimeError):
        custody.consumed_source_projection(metadata, root, originals, current, receipts, 'iroha_js_host')


@pytest.mark.parametrize('name,path', (('ivm', 'spec/syscalls.toml'),
                                     ('kotodama_lang', 'grammar/v1.lex'),
                                     ('kotodama_lang', 'src/i18n/translations/messages.v1.tsv'),
                                     ('oid-registry', 'assets/oid_db.txt')))
def test_current_build_script_data_reads_outside_rust_include_cannot_drift(tmp_path, name, path):
    root, metadata, originals, receipts, prefix = fixture(tmp_path, 'registry', name)
    key = prefix + path; originals[key] = 'd' * 64
    current = dict(originals); current[key] = 'e' * 64
    with pytest.raises(RuntimeError, match='source custody differs'):
        custody.consumed_source_projection(metadata, root, originals, current, receipts, 'iroha_js_host')


@pytest.mark.parametrize('state', ('present', 'modified', 'missing', 'symlink'))
@pytest.mark.parametrize('key', (
    'scripts/contract_tooling/artifact-lock.json',
    'crates/build-support/macos_debug_link.rs',
))
def test_external_source_is_captured_before_compile_and_bound_after(tmp_path, state, key):
    root, metadata, _, _, _ = fixture(tmp_path)
    metadata['target_directory'] = str(root / 'target')
    (root / 'Cargo.lock').write_text('version = 4\n')
    outside = (
        'norito.md', 'scripts/norito_schema_capture/derive_probe.rs',
        'codec/rans/tables/rans_seed0.toml', 'artifacts/poseidon/constants.ron',
        'fixtures/sm/sm2_fixture.json',
        'tests/interop/soranet/interop/rust/snnet-interop-nk2-v1.json',
        'tests/interop/soranet/interop/rust/snnet-interop-nk3-v1.json',
        'scripts/contract_tooling/artifact-lock.json',
        'crates/build-support/macos_debug_link.rs',
    )
    for relative in outside:
        path = root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('{}\n')
    lock = root / key
    digest = lambda path: hashlib.sha256(Path(path).read_bytes()).hexdigest()
    if state in ('missing', 'symlink'):
        lock.unlink()
        if state == 'symlink':
            lock.symlink_to(root / 'fixtures/sm/sm2_fixture.json')
        with pytest.raises(RuntimeError, match='outside-package input custody'):
            custody.capture(metadata, root, digest, 'iroha_js_host')
        return
    before = custody.capture(metadata, root, digest, 'iroha_js_host')
    assert before[key] == digest(lock)
    receipts = [{'dep_info': [{'matched_originals': [{'path': key, 'sha256': before[key]}]}]}]
    if state == 'modified':
        lock.write_text('{"changed":true}\n')
        current = custody.capture(metadata, root, digest, 'iroha_js_host')
        with pytest.raises(RuntimeError, match='source custody differs'):
            custody.consumed_source_projection(metadata, root, before, current, receipts, 'iroha_js_host')
    else:
        selected = custody.consumed_source_projection(metadata, root, before, before, receipts, 'iroha_js_host')
        assert selected[key] == before[key]


@pytest.mark.parametrize('change,reason', [
    ('missing', 'original regular file'),
    ('leaf-alias', 'original regular file'),
    ('parent-alias', 'alias or non-directory'),
    ('changed', 'source/generated projection differs'),
])
def test_retained_dep_info_still_requires_the_generated_cargo_input(tmp_path, change, reason):
    """A retained receipt and a backup cannot replace the compiler's OUT_DIR input."""
    root = tmp_path / 'checkout'
    target = root / 'target/qualification/cargo'
    generated = target / 'debug/build/kotodama_lang-fixture/out/kotodama_v1_lexical.rs'
    generated.parent.mkdir(parents=True)
    generated.write_bytes(b'// generated A')
    retained = root / 'target/qualification/artifact/dep-info'
    retained.mkdir(parents=True)
    library = target / 'debug/libfixture.rlib'
    library.write_bytes(b'inert compiler output')
    rule = target / 'debug/fixture.d'
    rule.write_text(f'{library.name}: {generated.relative_to(root).as_posix()}\n')
    message = {'reason': 'compiler-artifact', 'package_id': 'fixture',
               'target': {'name': 'fixture', 'kind': ['rlib']}, 'filenames': [str(library)]}

    def digest(path):
        return hashlib.sha256(path.read_bytes()).hexdigest()

    receipt = custody.reconcile(message, root, {}, retained, digest, target)
    dep, = receipt['dep_info']
    assert dep['matched_originals'] == []
    assert dep['actual_generated_outputs'] == [{
        'path': str(generated), 'sha256': digest(generated),
        'custody': 'actual generated output; no source-before claim',
    }]
    args = ([message], [receipt], root, {}, target, retained, digest)
    custody.verify_dep_info(*args)

    backup = tmp_path / 'backup'
    if change == 'parent-alias':
        generated.parent.rename(backup)
        generated.parent.symlink_to(backup, target_is_directory=True)
    else:
        generated.rename(backup)
        if change == 'leaf-alias':
            generated.symlink_to(backup)
        elif change == 'changed':
            generated.write_bytes(b'// generated B')
    with pytest.raises(RuntimeError, match=reason):
        custody.verify_dep_info(*args)
