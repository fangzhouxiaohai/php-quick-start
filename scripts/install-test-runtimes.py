from pathlib import Path
import urllib.request,urllib.error,http.cookiejar,json,time,sys
jar=http.cookiejar.CookieJar(); client=urllib.request.build_opener(urllib.request.ProxyHandler({}),urllib.request.HTTPCookieProcessor(jar))
base='http://127.0.0.1:17390/api/'
def request(path,method='GET',data=None):
    req=urllib.request.Request(base+path,data=json.dumps(data).encode() if data is not None else None,method=method,headers={'Content-Type':'application/json'})
    try:return json.load(client.open(req))
    except urllib.error.HTTPError as e:raise RuntimeError(e.read().decode()) from e
request('auth/login','POST',{'password':Path('.pqs-test/password').read_text()})
for component,version in [('php','8.4'),('nginx','stable')]:
    task=request('runtimes/install','POST',{'component':component,'version':version,'confirmed':True})
    print('Installing',component,version,'task',task['id'],flush=True)
    previous=''
    for _ in range(360):
        detail=request('tasks/'+task['id']);t=detail['task'];last=t['log'].strip().splitlines()[-1:] or ['Waiting']
        if last[0]!=previous:print(last[0],flush=True);previous=last[0]
        if t['status']!='running':
            if t['status']!='success':print(t.get('error'),detail['output'][-5000:],flush=True);sys.exit(1)
            print(component,'OK',flush=True);break
        time.sleep(5)
    else:raise TimeoutError(component)
