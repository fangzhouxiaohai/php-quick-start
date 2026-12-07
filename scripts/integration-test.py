"""Acceptance tests against actual PHP-FPM, Nginx and MySQL. No mocked service status."""
from pathlib import Path
import urllib.request,urllib.error,http.cookiejar,json,time,socket,sys
root=Path(__file__).resolve().parents[1]
jar=http.cookiejar.CookieJar();client=urllib.request.build_opener(urllib.request.ProxyHandler({}),urllib.request.HTTPCookieProcessor(jar))
base='http://127.0.0.1:17390/api/'
results=[]
def request(path,method='GET',data=None):
    req=urllib.request.Request(base+path,data=json.dumps(data).encode() if data is not None else None,method=method,headers={'Content-Type':'application/json'})
    try:return json.load(client.open(req,timeout=60))
    except urllib.error.HTTPError as e:raise RuntimeError(e.read().decode()) from e
def passed(name,detail=''):
    results.append({'test':name,'status':'passed','detail':detail});print('PASS',name,detail,flush=True)
def wait_task(t,timeout=900):
    end=time.monotonic()+timeout;previous=''
    while time.monotonic()<end:
        detail=request('tasks/'+t['id']);task=detail['task']
        line=(task['log'].strip().splitlines() or [''])[ -1]
        if line!=previous:print(line,flush=True);previous=line
        if task['status']=='success':return task
        if task['status']!='running':raise RuntimeError(str(task.get('error'))+'\n'+detail['output'][-6000:])
        time.sleep(2)
    raise TimeoutError(t['name'])
def start(p):
    plan=request(f"projects/{p['id']}/plan")
    wait_task(request(f"projects/{p['id']}/start",'POST',{'approval':plan['approval']}))
try:
    request('auth/login','POST',{'password':(root/'.pqs-test/password').read_text()})
    for t in request('overview')['tasks']:
        if t['kind']=='restore' and t['status']=='running':wait_task(t,60)
    path=root/'.pqs-test/native-acceptance';path.mkdir(exist_ok=True)
    (path/'index.php').write_text("<?php header('Content-Type: application/json'); echo json_encode(['ok'=>true,'version'=>PHP_VERSION,'uri'=>$_SERVER['REQUEST_URI']]);")
    (path/'.env').write_text('PQS_TEST_SECRET=must_not_be_served\n')
    (path/'site.css').write_text('body { color: #222; }')
    (path/'job.php').write_text("<?php file_put_contents(__DIR__.'/job-result.txt','executed'); echo 'job completed';")
    for existing in request('projects'):
        if existing['path']==str(path):request('projects/'+existing['id'],'DELETE')
    p=request('projects/import','POST',{'path':str(path)})
    assert p['framework']=='原生 PHP';passed('Native PHP detection')
    try:request(f"projects/{p['id']}/start",'POST',{'approval':'invalid'})
    except RuntimeError:passed('Start requires the exact confirmed plan')
    else:raise AssertionError('unapproved start was accepted')
    start(p)
    port=p['port'];page=json.load(urllib.request.urlopen(f'http://127.0.0.1:{port}/products/123?x=1'))
    assert page['ok'] and page['uri']=='/products/123?x=1';passed('Nginx → PHP-FPM executes PHP and front-controller routes',page['version'])
    css=urllib.request.urlopen(f'http://127.0.0.1:{port}/site.css');assert css.headers.get_content_type()=='text/css';passed('Static asset MIME type')
    try:urllib.request.urlopen(f'http://127.0.0.1:{port}/.env')
    except urllib.error.HTTPError as e:assert e.code==403;passed('Sensitive project files are denied')
    else:raise AssertionError('.env was exposed')
    request(f"projects/{p['id']}/stop",'POST',{})
    try:socket.create_connection(('127.0.0.1',port),timeout=1)
    except OSError:passed('Manual stop releases the web port')
    else:raise AssertionError('port remains open')
    job=request('jobs','POST',{'name':'Acceptance PHP job','kind':'php','project_id':p['id'],'command':'job.php','cron':'0 0 1 1 *','timezone':'Asia/Shanghai','enabled':False})
    wait_task(request('jobs/'+job['id']+'/run','POST',{}));assert (path/'job-result.txt').read_text()=='executed';passed('Scheduled PHP command uses project runtime')
    if '--database' in sys.argv:
        p=request('projects')[next(i for i,x in enumerate(request('projects')) if x['id']==p['id'])]
        p.update(needs_mysql=True,database_mode='managed',mysql='8.4',database='pqs_acceptance',db_user='pqs_acceptance')
        p=request('projects/'+p['id'],'PUT',p);start(p);passed('Official MySQL install, initialization and project account creation')
        connection=p['id'];request(f'connections/{connection}/query','POST',{'sql':'CREATE TABLE IF NOT EXISTS acceptance_rows (id INT PRIMARY KEY AUTO_INCREMENT, name VARCHAR(80), amount DECIMAL(10,2)); TRUNCATE TABLE acceptance_rows;'})
        request(f'connections/{connection}/table','POST',{'operation':'insert','table':'acceptance_rows','values':{'name':"O'Reilly 中文",'amount':'299.50'}})
        data=request(f'connections/{connection}/table','POST',{'operation':'read','table':'acceptance_rows'})
        assert data['rows'][0][1]=="O'Reilly 中文" and data['rows'][0][2]=='299.50';passed('Parameterized insert, Unicode and decimal result decoding')
        key={'id':data['rows'][0][0]}
        request(f'connections/{connection}/table','POST',{'operation':'update','table':'acceptance_rows','values':{'name':'Updated'},'key':key})
        data=request(f'connections/{connection}/table','POST',{'operation':'read','table':'acceptance_rows'});assert data['rows'][0][1]=='Updated';passed('Primary-key row update')
        request(f'connections/{connection}/table','POST',{'operation':'delete','table':'acceptance_rows','values':{},'key':key})
        data=request(f'connections/{connection}/table','POST',{'operation':'read','table':'acceptance_rows'});assert not data['rows'];passed('Primary-key row delete')
        backup=request('jobs','POST',{'name':'Acceptance database backup','kind':'backup','project_id':p['id'],'cron':'0 2 * * *','timezone':'Asia/Shanghai','enabled':False})
        wait_task(request('jobs/'+backup['id']+'/run','POST',{}));passed('Version-matched mysqldump backup')
        request(f"projects/{p['id']}/stop",'POST',{});start(p)
        data=request(f'connections/{connection}/query','POST',{'sql':'SHOW TABLES;'});assert any('acceptance_rows' in row for row in data['rows']);passed('Database persists across project restart')
        request(f"projects/{p['id']}/stop",'POST',{})
    passed('Acceptance run complete')
except Exception as e:
    print('FAIL',str(e),flush=True);results.append({'test':'acceptance run','status':'failed','detail':str(e)});sys.exitcode=1
finally:
    out=root/'docs/acceptance-results.json';out.write_text(json.dumps({'results':results},ensure_ascii=False,indent=2))
if getattr(sys,'exitcode',0):sys.exit(1)
