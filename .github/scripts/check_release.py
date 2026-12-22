"""Fail when what users install changed without a new version.

Runs on a pull request's merge commit and again on main before publishing.
It only reads Git and the manifests. It never tags or publishes.
"""

import os
from pathlib import Path
import subprocess
import tomllib

# What `cargo install nanoodle` compiles.
SHIPPED = ['src', 'vendor', 'build.rs', 'conformance/nodes.json']
# Parts of Cargo.toml that only describe the crate or serve its tests.
DESCRIPTIVE = {'description', 'documentation', 'homepage', 'repository', 'keywords', 'categories', 'license', 'authors',
               'exclude', 'include', 'readme'}


def git(*args):
    return subprocess.check_output(['git', *args], text=True)


def runtime(manifest):
    kept = {key: value for key, value in manifest.items() if key != 'dev-dependencies'}
    kept['package'] = {key: value for key, value in manifest['package'].items() if key not in DESCRIPTIVE}
    return kept


def parts(version):
    numbers = version.split('.')
    if len(numbers) != 3 or not all(number.isdecimal() for number in numbers):
        raise SystemExit(f'Expected a version like 1.2.3, got {version}')
    return tuple(map(int, numbers))


def main():
    base = os.environ['BASE_SHA']
    manifest = tomllib.loads(Path('Cargo.toml').read_text())
    before = tomllib.loads(git('show', f'{base}:Cargo.toml'))
    package = manifest['package']
    version, previous = package['version'], before['package']['version']
    if package['name'] != 'nanoodle':
        raise SystemExit('Unexpected crates.io package name')
    if version == previous:
        changed = [path for path in git('diff', '--name-only', '--no-renames', base, 'HEAD', '--', *SHIPPED).splitlines()
                   if not path.lower().endswith('.md')]
        if changed or runtime(manifest) != runtime(before):
            raise SystemExit(f'nanoodle {version} has shipped changes without a new version: '
                             f'{", ".join(changed[:5]) or "Cargo.toml"}. Raise the version in Cargo.toml and Cargo.lock.')
        print(f'No shipped changes since {base}')
        return
    if parts(version) <= parts(previous):
        raise SystemExit(f'The version must increase: {previous} → {version}')
    if f'\n## {version}' not in Path('CHANGELOG.md').read_text():
        raise SystemExit(f'Describe {version} in CHANGELOG.md')
    print(f'Release nanoodle {version}')
    if output := os.environ.get('GITHUB_OUTPUT'):
        with open(output, 'a') as file:
            print(f'version={version}', file=file)


if __name__ == '__main__':
    main()
