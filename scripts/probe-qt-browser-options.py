"""Reproduce browser download-options submission using a private bridge and store."""
import argparse
import json
import os
from pathlib import Path
import secrets
import struct
import subprocess
import time
import urllib.error
import urllib.request
import uuid

parser = argparse.ArgumentParser()
parser.add_argument('bridge', type=Path)
parser.add_argument('output', type=Path)
args = parser.parse_args()
args.output.mkdir(parents=True, exist_ok=False)
token = secrets.token_hex(32)
pipe = 'Syphon.Probe.' + uuid.uuid4().hex
env = dict(os.environ, SYPHON_ARACHNE_TOKEN=token, SYPHON_QT_BROWSER_PIPE=pipe)
env.pop('SYPHON_QT_LAUNCHER_ID', None)
env.pop('SYPHON_QT_LAUNCHER_START', None)
stderr = (args.output / 'bridge.stderr.log').open('w', encoding='utf-8')
command = [str(args.bridge.resolve())]
if args.bridge.suffix == '.dll':
    command.insert(0, str(Path('.tools/dotnet/dotnet.exe').resolve()))
process = subprocess.Popen([*command, str((args.output / 'store').resolve())],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr, text=True,
    env=env, creationflags=subprocess.CREATE_NO_WINDOW)
try:
    endpoint = process.stdout.readline().strip()
    if not endpoint.startswith('http://127.0.0.1:'):
        raise RuntimeError('Private bridge did not start')
    def api(route, body=None):
        request = urllib.request.Request(endpoint+route, data=None if body is None else json.dumps(body).encode(),
            headers={'Authorization': 'Bearer '+token, 'Content-Type': 'application/json'})
        try:
            with urllib.request.urlopen(request, timeout=20) as response:
                return response.status, response.read().decode()
        except urllib.error.HTTPError as error:
            return error.code, error.read().decode()
    results = []
    for quality, selection in [('720p', {'youtubeFormat': '22'}), ('authenticated-720p', {'youtubeFormat': '136', 'context': {'url':'https://www.youtube.com/watch?v=TsVMaWv7scQ', 'cookies':[{'name':'fixture','value':'ephemeral-fixture','domain':'www.youtube.com','path':'/','secure':True,'hostOnly':True}]}})]:
        until = time.monotonic()+10
        while True:
            try:
                stream = open('\\\\.\\pipe\\'+pipe, 'r+b', buffering=0)
                break
            except OSError:
                if time.monotonic() > until:
                    raise
                time.sleep(.05)
        with stream:
            request_id = str(uuid.uuid4())
            url = 'https://www.youtube.com/watch?v=TsVMaWv7scQ'
            source_page = 'https://example.test/original-page?episode=7'
            message = {'version':1, 'action':'download', 'requestId':request_id, 'url':url,
                'sourcePage':source_page,
                'format':'mp4', 'title':'Disney Channel Summer 2007-2021 Promos', 'showOptions':True,
                'quality':quality, **selection}
            payload = json.dumps(message).encode()
            stream.write(struct.pack('<I',len(payload))+payload)
            until = time.monotonic()+10
            while request_id not in api('/browser/pending')[1]:
                if time.monotonic() > until:
                    raise RuntimeError('Browser handoff was not offered')
                time.sleep(.05)
            pending = json.loads(api('/browser/pending')[1])
            assert next(item for item in pending if item['requestId'] == request_id)['sourcePage'] == source_page
            folder = (args.output / 'downloads').resolve()
            status, body = api('/tasks', {'url':url, 'folder':str(folder), 'filename':quality+'.mp4',
                'automaticFilename':True, 'singleConnection':False, 'duplicateChoice':'',
                'start':False, 'browserRequestId':request_id})
            result = {'quality':quality, 'httpStatus':status, 'body':body}
            if status == 200:
                task_id = json.loads(body)['id']
                queued = json.loads(api('/tasks')[1])
                assert next(item for item in queued if item['id'] == task_id)['sourcePage'] == source_page
            results.append(result)
            print(json.dumps(result), flush=True)
            if status >= 300:
                api('/browser/'+request_id+'/cancel', {})
                raise AssertionError('Browser options submission failed: '+str(status))
    (args.output / 'result.json').write_text(json.dumps(results, indent=2), encoding='utf-8')
finally:
    process.stdin.close()
    try:
        process.wait(timeout=20)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()
    stderr.close()
