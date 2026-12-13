"""Download and verify hash-locked build inputs over HTTPS."""
import argparse
import http.client
import json
import os
import shutil
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from dependencies import plain_path, verify_file

MAX_TRIES_PER_URL = 3
CHUNK_SIZE = 65536
TIMEOUT_SECONDS = 60

URL_FALLBACKS = {
    'zlib-1.3.2.tar.xz': [
        'https://github.com/madler/zlib/releases/download/v1.3.2/zlib-1.3.2.tar.xz',
    ],
    'lame-3.100.tar.gz': [
        'https://downloads.sourceforge.net/project/lame/lame/3.100/lame-3.100.tar.gz',
        'https://deb.debian.org/debian/pool/main/l/lame/lame_3.100.orig.tar.gz',
    ],
}

LOCAL_FALLBACKS = {
    'w64devkit-release.json': Path(__file__).resolve().with_name('ffmpeg-inputs') / 'w64devkit-release.json',
}


class HttpsOnlyRedirectHandler(urllib.request.HTTPRedirectHandler):
    """Reject any HTTP redirect that leaves HTTPS."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        resolved = urllib.parse.urljoin(req.full_url, newurl)
        ensure_https(resolved)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def ensure_https(url):
    if not isinstance(url, str) or urllib.parse.urlsplit(url).scheme.lower() != 'https':
        raise ValueError(f'Refused non-HTTPS address: {url}')


def default_opener():
    return urllib.request.build_opener(HttpsOnlyRedirectHandler())


def load_entries(lock_path, only=None):
    data = json.loads(Path(lock_path).read_text(encoding='utf-8-sig'))
    raw_files = data.get('files')
    entries = []
    if isinstance(raw_files, dict):
        for name, item in raw_files.items():
            entries.append({**item, 'file': name})
    elif isinstance(raw_files, list):
        for item in raw_files:
            entries.append(dict(item))
    else:
        raise ValueError(f'Unsupported lock file format: {lock_path}')

    if only:
        wanted = set(only)
        found = {e['file'] for e in entries}
        missing = sorted(wanted - found)
        if missing:
            raise ValueError(f'Requested file(s) not in lock {lock_path}: {", ".join(missing)}')
        entries = [e for e in entries if e['file'] in wanted]
    return entries


def entry_url(item):
    url = item.get('url') or item.get('source')
    if not isinstance(url, str) or not url:
        raise ValueError(f'Missing download URL for {item.get("file", "<unknown>")}')
    ensure_https(url)
    return url


def download_once(url, destination, opener, timeout=TIMEOUT_SECONDS):
    ensure_https(url)
    request = urllib.request.Request(url, headers={'User-Agent': 'Syphon-Build/1.0'})
    with opener.open(request, timeout=timeout) as response, Path(destination).open('wb') as out:
        while True:
            chunk = response.read(CHUNK_SIZE)
            if not chunk:
                break
            out.write(chunk)


def fetch_entry(item, output_dir, opener=None, url_fallbacks=None, local_fallbacks=None, sleep_fn=time.sleep):
    name = item['file']
    if Path(name).name != name or name in ('', '.', '..'):
        raise ValueError(f'Invalid output filename: {name}')
    primary_url = entry_url(item)
    output_dir = plain_path(output_dir)
    output_dir.mkdir(parents=True, exist_ok=True)
    target = plain_path(output_dir / name)

    if target.exists():
        try:
            verify_file(target, item)
            return target
        except ValueError:
            target.unlink()

    opener = opener or default_opener()
    urls = [primary_url] + list((url_fallbacks if url_fallbacks is not None else URL_FALLBACKS).get(name, []))
    for u in urls:
        ensure_https(u)

    last_error = None
    for url in urls:
        for attempt in range(1, MAX_TRIES_PER_URL + 1):
            fd, tmp_name = tempfile.mkstemp(prefix=f'.fetch-{name}-', dir=output_dir)
            os.close(fd)
            tmp_path = Path(tmp_name)
            try:
                download_once(url, tmp_path, opener)
                verify_file(tmp_path, item)
                os.replace(tmp_path, target)
                return target
            except (ValueError, OSError, urllib.error.URLError, http.client.HTTPException) as error:
                last_error = error
                if tmp_path.exists():
                    tmp_path.unlink()
                if attempt < MAX_TRIES_PER_URL:
                    sleep_fn(0.5 * attempt)

    local_map = local_fallbacks if local_fallbacks is not None else LOCAL_FALLBACKS
    local_source = local_map.get(name)
    if local_source is not None:
        local_source = plain_path(local_source)
        if local_source.is_file():
            fd, tmp_name = tempfile.mkstemp(prefix=f'.fetch-{name}-', dir=output_dir)
            os.close(fd)
            tmp_path = Path(tmp_name)
            try:
                shutil.copyfile(local_source, tmp_path)
                verify_file(tmp_path, item)
                os.replace(tmp_path, target)
                return target
            except (ValueError, OSError) as error:
                last_error = error
                if tmp_path.exists():
                    tmp_path.unlink()

    raise ValueError(f'Failed to fetch and verify {name}: {last_error}')


def fetch_lock(lock_path, output_dir, only=None, opener=None, url_fallbacks=None, local_fallbacks=None, sleep_fn=time.sleep):
    lock_path = plain_path(lock_path)
    entries = load_entries(lock_path, only=only)
    results = []
    for item in entries:
        results.append(fetch_entry(
            item,
            output_dir,
            opener=opener,
            url_fallbacks=url_fallbacks,
            local_fallbacks=local_fallbacks,
            sleep_fn=sleep_fn,
        ))
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('pos_lock', nargs='?', type=Path, help='Path to lock JSON file')
    parser.add_argument('pos_output', nargs='?', type=Path, help='Output directory')
    parser.add_argument('--lock', type=Path, dest='opt_lock', help='Path to lock JSON file')
    parser.add_argument('--output', type=Path, dest='opt_output', help='Output directory')
    parser.add_argument('--only', action='append', default=[], help='Fetch only the named file(s) from the lock')
    args = parser.parse_args()
    lock_path = args.opt_lock or args.pos_lock
    output_dir = args.opt_output or args.pos_output
    if not lock_path or not output_dir:
        parser.error('Provide lock file and output directory (positional or via --lock / --output).')
    fetched = fetch_lock(lock_path, output_dir, only=args.only or None)
    print(f'Verified {len(fetched)} input(s) in {output_dir}')


if __name__ == '__main__':
    try:
        main()
    except (ValueError, OSError) as error:
        raise SystemExit(str(error))
