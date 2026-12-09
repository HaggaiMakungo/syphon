"""Exercise real QML HTTP requests against an isolated production bridge."""
import argparse
import json
import os
from pathlib import Path
import secrets
import subprocess
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import threading
import time
import sqlite3
import uuid
import hashlib

class SlowDownload(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path == '/small.bin':
            body = b'retry fixture' * 1024
            self.send_response(200)
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        self.send_response(200)
        self.send_header('Content-Length', str(64 * 1024 * 1024))
        self.end_headers()
        try:
            for _ in range(4096):
                self.wfile.write(b'x' * 16384)
                self.wfile.flush()
                time.sleep(.02)
        except (ConnectionError, OSError):
            pass

parser = argparse.ArgumentParser()
parser.add_argument('--output', type=Path, required=True)
parser.add_argument('--bridge', type=Path, required=True)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=True)
store = args.output / 'store'
store.mkdir(exist_ok=True)
# Seed only this private fixture store before its bridge owns the database.
with sqlite3.connect(store / 'tasks.db') as database:
    database.execute('CREATE TABLE IF NOT EXISTS tasks (position INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL, snapshot TEXT NOT NULL)')
    database.execute('PRAGMA user_version=9')
    for kind in ('YoutubePlaylist', 'SpotifyCollection'):
        group_id = str(uuid.uuid4())
        group = ({'Id':group_id, 'Title':kind, 'VideoCount':2} if kind == 'YoutubePlaylist'
            else {'Id':group_id, 'Name':kind, 'TrackCount':2, 'Unmatched':[]})
        for index in range(2):
            task_id = str(uuid.uuid4())
            destination = str((args.output / 'downloads' / (kind+str(index)+'.bin')).resolve())
            snapshot = {'Id':task_id, 'Url':'https://example.test/fixture.bin', 'Destination':destination,
                'PartPath':destination+'.part', 'State':4, kind:group}
            database.execute('INSERT INTO tasks(id,snapshot) VALUES (?,?)', (task_id,json.dumps(snapshot)))
fixture = ThreadingHTTPServer(('127.0.0.1', 0), SlowDownload)
threading.Thread(target=fixture.serve_forever, daemon=True).start()
preserved = []
with sqlite3.connect(store / 'tasks.db') as database:
    for kind in ('YoutubePlaylist', 'SpotifyCollection'):
        group_id = str(uuid.uuid4())
        group = ({'Id':group_id, 'Title':'Recovery '+kind, 'VideoCount':6} if kind == 'YoutubePlaylist'
            else {'Id':group_id, 'Name':'Recovery '+kind, 'TrackCount':6, 'Unmatched':[]})
        for index, state in enumerate((8, 4, 10, 9, 9, 9)):
            task_id = str(uuid.uuid4())
            destination = (args.output / 'downloads' / ('Recovery'+kind+str(index)+'.bin')).resolve()
            destination.parent.mkdir(parents=True, exist_ok=True)
            part = Path(str(destination)+'.part')
            if index == 0:
                destination.write_bytes(b'completed item remains untouched')
                preserved.append(destination)
            if index in (1, 2, 4, 5):
                part.write_bytes(b'fixture partial '+str(index).encode())
                if index != 4: preserved.append(part)
            snapshot = {'Id':task_id, 'Url':f'http://127.0.0.1:{fixture.server_port}/small.bin',
                'Destination':str(destination), 'PartPath':str(part), 'State':state, kind:group,
                'RestartRequired':index==4, 'RequiresBrowserContext':index==5,
                'FailureCode':'account-required' if index==5 else 'integrity' if index==4 else 'network'}
            if index == 0:
                snapshot.update(Total=destination.stat().st_size,Committed=destination.stat().st_size,Received=destination.stat().st_size,
                    Sha256=hashlib.sha256(destination.read_bytes()).hexdigest())
            if index in (1, 2, 4, 5):
                size = part.stat().st_size
                snapshot.update(Total=12288,Committed=size,Received=size,ETag='"fixture"',
                    Blocks=[{'Offset':0,'Length':size,'Sha256':hashlib.sha256(part.read_bytes()).hexdigest()}])
            database.execute('INSERT INTO tasks(id,snapshot) VALUES (?,?)', (task_id,json.dumps(snapshot)))
