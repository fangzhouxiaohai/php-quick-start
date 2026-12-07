"""Start an isolated local test panel. Password is saved privately, never printed."""
from pathlib import Path
import subprocess, secrets, os
root=Path(__file__).resolve().parents[1]
work=root/'.pqs-test'
work.mkdir(exist_ok=True)
key=work/'password'
if not key.exists():
    key.write_text(secrets.token_urlsafe(24))
    key.chmod(0o600)
    subprocess.run([str(root/'target/debug/pqs-server'),'--data-dir',str(work/'data'),'--init-admin'],input=key.read_text(),text=True,check=True)
os.environ['PQS_PROJECT_ROOT']=str(work)
os.execv(str(root/'target/debug/pqs-server'),['pqs-server','--data-dir',str(work/'data'),'--static-dir',str(root/'dist'),'--bind','127.0.0.1:17390'])
