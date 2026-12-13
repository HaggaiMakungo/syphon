"""Generate third-party Rust crate notices via cargo-about with real crate license texts."""
import argparse
import hashlib
import json
import subprocess
import tempfile
from pathlib import Path

TARGET_TRIPLE = 'x86_64-pc-windows-msvc'
FORBIDDEN_PLACEHOLDERS = ('<year>', '<owner>', '<copyright holders>')

LICENSE_CANDIDATES = {
    'MIT': ('license-mit', 'LICENSE-MIT', 'LICENSE.MIT', 'LICENSE-MIT.txt', 'LICENSE', 'LICENSE.txt', 'LICENSE.md'),
    'Apache-2.0': ('license-apache-2.0', 'LICENSE-APACHE', 'LICENSE.APACHE', 'LICENSE', 'LICENSE.txt', 'LICENSE.md'),
    'BSD-3-Clause': ('LICENSE-BSD', 'LICENSE.BSD', 'LICENSE', 'LICENSE.txt', 'LICENSE.md'),
    'ISC': ('LICENSE-ISC', 'LICENSE', 'LICENSE.txt', 'LICENSE.md'),
}


def has_forbidden_placeholder(text):
    lowered = text.lower()
    return [token for token in FORBIDDEN_PLACEHOLDERS if token in lowered]


def read_text_strict(path):
    text = Path(path).read_text(encoding='utf-8-sig', errors='replace').strip()
    if not text:
        raise ValueError(f'Empty license file: {path}')
    hits = has_forbidden_placeholder(text)
    if hits:
        raise ValueError(f'License file {path} contains placeholder(s) {hits}')
    return text


def crate_folder_license(crate_dir, license_id):
    candidates = LICENSE_CANDIDATES.get(license_id, ()) + (
        'LICENSE', 'LICENSE.txt', 'LICENSE.md', 'COPYING', 'COPYING.txt',
    )
    entries = {p.name.lower(): p for p in crate_dir.iterdir() if p.is_file()}
    for name in candidates:
        found = entries.get(name.lower())
        if found is not None:
            return read_text_strict(found)
    return None


def resolve_fallback_entries(crate, license_id, repo_root):
    name = crate['name']
    crate_dir = Path(crate['manifest_path']).parent
    licenses_dir = repo_root / 'packaging' / 'licenses'

    if name in ('syphon', 'syphon-coordinator', 'syphon-engine', 'syphon-host', 'syphon-setup'):
        return [('MIT License', 'MIT', read_text_strict(repo_root / 'LICENSE'))]
    if name == 'alloc-stdlib':
        return [('BSD 3-Clause License', 'BSD-3-Clause', read_text_strict(licenses_dir / 'alloc-stdlib-0.3.0-LICENSE.txt'))]
    if name in ('webview2-com', 'webview2-com-macros', 'webview2-com-sys'):
        return [('MIT License', 'MIT', read_text_strict(licenses_dir / 'webview2-rs-LICENSE.txt'))]
    if name == 'aws-lc-sys':
        return [(
            'AWS-LC Combined License (Apache-2.0, ISC, BSD-3-Clause, MIT)',
            'Apache-2.0 AND ISC AND BSD-3-Clause AND MIT',
            read_text_strict(crate_dir / 'LICENSE'),
        )]
    if name == 'aws-lc-rs':
        return [('ISC / Apache 2.0 License', 'ISC AND Apache-2.0', read_text_strict(crate_dir / 'LICENSE'))]
    if name == 'brotli-decompressor':
        return [('BSD 3-Clause License', 'BSD-3-Clause', read_text_strict(crate_dir / 'LICENSE'))]
    if name == 'cargo_toml':
        return [('Apache License 2.0', 'Apache-2.0', read_text_strict(crate_dir / 'LICENSE'))]
    if name == 'chrono':
        return [('MIT / Apache 2.0 License', 'MIT OR Apache-2.0', read_text_strict(crate_dir / 'LICENSE.txt'))]
    if name == 'dpi' and license_id == 'MIT':
        return [('MIT License (libm)', 'MIT', read_text_strict(crate_dir / 'LICENSE-LIBM-MIT'))]
    if name == 'dunce':
        return [('CC0 1.0 Universal', 'CC0-1.0', read_text_strict(crate_dir / 'LICENSE'))]
    if name == 'sync_wrapper':
        return [('Apache License 2.0', 'Apache-2.0', read_text_strict(crate_dir / 'LICENSE'))]

    text = crate_folder_license(crate_dir, license_id)
    if text is None:
        raise ValueError(
            f'Crate {name} {crate["version"]} ({license_id}) has no license text file in {crate_dir}'
        )
    return [(license_id, license_id, text)]


