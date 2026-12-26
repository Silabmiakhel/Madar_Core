"""Run the existing Django workspace and its two local Rust services."""
import os
import socket
import subprocess
import sys
import time
from pathlib import Path
import secrets
from dotenv import load_dotenv

ROOT=Path(__file__).resolve().parent
os.chdir(ROOT)
load_dotenv(ROOT/'.env')
os.environ.setdefault('MADAR_CONTROL_TOKEN',secrets.token_hex(32))
os.environ.setdefault('DJANGO_SETTINGS_MODULE','config.settings')
sys.path.insert(0,str(ROOT/'web'))


def main():
    import django
    django.setup()
    from django.conf import settings
    from config.bridge import invoke
    from model_control.bridge import control
    core=ROOT/'model_core'
    exe=core / (os.getenv('MADAR_CORE_EXECUTABLE') or 'target/release/core_control.exe')
    for port in (8030,18082,18081):
        with socket.socket() as sock:
            if sock.connect_ex(('127.0.0.1',port))==0:
                raise SystemExit(f'Port {port} is already in use.')
    status=invoke('health')
    if not (status.get('mysql') and status.get('faiss')):
        raise SystemExit('Check MySQL, Rust build and native DLLs.')
    if 'books' not in invoke('kb-list'):
        raise SystemExit('Knowledge schema unavailable. See README.md.')
    state=ROOT/'state'
    state.mkdir(exist_ok=True)
    stop=state/'stop'
    stop.unlink(missing_ok=True)
    children=[]
    try:
        for name in ('supervisor','kb-worker','web'):
            command=[str(exe),name] if name!='web' else [
                sys.executable,'web/manage.py','runserver','127.0.0.1:8030','--insecure','--noreload']
            with (state/(name+'.log')).open('a') as log:
                children.append(subprocess.Popen(command,cwd=ROOT if name=='web' else core,
                    stdout=log,stderr=subprocess.STDOUT,creationflags=getattr(subprocess,'CREATE_NO_WINDOW',0)))
        print('MADAR Home http://127.0.0.1:8030/  |  Ctrl+C to stop',flush=True)
        while not stop.exists():
            if any(child.poll() is not None for child in children):
                raise SystemExit('A service exited. Inspect state/*.log.')
            time.sleep(1)
    except KeyboardInterrupt:
        pass
    finally:
        if children and children[0].poll() is None:
            control('unload')
        for child in reversed(children):
            if child.poll() is None:
                if os.name=='nt':
                    subprocess.run(['taskkill','/PID',str(child.pid),'/T','/F'],capture_output=True)
                else:
                    child.terminate()
        stop.unlink(missing_ok=True)


if __name__=='__main__':
    main()
