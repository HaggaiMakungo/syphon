import hashlib
import http.client
import io
import json
import sys
import tempfile
import unittest
import urllib.error
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'packaging'))
import fetch_inputs


class FakeResponse:
    def __init__(self, data):
        self._buf = io.BytesIO(data)

    def read(self, n=-1):
        return self._buf.read(n)

    def __enter__(self):
        return self

    def __exit__(self, *args):
        return False


class FakeOpener:
    def __init__(self, handlers):
        self.handlers = handlers
        self.calls = []

    def open(self, request, timeout=60):
        url = request.full_url
        self.calls.append(url)
        handler = self.handlers.get(url)
        if handler is None:
            raise urllib.error.URLError(f'unexpected URL {url}')
        result = handler()
        if isinstance(result, Exception):
            raise result
        return FakeResponse(result)


def lock_item(name, payload, url):
    return {
        'file': name,
        'bytes': len(payload),
        'sha256': hashlib.sha256(payload).hexdigest(),
        'url': url,
    }


class FetchInputsTests(unittest.TestCase):
    def test_good_file_downloaded_and_verified(self):
        data = b'good-payload'
        item = lock_item('good.bin', data, 'https://example.test/good.bin')
        opener = FakeOpener({'https://example.test/good.bin': lambda: data})
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            path = fetch_inputs.fetch_entry(item, out, opener=opener, url_fallbacks={}, local_fallbacks={}, sleep_fn=lambda _: None)
            self.assertEqual(path.read_bytes(), data)
            self.assertEqual(list(out.iterdir()), [path])
            self.assertEqual(opener.calls, ['https://example.test/good.bin'])

    def test_wrong_checksum_deleted_and_fails(self):
        good = b'expected-bytes'
        bad = b'tampered-bytes'
        self.assertEqual(len(good), len(bad))
        item = lock_item('bad-hash.bin', good, 'https://example.test/bad-hash.bin')
        opener = FakeOpener({'https://example.test/bad-hash.bin': lambda: bad})
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            with self.assertRaises(ValueError):
                fetch_inputs.fetch_entry(item, out, opener=opener, url_fallbacks={}, local_fallbacks={}, sleep_fn=lambda _: None)
            self.assertEqual(list(out.iterdir()), [])
            self.assertEqual(len(opener.calls), fetch_inputs.MAX_TRIES_PER_URL)

    def test_wrong_size_deleted_and_fails(self):
        good = b'expected-size'
        item = lock_item('bad-size.bin', good, 'https://example.test/bad-size.bin')
        opener = FakeOpener({'https://example.test/bad-size.bin': lambda: b'short'})
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            with self.assertRaises(ValueError):
                fetch_inputs.fetch_entry(item, out, opener=opener, url_fallbacks={}, local_fallbacks={}, sleep_fn=lambda _: None)
            self.assertEqual(list(out.iterdir()), [])
            self.assertEqual(len(opener.calls), fetch_inputs.MAX_TRIES_PER_URL)

    def test_second_address_used_when_first_fails(self):
        data = b'zlib-archive-bytes'
        primary = 'https://primary.test/zlib.tar.xz'
        secondary = 'https://mirror.test/zlib.tar.xz'
        item = lock_item('zlib-1.3.2.tar.xz', data, primary)
        opener = FakeOpener({
            primary: lambda: urllib.error.HTTPError(primary, 404, 'Not Found', {}, None),
            secondary: lambda: data,
        })
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            path = fetch_inputs.fetch_entry(
                item,
                out,
                opener=opener,
                url_fallbacks={'zlib-1.3.2.tar.xz': [secondary]},
                local_fallbacks={},
                sleep_fn=lambda _: None,
            )
            self.assertEqual(path.read_bytes(), data)
            self.assertEqual(opener.calls, [primary] * 3 + [secondary])

    def test_non_https_address_and_redirect_refused(self):
        item = lock_item('plain.bin', b'abc', 'http://example.test/plain.bin')
        with tempfile.TemporaryDirectory() as folder:
            with self.assertRaises(ValueError):
                fetch_inputs.fetch_entry(item, Path(folder), url_fallbacks={}, local_fallbacks={}, sleep_fn=lambda _: None)

        handler = fetch_inputs.HttpsOnlyRedirectHandler()
        req = urllib.request.Request('https://example.test/start')
        with self.assertRaises(ValueError):
            handler.redirect_request(req, None, 302, 'Found', {}, 'http://example.test/downgraded')

    def test_good_existing_file_kept_without_download(self):
        data = b'already-present'
        item = lock_item('cached.bin', data, 'https://example.test/cached.bin')
        opener = FakeOpener({})
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            existing = out / 'cached.bin'
            existing.write_bytes(data)
            path = fetch_inputs.fetch_entry(item, out, opener=opener, url_fallbacks={}, local_fallbacks={}, sleep_fn=lambda _: None)
            self.assertEqual(path, existing)
            self.assertEqual(opener.calls, [])

    def test_dict_lock_supports_only_filter_for_node(self):
        node_data = b'fake-node-exe'
        other_data = b'other-tool'
        lock = {
            'schema': 1,
            'files': {
                'node.exe': {
                    'bytes': len(node_data),
                    'sha256': hashlib.sha256(node_data).hexdigest(),
                    'source': 'https://nodejs.org/dist/v24.22.3/win-x64/node.exe',
                },
                'ffmpeg.exe': {
                    'bytes': len(other_data),
                    'sha256': hashlib.sha256(other_data).hexdigest(),
                    'source': 'https://example.test/ffmpeg.exe',
                },
            },
        }
        opener = FakeOpener({'https://nodejs.org/dist/v24.22.3/win-x64/node.exe': lambda: node_data})
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            lock_path = root / 'deps.json'
            lock_path.write_text(json.dumps(lock), encoding='utf-8')
            out = root / 'out'
            paths = fetch_inputs.fetch_lock(lock_path, out, only=['node.exe'], opener=opener, url_fallbacks={}, local_fallbacks={}, sleep_fn=lambda _: None)
            self.assertEqual(paths, [out / 'node.exe'])
            self.assertEqual((out / 'node.exe').read_bytes(), node_data)
            self.assertEqual(opener.calls, ['https://nodejs.org/dist/v24.22.3/win-x64/node.exe'])

    def test_http_exception_retried_and_succeeds(self):
        data = b'resumed-after-cut-off'
        item = lock_item('tool.bin', data, 'https://example.test/tool.bin')
        attempts = [0]

        def handler():
            attempts[0] += 1
            if attempts[0] < 3:
                return http.client.IncompleteRead(b'partial')
            return data

        opener = FakeOpener({'https://example.test/tool.bin': handler})
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            path = fetch_inputs.fetch_entry(item, out, opener=opener, url_fallbacks={}, local_fallbacks={}, sleep_fn=lambda _: None)
            self.assertEqual(path.read_bytes(), data)
            self.assertEqual(list(out.iterdir()), [path])
            self.assertEqual(len(opener.calls), 3)


if __name__ == '__main__':
    unittest.main()