def format_crate_line(crate):
    name = crate['name']
    version = crate['version']
    crates_io = f'https://crates.io/crates/{name}/{version}'
    repo = crate.get('repository')
    if repo:
        return f'- {name} {version} ({crates_io}) - {repo}'
    return f'- {name} {version} ({crates_io})'


def render_notices(data, repo_root):
    grouped = {}
    for block in data['licenses']:
        if block.get('source_path'):
            text = block['text'].strip()
            hits = has_forbidden_placeholder(text)
            if hits:
                raise ValueError(f'License {block["source_path"]} contains placeholder(s) {hits}')
            key = (block['id'], block['name'], hashlib.sha256(text.encode('utf-8')).hexdigest())
            entry = grouped.setdefault(key, {
                'name': block['name'],
                'id': block['id'],
                'text': text,
                'crates': {},
            })
            for usage in block['used_by']:
                krate = usage['crate']
                entry['crates'][(krate['name'], krate['version'])] = krate
            continue

        for usage in block['used_by']:
            krate = usage['crate']
            for lic_name, lic_id, text in resolve_fallback_entries(krate, block['id'], repo_root):
                key = (lic_id, lic_name, hashlib.sha256(text.encode('utf-8')).hexdigest())
                entry = grouped.setdefault(key, {
                    'name': lic_name,
                    'id': lic_id,
                    'text': text,
                    'crates': {},
                })
                entry['crates'][(krate['name'], krate['version'])] = krate

    lines = [
        'Third-Party Rust Crate Notices',
        '',
        'Overview:',
    ]
    for item in data['overview']:
        lines.append(f'- {item["name"]} ({item["id"]}): {item["count"]}')
    lines.append('')

    ordered_blocks = sorted(
        grouped.values(),
        key=lambda item: (item['id'], item['name'], sorted(item['crates'])[0]),
    )
    for block in ordered_blocks:
        lines.append('=' * 80)
        lines.append(f'License: {block["name"]} ({block["id"]})')
        lines.append('Used by:')
        for _, krate in sorted(block['crates'].items()):
            lines.append(format_crate_line(krate))
        lines.append('')
        lines.append(block['text'])
        lines.append('')

    rendered = '\n'.join(lines).rstrip() + '\n'
    hits = has_forbidden_placeholder(rendered)
    if hits:
        raise ValueError(f'Rendered notices contain forbidden placeholder(s): {hits}')
    return rendered


def run_cargo_about(cargo_about_exe, config_path, manifest_path):
    with tempfile.NamedTemporaryFile(prefix='cargo-about-', suffix='.json', delete=False) as tmp:
        tmp_path = Path(tmp.name)
    try:
        cmd = [
            str(cargo_about_exe),
            'generate',
            '-c', str(config_path),
            '--frozen',
            '--fail',
            '--target', TARGET_TRIPLE,
            '-m', str(manifest_path),
            '--format', 'json',
            '-o', str(tmp_path),
        ]
        result = subprocess.run(cmd)
        if result.returncode != 0:
            raise SystemExit(result.returncode)
        return json.loads(tmp_path.read_text(encoding='utf-8'))
    finally:
        tmp_path.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cargo-about', required=True, type=Path, help='Path to cargo-about executable')
    parser.add_argument('--config', required=True, type=Path, help='Path to about.toml')
    parser.add_argument('--manifest', required=True, type=Path, help='Path to Cargo.toml')
    parser.add_argument('--output', required=True, type=Path, help='Output notice file path')
    parser.add_argument('--repo-root', type=Path, default=Path(__file__).resolve().parents[1], help='Repository root')
    args = parser.parse_args()

    data = run_cargo_about(args.cargo_about, args.config, args.manifest)
    rendered = render_notices(data, args.repo_root.resolve())
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(rendered, encoding='utf-8', newline='\n')


if __name__ == '__main__':
    try:
        main()
    except ValueError as error:
        raise SystemExit(str(error))
