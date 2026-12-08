"""Assemble identical installer bytes from identical core/payload inputs."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import zipfile
from dependencies import digest, plain_path, verify_file

REQUIRED=('app/Syphon.exe','host/Syphon.NativeHost.exe','Uninstall.exe','extensions/manifest.json','app/.tools/media/ffmpeg.exe','app/.tools/media/ffprobe.exe','app/.tools/media/yt-dlp.exe','app/.tools/media/node.exe','prerequisites/MicrosoftEdgeWebview2Setup.exe','LICENSE.txt','THIRD-PARTY-NOTICES.md','licenses/yt-dlp-runtime/CPython-LICENSE.txt','licenses/yt-dlp-build-record.json','licenses/yt-dlp-build-inputs.json')
REQUIRED+=tuple('licenses/yt-dlp-runtime/'+name for name in json.loads(Path(__file__).with_name('yt-dlp-notices.win-x64.json').read_text(encoding='utf-8'))['files'])
REQUIRED+=tuple('licenses/ffmpeg-source-build/'+name for name in json.loads(Path(__file__).with_name('ffmpeg-notices.win-x64.json').read_text(encoding='utf-8'))['files'])
REQUIRED+=tuple('licenses/ffmpeg-'+name+'.json' for name in ('build-record','build-inputs','source-evidence','source-review','compatibility','notices'))

STAGED_DEPENDENCIES={name:'app/.tools/media/'+name for name in ('ffmpeg.exe','ffprobe.exe','yt-dlp.exe','node.exe')}
STAGED_DEPENDENCIES.update({'FFmpeg-GPLv3.txt':'licenses/FFmpeg-GPLv3.txt','FFmpeg-build-and-source.txt':'licenses/FFmpeg-build-and-source.txt','MicrosoftEdgeWebview2Setup.exe':'prerequisites/MicrosoftEdgeWebview2Setup.exe'})


def assemble(stage,core,out,version,dependency_lock=None,qt=False,brotli_node=None):
 stage=plain_path(stage); core=plain_path(core); out=plain_path(out)
 if stage==out or stage in out.parents or out in stage.parents or core==out or out in core.parents: raise ValueError('Installer output must be separate from its stage and core')
 if not re.fullmatch(r'\d+\.\d+\.\d+(?:-[a-zA-Z0-9.]+)?',version): raise ValueError('Invalid release version')
 if not stage.is_dir() or not core.is_file(): raise ValueError('Published stage and setup core are required')
 requirements=REQUIRED
 if qt:
  requirements=tuple(name for name in REQUIRED if name!='prerequisites/MicrosoftEdgeWebview2Setup.exe')
  requirements+=('app/qml.exe','app/Main.qml','app/Bridge.exe','app/platforms/qwindows.dll')
 elif (stage/'app/qml.exe').exists():
  raise ValueError('A Qt stage must use the Qt installer identity')
 for required in requirements:
  if not plain_path(stage/required).is_file(): raise ValueError(f'Missing payload file: {required}')
 notice_root=Path(__file__).parent
 notice_lock=json.loads((notice_root/'ffmpeg-notices.win-x64.json').read_text(encoding='utf-8'))
 for name,item in notice_lock['files'].items():verify_file(stage/'licenses/ffmpeg-source-build'/name,item)
 for name in ('build-record','build-inputs','source-evidence','source-review','compatibility','notices'):
  source=notice_root/('ffmpeg-'+('build' if name=='build-inputs' else name)+'.win-x64.json')
  verify_file(stage/('licenses/ffmpeg-'+name+'.json'),{'bytes':source.stat().st_size,'sha256':digest(source)})
 pinned={}
 if dependency_lock:
  for name,relative in STAGED_DEPENDENCIES.items():
   if qt and name=='MicrosoftEdgeWebview2Setup.exe':continue
   item=dependency_lock['files'][name]; verify_file(stage/relative,item); pinned[relative]=item
 if digest(stage/'Uninstall.exe')!=digest(core): raise ValueError('Staged uninstaller and setup core are different builds')
 files=[]
 for current,dirs,names in os.walk(stage,followlinks=False):
  for name in dirs+names: plain_path(Path(current)/name)
  files.extend(Path(current)/name for name in names if Path(current)/name!=stage/'release-manifest.json')
 files.sort(key=lambda file:file.relative_to(stage).as_posix())
 manifest={'Version':version,'Files':{p.relative_to(stage).as_posix():{'Length':p.stat().st_size,'Sha256':digest(p)} for p in files}}
 out.mkdir(parents=True,exist_ok=True)
 manifest_path=out/'release-manifest.json'; manifest_path.write_text(json.dumps(manifest,indent=2,sort_keys=True)+'\n',encoding='utf-8')
 payload=out/('payload.br' if brotli_node else 'payload.zip')
 archive_path=out/'payload.zip'
 aliases={}
 if brotli_node:
  seen={}
  for name,item in manifest['Files'].items():
   if name=='Uninstall.exe':continue
   identity=(item['Length'],item['Sha256'])
   if identity in seen:aliases[name]=seen[identity]
   else:seen[identity]=name
  manifest['Aliases']=aliases
  manifest_path.write_text(json.dumps(manifest,indent=2,sort_keys=True)+'\n',encoding='utf-8')
 with zipfile.ZipFile(archive_path,'w',compression=zipfile.ZIP_DEFLATED,compresslevel=9,allowZip64=True) as archive:
  for file,name in [(p,p.relative_to(stage).as_posix()) for p in files]+[(manifest_path,'release-manifest.json')]:
   if brotli_node and (name=='Uninstall.exe' or name in aliases):
    if digest(file)!=manifest['Files'][name]['Sha256']:raise ValueError(f'Staged file changed during assembly: {name}')
    if name in pinned:verify_file(file,pinned[name])
    continue
   info=zipfile.ZipInfo(name,date_time=(1980,1,1,0,0,0)); info.create_system=3; info.external_attr=0o100644<<16; info.compress_type=zipfile.ZIP_STORED if brotli_node else zipfile.ZIP_DEFLATED; info._compresslevel=9
   expected=manifest['Files'].get(name)
   written=0; fingerprint=hashlib.sha256()
   with archive.open(info,'w',force_zip64=True) as target,file.open('rb') as source:
    while block:=source.read(1048576): target.write(block); fingerprint.update(block); written+=len(block)
   if expected and (written!=expected['Length'] or fingerprint.hexdigest()!=expected['Sha256']): raise ValueError(f'Staged file changed during assembly: {name}')
   if name in pinned and (written!=pinned[name]['bytes'] or fingerprint.hexdigest()!=pinned[name]['sha256']): raise ValueError(f'Pinned dependency changed during assembly: {name}')
 if brotli_node:
  with core.open('rb') as source:
   source.seek(0x3c)
   pe=struct.unpack('<I',source.read(4))[0]
   source.seek(pe+24)
   kind=struct.unpack('<H',source.read(2))[0]
   source.seek(pe+24+64)
   checksum=source.read(4)
   source.seek(pe+24+(112 if kind==0x20b else 96)+32)
   security=source.read(8)
  if security!=bytes(8):raise ValueError('Expected an unsigned Setup core')
  with payload.open('wb') as target:
   target.write(struct.pack('<q',archive_path.stat().st_size)+checksum+security)
   target.flush()
   subprocess.run([str(brotli_node),'-e',
    "const fs=require('node:fs'), z=require('node:zlib'); require('node:stream/promises').pipeline(fs.createReadStream(process.argv[1]),z.createBrotliCompress({params:{[z.constants.BROTLI_PARAM_QUALITY]:6}}),process.stdout).catch(e=>{console.error(e);process.exitCode=1});",
    str(archive_path)],stdout=target,check=True)
  archive_path.unlink()
 setup=out/f'Syphon-{"Qt-" if qt else ""}Setup-{version}-win-x64.exe'
 with setup.open('wb') as target,core.open('rb') as source: shutil.copyfileobj(source,target,1048576)
 if digest(setup)!=manifest['Files']['Uninstall.exe']['Sha256']: raise ValueError('Setup core changed during assembly')
 with setup.open('ab') as target,payload.open('rb') as source:
  shutil.copyfileobj(source,target,1048576)
  target.write(struct.pack('<16sqq32s',(b'SYPHON-PAYLOAD02' if brotli_node else b'SYPHON-PAYLOAD01'),core.stat().st_size,payload.stat().st_size,bytes.fromhex(digest(payload))))
 sha=digest(setup); (out/'SHA256SUMS.txt').write_text(f'{sha}  {setup.name}\n',encoding='utf-8')
 summary={'installer':str(setup),'bytes':setup.stat().st_size,'MB':round(setup.stat().st_size/1e6,1),'MiB':round(setup.stat().st_size/1048576,1),'installedBytes':sum(p.stat().st_size for p in files),'sha256':sha,'files':len(files),'signed':False,'status':'local evaluation candidate; public release gates documented'}
 (out/'build-summary.json').write_text(json.dumps(summary,indent=2)+'\n',encoding='utf-8')
 return summary
