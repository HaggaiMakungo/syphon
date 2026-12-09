"""Check the real extractor cookie jar, not a mocked argument list."""
import http.cookiejar
from pathlib import Path
import sys
import urllib.request

sys.path.insert(0, str(Path(sys.argv[1]).resolve()))
from yt_dlp.cookies import YoutubeDLCookieJar

jar = YoutubeDLCookieJar()
jar.set_cookie(http.cookiejar.Cookie(0, 'session', 'fixture', None, False, 'source.test', False, False,
    '/private', True, True, None, True, None, None, {}))
def cookie(url):
    request = urllib.request.Request(url)
    jar.add_cookie_header(request)
    return request.get_header('Cookie')
assert cookie('https://source.test/private/video') == 'session=fixture'
assert cookie('https://child.source.test/private/video') is None, 'Host-only cookie leaked to a subdomain'
assert cookie('https://other.test/private/video') is None
assert cookie('https://source.test/public') is None
assert cookie('http://source.test/private/video') is None
from yt_dlp.networking._requests import RequestsSession
import requests
session = RequestsSession()
session.cookies = jar
assert session.prepare_request(requests.Request('GET', 'https://source.test/private/video')).headers.get('Cookie') == 'session=fixture'
assert session.prepare_request(requests.Request('GET', 'https://child.source.test/private/video')).headers.get('Cookie') is None, 'requests transport lost the host-only policy'
assert session.prepare_request(requests.Request('GET', 'https://source.test/public')).headers.get('Cookie') is None
assert session.prepare_request(requests.Request('GET', 'http://source.test/private/video')).headers.get('Cookie') is None
redirect = session.prepare_request(requests.Request('GET', 'https://source.test/private/video')).copy()
redirect.url = 'https://child.source.test/private/video'
redirect.headers.pop('Cookie', None)
redirect.prepare_cookies(redirect._cookies)
assert redirect.headers.get('Cookie') is None, 'Redirect lost the host-only cookie policy'
from curl_cffi.requests.cookies import CurlMorsel
assert CurlMorsel.from_cookiejar_cookie(next(iter(jar))).subdomains is False
print('PASS actual extractor cookie policy: host-only, unrelated domain, path and HTTPS boundaries')
