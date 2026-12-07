"""Verify a real separated PHP/Vite workspace using an isolated imported copy."""
from pathlib import Path
import argparse, urllib.request, urllib.error, http.cookiejar, json, time, subprocess, socket
parser=argparse.ArgumentParser();parser.add_argument('--workspace',required=True);parser.add_argument('--fresh',action='store_true');args=parser.parse_args()
jar=http.cookiejar.CookieJar();client=urllib.request.build_opener(urllib.request.ProxyHandler({}),urllib.request.HTTPCookieProcessor(jar));base='http://127.0.0.1:17390/api/'
def request(path,method='GET',data=None):
 req=urllib.request.Request(base+path,data=json.dumps(data).encode() if data is not None else None,method=method,headers={'Content-Type':'application/json'})
 try:return json.load(client.open(req))
 except urllib.error.HTTPError as e:raise RuntimeError(e.read().decode()) from e
request('auth/login','POST',{'password':Path('.pqs-test/password').read_text()})
root=Path(args.workspace).resolve();assert root.is_relative_to(Path('.pqs-test').resolve()),'Use an isolated test workspace'
backend=root/'backend';existing=next((p for p in request('projects') if p['path']==str(backend)),None)
if existing and args.fresh:
 request('projects/'+existing['id'],'DELETE');existing=None
p=existing or request('projects/import','POST',{'path':str(root)})
if p['status'] in ['running','app_error']:request('projects/'+p['id']+'/stop','POST',{})
assert len(p['detected']['workspace']['frontends'])>=1
p.update({'name':'RuoYi 前后端集成验收','php':'8.4','node':'24','ssl':False,'install_composer':True,'needs_mysql':True,'database_mode':'managed','database':'pqs_ruoyi_full','db_user':'pqs_ruoyi_full','needs_redis':True,'redis':'7.4','database_init_file':'sql/ry_20260417.sql'})
p=request('projects/'+p['id'],'PUT',p);plan=request('projects/'+p['id']+'/plan');assert not plan['blocked'],plan['blocked']
print('Workspace detected:',len(p['detected']['workspace']['frontends']),'frontends; selected',Path(p['frontend_path']).name,flush=True)
task=request('projects/'+p['id']+'/start','POST',{'approval':plan['approval']});print('Task',task['id'],flush=True)
previous=''
for _ in range(1200):
 detail=request('tasks/'+task['id']);t=detail['task'];last=(detail['output'].strip().splitlines() or ['等待输出'])[-1]
 if last!=previous:print(last[-250:],flush=True);previous=last
 if t['status']!='running':
  assert t['status']=='success',(t.get('error'),detail['output'][-4500:]);break
 time.sleep(3)
else:raise TimeoutError('Workspace startup')
results=[]
def record(name,detail=''):results.append({'test':name,'status':'passed','detail':detail});print('PASS',name,flush=True)
record('Backend and multiple frontend workspace detection')
php=next(r for r in request('runtimes') if r['component']=='php' and 'full-v1' in r['bin'])
composer=next(r for r in request('runtimes') if r['component']=='composer')
check=subprocess.run([php['bin'],composer['bin'],'check-platform-reqs'],cwd=backend,text=True,capture_output=True)
assert check.returncode==0,check.stdout+check.stderr;record('Real Composer platform requirements including GD, iconv, ZIP and zlib')
for port,path in [(p['port'],'/captchaImage'),(p['frontend_port'],p['frontend_proxy']+'/captchaImage')]:
 with client.open(f'http://127.0.0.1:{port}{path}',timeout=25) as response:data=json.load(response)
 assert data.get('code')==200 and data.get('img'),str(data)[:200]
record('GD captcha endpoint through PHP-FPM and frontend API proxy')
with client.open(f'http://127.0.0.1:{p["frontend_port"]}/',timeout=25) as response:html=response.read().decode()
assert '/@vite/client' in html and 'src/main' in html;record('Actual Vite frontend HTML served')
query=request('connections/'+p['id']+'/query','POST',{'sql':'SHOW TABLES'})
assert len(query['rows'])>=20,len(query['rows']);record('Empty database SQL initialization and ThinkPHP schema upgrade',str(len(query['rows']))+' tables')
Path('.pqs-test/workspace-under-test.json').write_text(json.dumps({'id':p['id'],'frontend_port':p['frontend_port'],'backend_port':p['port']}))
# Browser validation can run before this process stops the workspace.
Path('docs/workspace-acceptance-results.json').write_text(json.dumps({'results':results,'frontend_port':p['frontend_port'],'backend_port':p['port'],'note':'Real isolated RuoYi source copy; Windows runtime installation not covered'},ensure_ascii=False,indent=2)+'\n')
print('Workspace remains running for browser verification; stop it using the panel after testing.',flush=True)