preserved_hashes = {path:hashlib.sha256(path.read_bytes()).hexdigest() for path in preserved}
token = secrets.token_hex(32)
env = dict(os.environ, QT_QPA_PLATFORM='offscreen', QT_QUICK_BACKEND='software', SYPHON_ARACHNE_TOKEN=token)
for key in ('SYPHON_QT_BROWSER_PIPE', 'SYPHON_QT_LAUNCHER_ID', 'SYPHON_QT_LAUNCHER_START'):
    env.pop(key, None)
command = [str(args.bridge.resolve())]
if args.bridge.suffix == '.dll':
    command.insert(0, str(Path('.tools/dotnet/dotnet.exe').resolve()))
stderr = (args.output / 'bridge.stderr.log').open('w', encoding='utf-8')
process = subprocess.Popen([*command, str((args.output/'store').resolve())], stdin=subprocess.PIPE,
    stdout=subprocess.PIPE, stderr=stderr, text=True, env=env, creationflags=subprocess.CREATE_NO_WINDOW)
try:
    endpoint = process.stdout.readline().strip()
    if not endpoint.startswith('http://127.0.0.1:'):
        raise RuntimeError('Isolated bridge did not start')
    folder = str((args.output/'downloads').resolve())
    seed = {'url':'https://example.test/fixture.bin', 'folder':folder, 'filename':'existing.bin', 'start':False,
        'singleConnection':False, 'automaticFilename':False, 'duplicateChoice':''}
    request = urllib.request.Request(endpoint+'/tasks', data=json.dumps(seed).encode(),
        headers={'Authorization':'Bearer '+token, 'Content-Type':'application/json'})
    with urllib.request.urlopen(request, timeout=15) as response:
        if response.status != 200:
            raise RuntimeError('Fixture task was not queued')
    result = subprocess.run(['C:/Qt/6.8.3/msvc2022_64/bin/qmltestrunner.exe', '-input', 'tests/qt-http',
        '-o', str(args.output / 'qml-http.txt')+',txt', '-import', 'syphon-test-folder='+folder,
        '-import', 'syphon-test-url=http://127.0.0.1:'+str(fixture.server_port)+'/slow.bin', '-import', endpoint, '-import', token],
        env=env, timeout=45, creationflags=subprocess.CREATE_NO_WINDOW, capture_output=True, text=True)
    print(result.stdout)
    print(result.stderr)
    print((args.output / 'qml-http.txt').read_text(encoding='utf-8'))
finally:
    process.stdin.close()
    try:
        process.wait(timeout=15)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()
    stderr.close()
    fixture.shutdown()
    fixture.server_close()
if result.returncode == 0:
    with sqlite3.connect(store / 'tasks.db') as database:
        snapshots = [json.loads(row[0]) for row in database.execute('SELECT snapshot FROM tasks')]
        groups = [task for task in snapshots if (task.get('YoutubePlaylist') or {}).get('Title') == 'YoutubePlaylist'
            or (task.get('SpotifyCollection') or {}).get('Name') == 'SpotifyCollection']
        assert len(groups) == 4 and all(task['State'] == 10 for task in groups)
        print('All four playlist members persisted as Cancelled.')
        for path, digest in preserved_hashes.items():
            assert hashlib.sha256(path.read_bytes()).hexdigest() == digest, f'Preserved item changed: {path.name}'
        print('Completed files and paused/cancelled/sign-in-blocked partials unchanged after failed-only retry.')
raise SystemExit(result.returncode)
