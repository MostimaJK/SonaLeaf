import hashlib,json,subprocess,sqlite3,tempfile,shutil,sys,zipfile,os
from pathlib import Path
root=Path(__file__).resolve().parent
runtime={'msvcp140.dll','msvcp140_1.dll','vcruntime140.dll','vcruntime140_1.dll'}
if not __debug__:
 raise RuntimeError('Run the package checks without -O')
zip_only=sys.argv[1:2]==['--zip']
if len(sys.argv)>1:
 sys.path.append(str(root/".sonaleaf-tools"))
 import pefile,psutil,os,mmap
 package=Path(sys.argv[1]).resolve().parent
 # A zip-only build may be unpacked in an unrelated temporary directory.
 archive=Path(sys.argv[2]).resolve() if len(sys.argv)>2 else package.with_suffix('.zip')
 inputs=dict(item.split('=',1) for item in sys.argv[3:]) if zip_only else {}
 with tempfile.TemporaryDirectory(dir=root/'LocalBuild',prefix='升级 测试 ') as d,zipfile.ZipFile(archive) as z:
  p=Path(d)
  assert set(z.namelist())==runtime | {'SonaLeaf.exe','SonaLeaf-CLI.exe','SonaLeaf-Snapshot.exe','DirectML.dll','SonaLeaf.md','LICENSE','LICENSING.md'}
  assert len(z.namelist())==len(set(z.namelist()))
  if zip_only:assert set(inputs)==set(z.namelist())
  keep=['portable.toml','last-application.txt','Data/library.sqlite','Data/Recordings/sessions/test/audio.mp3','Models/stt/keep.bin','Downloads/partial','Exports/note.md','Runtime/keep.log']
  for f in keep:
   (p/f).parent.mkdir(parents=True,exist_ok=True)
   (p/f).write_bytes(b'keep')
  z.extractall(p)
  assets=['assets/fonts/GeistMono-Medium.ttf','src/meeting/icons/PlayIcon.svg',
          'src/meeting/icons/PauseIcon.svg','src/product/icons/Mic01Icon.svg',
          'src/workspace/icons/WindowClose.svg','src/product/icons/ChartLineData01Icon.svg',
          'assets/studio/app.png','assets/studio/tray_default.png','assets/studio/tray_degraded.png',
          *[f'assets/studio/tray_recording_{i}.png' for i in range(3)]]
  with (p/'SonaLeaf.exe').open('rb') as app,mmap.mmap(app.fileno(),0,access=mmap.ACCESS_READ) as binary:
   for resource in assets:
    content=(root/'apps/desktop'/resource).read_bytes()
    assert content and binary.find(content)>=0,resource
  print('PASS embedded desktop font, playback, microphone and window assets')
  # Inspect both executables and the imported DLLs, including delay-load imports.
  binaries={n.lower():p/n for n in z.namelist() if n.lower().endswith(('.exe','.dll'))}
  required=set()
  for name,binary in binaries.items():
   with pefile.PE(str(binary),fast_load=True) as pe:
    assert pe.FILE_HEADER.Machine==0x8664,name
    if name=='sonaleaf.exe':
     pe.parse_data_directories(directories=[2])
     groups={r.id:r.directory.entries for r in pe.DIRECTORY_ENTRY_RESOURCE.entries}
     assert {3,14,16}.issubset(groups) and len(groups[3])==10 and groups[14][0].id==1
     assert any(t.entries.get(b'ProductName')==b'SonaLeaf' for block in pe.FileInfo for info in block for t in getattr(info,'StringTable',[]))
     print("PASS Windows resource #1, ten sizes and SonaLeaf version identity")
    pe.parse_data_directories(directories=[1,13])
    for directory in ('DIRECTORY_ENTRY_IMPORT','DIRECTORY_ENTRY_DELAY_IMPORT'):
     for entry in getattr(pe,directory,[]):
      dll=entry.dll.decode('ascii').lower()
      if dll.startswith(('msvcp','vcruntime','concrt','directml','vcomp','msvcr1')):
       assert dll in binaries,(name,dll)
       required.add(dll)
       with pefile.PE(str(binaries[dll]),fast_load=True) as lib:
        lib.parse_data_directories(directories=[0])
        exports={x.name or x.ordinal for x in lib.DIRECTORY_ENTRY_EXPORT.symbols}
        for imp in entry.imports:
         assert (imp.name or imp.ordinal) in exports,(name,dll,imp.name,imp.ordinal)
      elif not dll.startswith(('api-ms-','ext-ms-')):
       assert (Path(os.environ['SystemRoot'])/'System32'/dll).is_file(),(name,dll)
  assert required==runtime|{'directml.dll'},required
  print('PASS x64 PE imports, CRT and DirectML exports, host system DLLs')
  for n in z.namelist():
   source=Path(inputs[n]) if zip_only else package/n
   with (p/n).open('rb') as one,source.open('rb') as two:
    assert hashlib.file_digest(one,'sha256').digest()==hashlib.file_digest(two,'sha256').digest()
  for f in keep:
   assert (p/f).read_bytes()==b'keep'
  if zip_only:
   subprocess.run([sys.executable,'-X','utf8',root/'Test-SonaLeaf-Agent.py','--cli',p/'SonaLeaf-CLI.exe','--require-revision','--fixture'],check=True,timeout=90)
 print('PASS package whitelist, integrity and upgrade')
with tempfile.TemporaryDirectory(dir=root/'LocalBuild',prefix='克莱因 测试 ') as d:
 p=Path(d); exe=p/'SonaLeaf-CLI.exe'
 if zip_only:
  # The large GUI binary was checked above. Only unpack the tools for this test.
  with zipfile.ZipFile(Path(sys.argv[2])) as z:
   for name in runtime | {'SonaLeaf-CLI.exe','SonaLeaf-Snapshot.exe'}:z.extract(name,p)
 else:
  shutil.copyfile(Path(sys.argv[1]) if len(sys.argv)>1 else root/'target/debug/sonaleaf-cli.exe',exe)
  if len(sys.argv)>1:
   for dll in runtime:shutil.copyfile(package/dll,p/dll)
 (p/'Data').mkdir()
 db=p/'Data/library.sqlite'
 with sqlite3.connect(db) as dst:
  for migration in sorted((root/'crates/db-app/migrations').glob('*.sql')):
   dst.executescript(migration.read_text('utf8'))
  dst.execute("INSERT INTO sessions(id,title,started_at) VALUES('klein-test','克莱因测试','2026-12-27')")
  dst.execute("INSERT INTO sessions(id,title,started_at,locked,folder_path) VALUES('locked-id','HiddenTitle','2026-12-28',1,'HiddenPath')")
  dst.execute("INSERT INTO transcripts(id,session_id,words_json) VALUES('locked-t','locked-id',?)",(json.dumps([dict(id='w2',text='HiddenWords')]),))
  prior=json.dumps([dict(id="draft",started_at=0,words=[dict(id="old",text="SonaLeafOldVersion")],speaker_hints=[])])
  dst.execute("INSERT INTO klein_transcript_history(session_id,sources_json) VALUES('klein-test',?)",(prior,))
  words=json.dumps([dict(id="w1",text="SonaLeafDemo",start_ms=0,end_ms=150,channel=0)])
  dst.execute("INSERT INTO transcripts(id,session_id,words_json) VALUES('t1','klein-test',?)",(words,))
 dst.close()
 foreign=p/'外部环境'
 foreign.mkdir()
 # A file that is created and removed between snapshots is still a write.
 # Watch only our synthetic inherited temp/cache directory, never user folders.
 if os.name=='nt':
  import ctypes
  from ctypes import wintypes as wt
  kernel=ctypes.WinDLL('kernel32',use_last_error=True)
  watch=kernel.FindFirstChangeNotificationW
  watch.argtypes=[wt.LPCWSTR,wt.BOOL,wt.DWORD]
  watch.restype=wt.HANDLE
  wait=kernel.WaitForSingleObject
  wait.argtypes=[wt.HANDLE,wt.DWORD]
  wait.restype=wt.DWORD
  close_watch=kernel.FindCloseChangeNotification
  close_watch.argtypes=[wt.HANDLE]
  close_watch.restype=wt.BOOL
  def observe():
   h=watch(str(foreign),True,0x1|0x2|0x8|0x10)
   assert h not in (None,wt.HANDLE(-1).value),ctypes.get_last_error()
   return h
  control=observe()
  marker=foreign/'probe.tmp'
  marker.write_bytes(b'control')
  marker.unlink()
  assert wait(control,1000)==0 and close_watch(control)
  inherited_watch=observe()
 expected={key:p/'Runtime/Temp' for key in ('TMP','TEMP','TMPDIR','SQLITE_TMPDIR')}
 expected.update({key:p/'Models/HuggingFace/hub' for key in ('HF_HUB_CACHE','HUGGINGFACE_HUB_CACHE','TRANSFORMERS_CACHE')})
 expected.update(HF_HOME=p/'Models/HuggingFace',XDG_CACHE_HOME=p/'Runtime/Cache',TORCH_HOME=p/'Models/Torch',
                 HF_XET_CACHE=p/'Models/HuggingFace/xet',HF_ASSETS_CACHE=p/'Models/HuggingFace/assets',
                 HUGGINGFACE_ASSETS_CACHE=p/'Models/HuggingFace/assets')
 launch_env={**os.environ,**{key:str(foreign) for key in expected}}
 def cli(*args):return subprocess.run([exe,'--json',*args],capture_output=True,timeout=15,env=launch_env,cwd=foreign)
 doctor=json.loads(cli('doctor').stdout)['data']
 paths=doctor['runtime']
 assert paths['sqlite_temp_in_memory'] and Path(paths['temp'])==expected['TEMP'],paths
 assert Path(paths['cache'])==expected['XDG_CACHE_HOME'] and Path(paths['model_cache'])==expected['HF_HUB_CACHE'],paths
 assert not (p/'Models').exists() and not (p/'Runtime').exists()
 print('PASS CLI temp paths, cache overrides and in-memory SQLite sort')
 assert doctor['ready'] and doctor['database']['opened_read_only'] and Path(doctor['database']['path'])==db
 assert cli('meetings','--source','cloud','list').returncode!=0
 items=json.loads(cli('meetings','list').stdout)['data']
 assert [x['id'] for x in items]==['klein-test']
 def listed(*args):
  return [x['id'] for x in json.loads(cli('meetings','list',*args).stdout)['data']]
 assert listed('--limit','1')==['klein-test'] and listed('--offset','1')==[]
 assert listed('--since','2026-12-27T08:00:00+08:00','--until','2026-12-28')==['klein-test']
 assert listed('--until','2026-12-27')==[] and listed('--since','2026-12-28')==[]
 for args in [('--since','bad'),('--since','2026-12-28','--until','2026-12-27')]:
  assert cli('meetings','list',*args).returncode!=0
 assert not json.loads(cli('meetings','folders').stdout)['data']
 for command in ('get','transcript','history','export'):
  denied=cli('meetings',command,'locked-id')
  assert denied.returncode!=0 and b'Hidden' not in denied.stdout+denied.stderr,denied
 print('PASS CLI locked meetings excluded before pagination and time bounds')
 current=cli('meetings','transcript','klein-test').stdout
 assert b'SonaLeafDemo' in current and b'SonaLeafOldVersion' not in current
 for cmd in [('meetings','--help'),('--help',)]:
  help_text=subprocess.run([exe,*cmd],capture_output=True,timeout=15).stdout.decode()
  assert 'proposals' not in help_text and 'delete ' not in help_text and 'auth ' not in help_text
 for cmd in [('meetings','import','missing.wav'),('proposals','list','--meeting','1')]:
  assert cli(*cmd).returncode!=0
 assert cli('mcp-config','--db-path',str(db)).returncode!=0
 def change(sql,*args):
  con=sqlite3.connect(db)
  try:
   with con: con.execute(sql,args)
  finally: con.close()
 def check_state(recording,transcription):
  expected_state=dict(recording=recording,transcription=transcription,transcript_final=transcription=='complete')
  for cmd in [('get','klein-test'),('transcript','klein-test'),('export','klein-test','--format','json'),('list',)]:
   result=cli('meetings',*cmd)
   assert not result.returncode and b'PrivateMarker' not in result.stdout,result.stderr
   value=json.loads(result.stdout)['data']
   assert (value[0] if isinstance(value,list) else value)['progress']==expected_state,(value,cmd)
 def archive(**metadata):
  change("INSERT OR REPLACE INTO session_attachments(id,session_id,source_type,source_id,metadata_json) VALUES('session-audio:klein-test','klein-test','session_audio','primary',?)",json.dumps(metadata))
 def marker_state(payload=None):
  key='capture_lifecycle_pending:klein-test'
  if payload is None:change('DELETE FROM app_settings WHERE id=?',key)
  else:change('INSERT OR REPLACE INTO app_settings(id,value_json) VALUES(?,?)',key,payload)
 check_state('no_archive','unknown')
 change("INSERT INTO local_recording_import_jobs(id,meeting_id,processing_status) VALUES('fixture','klein-test','failed')")
 check_state('no_archive','failed')
 change("UPDATE local_recording_import_jobs SET processing_status='done' WHERE id='fixture'")
 check_state('no_archive','complete')
 change("DELETE FROM local_recording_import_jobs WHERE id='fixture'")
 archive(transcript_status=123)
 check_state('saved','unknown')
 archive(transcript_status='complete')
 check_state('saved','complete')
 marker_state('invalid')
 check_state('recovery_pending','incomplete')
 marker_state(json.dumps(dict(phase='capturing',note='PrivateMarker')))
 check_state('capturing','incomplete')
 marker_state(json.dumps(dict(phase='finalizing')))
 check_state('finalizing','incomplete')
 marker_state(json.dumps(dict(repairFailure='PrivateMarker')))
 check_state('recovery_pending','failed')
 marker_state()
 change("UPDATE transcripts SET words_json='[]' WHERE id='t1'")
 check_state('saved','unknown')
 archive(transcript_status='processing',untranscribed_audio=True)
 check_state('saved','pending')
 change("UPDATE transcripts SET words_json=? WHERE id='t1'",words)
 archive(transcript_status='complete',untranscribed_audio=True)
 check_state('saved','incomplete')
 archive(transcript_status='discarded')
 check_state('saved','discarded')
 archive(transcript_status='complete')
 change("INSERT INTO app_settings(id,value_json) VALUES('capture_incomplete:klein-test:audio-recovery','{}')")
 check_state('recovery_pending','incomplete')
 change("DELETE FROM app_settings WHERE id='capture_incomplete:klein-test:audio-recovery'")
 print('PASS CLI progress across capture, recovery, failure, empty, deferred, discarded and complete states')
 for scoped in [False,True]:
  opts=['--meeting','klein-test'] if scoped else []
  entry=json.loads(cli('mcp-config',*opts).stdout)['mcpServers']['sonaleaf']
  assert Path(entry['command'])==exe and entry['args']==['mcp']+(['--meeting=klein-test'] if scoped else [])
  with subprocess.Popen([entry['command'],*entry['args']],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,encoding='utf8',env=launch_env,cwd=foreign) as m:
   def send(method,params={},i=None):
    req=dict(jsonrpc='2.0',method=method,params=params)
    if i:req['id']=i
    m.stdin.write(json.dumps(req)+'\n');m.stdin.flush()
    if i:
     resp=json.loads(m.stdout.readline())
     if i==5 or i>=10:return resp
     return resp['result']
   info=send('initialize',dict(protocolVersion='2025-06-18',capabilities={},clientInfo=dict(name='smoke',version='1')),1)
   assert info['serverInfo']['name']=='sonaleaf' and 'propose' not in info['instructions']
   send('notifications/initialized')
   if len(sys.argv)>1:
    actual=psutil.Process(m.pid).environ()
    for key,path in expected.items():
     assert Path(actual[key])==path,(key,actual.get(key),path)
    print('PASS live MCP process uses portable temp and model cache paths')
    loaded={Path(x.path).name.lower():Path(x.path) for x in psutil.Process(m.pid).memory_maps()}
    assert loaded['vcruntime140.dll']==p/'vcruntime140.dll',loaded['vcruntime140.dll']
    print('PASS CLI loaded portable vcruntime140.dll')
   tools={t['name'] for t in send('tools/list',{},2)['tools']}
   print(sorted(tools))
   if scoped:
    assert tools=={'get_meeting','get_meeting_transcript'}
    denied=send('tools/call',dict(name='get_meeting',arguments={'meeting_id':'another'}),5)
    assert 'different meeting' in json.dumps(denied),denied
   else:
    assert tools=={'list_meetings','list_folders','get_meeting','get_meeting_transcript','get_recurring_meeting_history','export_meeting'}
    assert items[0]['id'] in json.dumps(send('tools/call',dict(name='list_meetings',arguments={}),3))
    assert 'klein-test' not in json.dumps(send('tools/call',dict(name='list_meetings',arguments={'until':'2026-12-27'}),6))
    assert 'Hidden' not in json.dumps(send('resources/list',{},7))
    assert 'Hidden' not in json.dumps(send('tools/call',dict(name='list_folders',arguments={}),8))
   transcript=json.dumps(send('tools/call',dict(name='get_meeting_transcript',arguments={'meeting_id':'klein-test'}),4))
   assert 'SonaLeafDemo' in transcript and 'SonaLeafOldVersion' not in transcript
   print('PASS current transcript excludes archived drafts')
   for active in (True,False):
    marker_state(json.dumps(dict(phase='capturing',note='PrivateMarker')) if active else None)
    for name in ['get_meeting_transcript','get_meeting']:
     result=send('tools/call',dict(name=name,arguments={'meeting_id':'klein-test'}),4)
     assert 'PrivateMarker' not in json.dumps(result)
     state=result['structuredContent']['progress']
     assert state['transcript_final']==(not active) and state['recording']==('capturing' if active else 'saved'),state
    resource=send('resources/read',dict(uri='sonaleaf://meetings/klein-test/transcript'),4)
    assert ('final='+str(not active).lower()) in resource['contents'][0]['text']
   print('PASS MCP live progress change and transcript resource',scoped)
   def set_lock(value):
    con=sqlite3.connect(db)
    with con: con.execute("UPDATE sessions SET locked=? WHERE id='klein-test'",(value,))
    con.close()
   set_lock(1)
   for i,name in enumerate(sorted(tools-{'list_folders','list_meetings'}),10):
    denied=send('tools/call',dict(name=name,arguments={'meeting_id':'klein-test'}),i)
    assert ('error' in denied or denied.get('result',{}).get('isError')) and 'SonaLeafDemo' not in json.dumps(denied),denied
   for i,suffix in enumerate(['','/transcript'],20):
    denied=send('resources/read',dict(uri='sonaleaf://meetings/klein-test'+suffix),i)
    assert 'error' in denied and 'SonaLeafDemo' not in json.dumps(denied),denied
   assert not send('resources/list',{},22).get('result',{}).get('resources')
   set_lock(0)
   assert 'SonaLeafDemo' in json.dumps(send('tools/call',dict(name='get_meeting_transcript',arguments={'meeting_id':'klein-test'}),9))
   print('PASS lock and unlock without restarting MCP')
   m.stdin.close();m.wait(timeout=10)
 change("DELETE FROM session_attachments WHERE id='session-audio:klein-test'")
 assert not list(foreign.iterdir()) and not (p/'Runtime').exists() and not (p/'Models').exists()
 if os.name=='nt':
  changed=wait(inherited_watch,100)
  assert close_watch(inherited_watch)
  assert changed==258,'CLI or MCP wrote to inherited temp/cache directory'
  print('PASS Windows write notification control and inherited directory isolation')
 target=p/'外部 库'
 db.parent.rename(target)
 pointer=p/'Data.storage.json'
 pointer.write_text(json.dumps('外部 库'),'utf8')
 moved=json.loads(cli('doctor').stdout)['data']
 assert Path(moved['database']['path'])==target/db.name and moved['ready']
 assert json.loads(cli('meetings','list').stdout)['data']==items
 pointer.write_text(json.dumps('offline'),'utf8')
 assert cli('doctor').returncode!=0 and not db.exists()
 config=p/'portable.toml'
 config.write_text('version=1\ndata_dir="外部 库"\nrecordings_dir="Recordings"\n','utf8')
 assert json.loads(cli('meetings','list').stdout)['data']==items
 config.write_text('version=1\ndata_dir="offline"\nrecordings_dir="Recordings"\n','utf8')
 assert cli('doctor').returncode!=0 and not db.exists()
 config.write_text('version=2\ndata_dir="外部 库"\nrecordings_dir="Recordings"\n','utf8')
 assert cli('doctor').returncode!=0
 print('PASS portable CLI + MCP, relocated library, TOML, legacy pointer and offline drive')
 db=target/db.name
 config.write_text('version=1\ndata_dir="外部 库"\nrecordings_dir="Recordings"\n','utf8')
 audio_root=target/'Recordings'
 rec=audio_root/'sessions'/'项目 会议'/'klein-test'/'audio.mp3'
 rec.parent.mkdir(parents=True,exist_ok=True)
 content=b'byte integrity fixture'*15000
 rec.write_bytes(content)
 def audit(reason=None,count=1,online=True):
  before=db.read_bytes()
  run=cli('verify-recordings')
  assert run.returncode==int(bool(reason) or not count or not online),(run.stdout,run.stderr)
  report=json.loads(run.stdout)['data']
  assert report['catalogued']==count and report['verified']==count-int(bool(reason)),report
  assert report['recording_directory_online']==online and report['sqlite_quick_check'],report
  assert report['issues']==([dict(meeting_id='klein-test',reason=reason)] if reason else []),report
  assert db.read_bytes()==before and b'locked-id' not in run.stdout
  return report
 for mid in ['locked-id','klein-test']:
  if mid=='klein-test':audit(count=0)
  change("INSERT INTO session_attachments(id,session_id,source_type,source_id,filename,size_bytes,sha256) VALUES (?,?,'session_audio','primary','audio.mp3',?,?)",'session-audio:'+mid,mid,len(content),hashlib.sha256(content).hexdigest())
 assert Path(audit()['recordings'])==audio_root
 assert cli('verify-recordings','--db-path',str(db)).returncode!=0
 rec.write_bytes(b'x'+content[1:])
 audit('hash_mismatch')
 rec.write_bytes(content[:10])
 audit('size_mismatch')
 rec.rename(rec.with_suffix('.part'))
 audit('missing')
 rec.with_suffix('.part').rename(rec)
 rec.write_bytes(content)
 duplicate=audio_root/'sessions'/'klein-test'
 duplicate.mkdir()
 audit('unsafe_or_duplicate_directory')
 duplicate.rmdir()
 marker_state('{}')
 audit('capture_pending')
 marker_state()
 for name in ['../audio.mp3','audio.mp3']:
  change("UPDATE session_attachments SET filename=? WHERE session_id='klein-test'",name)
  audit('invalid_filename' if name.startswith('.') else None)
 external=p/'独立 录音'
 audio_root.rename(external)
 config.write_text(f'version=1\ndata_dir="外部 库"\nrecordings_dir="{external.as_posix()}"\n','utf8')
 assert Path(audit()['recordings'])==external
 external.rename(audio_root)
 audit('missing',online=False)
 assert not external.exists() and not list(foreign.iterdir()) and not (p/'Runtime').exists()
 print('PASS verify-recordings relocated library, independent/offline audio, empty, locked, pending, invalid, duplicate, missing, size and hash checks')
 snapshot=p/'SonaLeaf-Snapshot.exe'
 if not zip_only:
  shutil.copyfile(package/snapshot.name if len(sys.argv)>1 else root/'target/debug/sonaleaf-snapshot.exe',snapshot)
 copied=p/'换机 资料'
 def snap(*args,ok=False):
  r=subprocess.run([snapshot,*args],cwd=foreign,env=launch_env,capture_output=True,timeout=20)
  assert (r.returncode==0)==ok,(args,r.returncode,r.stdout.decode('utf8'),r.stderr.decode('utf8'))
  return r
 cmd=['create',copied,'--include-private']
 snap(*cmd)
 audio_root.rename(external)
 snap('create',copied)
 snap('create',external/'sessions'/'nested','--include-private')
 snap('create',target/'nested','--include-private')
 snap('create',target,'--include-private')
 with db.open('rb'):
  snap(*cmd)
 wal=target/'library.sqlite-wal'
 assert not wal.exists()
 wal.write_bytes(b'uncheckpointed')
 snap(*cmd)
 assert wal.read_bytes()==b'uncheckpointed'
 wal.unlink()
 journal=target/'library.sqlite-journal'
 journal.write_bytes(b'uncommitted')
 snap(*cmd)
 assert journal.read_bytes()==b'uncommitted'
 journal.unlink()
 assert not copied.exists() and not list(p.glob('.sonaleaf-*.partial'))
 before=db.read_bytes()
 model=p/'Models/stt/中文模型.bin'
 model.parent.mkdir(parents=True,exist_ok=True)
 model.write_bytes(b'fake model')
 (p/'Models/llm').mkdir()
 (p/'Models/llm/test.gguf').write_bytes(b'fake llm')
 (p/'Models/token').write_bytes(b'never copy')
 (target/'zoom.json').write_bytes(b'{}')
 (external/'unrelated').write_bytes(b'never copy')
 session=external/'sessions'/'项目 会议'/'klein-test'
 for name in ['audio_take_123.mp3','audio-recovery/1-2-3.part','attachments/文档.txt']:
  f=session/name
  f.parent.mkdir(parents=True,exist_ok=True)
  f.write_bytes(name.encode())
 locked=external/'sessions/locked-id/audio.mp3'
 locked.parent.mkdir(parents=True)
 locked.write_bytes(content)
 assert '警告' not in snap(*cmd,ok=True).stderr.decode('utf8')
 locked.rename(locked.with_suffix('.part'))
 rescue=p/'不完整的资料'
 status=snap('create',rescue,'--include-private',ok=True)
 assert '1 条主录音' in status.stderr.decode('utf8') and b'locked-id' not in status.stdout+status.stderr
 locked.with_suffix('.part').rename(locked)
 assert not list(p.glob('.sonaleaf-*.partial'))
 snap(*cmd)
 snap('check',copied,ok=True)
 assert (copied/'Data/library.sqlite').read_bytes()==before==db.read_bytes()
 assert (copied/'Data/zoom.json').read_bytes()==b'{}'
 assert (copied/'Models/stt'/model.name).read_bytes()==model.read_bytes()
 assert (copied/'Models/llm/test.gguf').read_bytes()==b'fake llm'
 assert not (copied/'Models/token').exists() and not (copied/'Data/Recordings/unrelated').exists()
 for f in (external/'sessions').rglob('*'):
  if f.is_file():assert (copied/'Data/Recordings'/f.relative_to(external)).read_bytes()==f.read_bytes()
 payload=copied/'Data/Recordings'/session.relative_to(external)/'audio.mp3'
 payload.write_bytes(b'Z'+content[1:])
 snap('check',copied)
 payload.write_bytes(content)
 extra=copied/'Models/unexpected'
 extra.write_bytes(b'x')
 snap('check',copied)
 extra.unlink()
 snap('check',copied,ok=True)
 shutil.copyfile(exe,copied/exe.name)
 for dll in runtime:
  if (p/dll).exists():shutil.copyfile(p/dll,copied/dll)
 result=subprocess.run([copied/exe.name,'--json','verify-recordings'],capture_output=True,env=launch_env,cwd=foreign,timeout=15)
 report=json.loads(result.stdout)['data']
 assert not result.returncode and report['verified']==1 and Path(report['database'])==copied/'Data/library.sqlite',report
 assert not list(foreign.iterdir()) and not (p/'Runtime').exists()
 print('PASS offline snapshot: exclusive source, journal, consent, offline, nested paths, no overwrite, relocated primary, locked, takes, recovery, attachments, model, SHA256 and copy opened by CLI')
