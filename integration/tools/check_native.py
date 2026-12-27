#!/usr/bin/env python3
"""Check the native CLI only inside a disposable Xvnc session created by benchmark_desktop."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time


def run(binary, check_recovery=True):
    binary = Path(binary).resolve(strict=True)
    if os.environ.get('SERVER_IME_ISOLATED') != '1' or not os.environ.get('DISPLAY'):
        raise RuntimeError('Requires an isolated Xvnc test session')
    with tempfile.TemporaryDirectory() as tmp:
        p = Path(tmp)
        env = dict(os.environ, SERVER_IME_DATA=str(p/'data'), SERVER_IME_CONFIG=str(p/'settings.json'))
        cmd = [binary, '--state-dir', p/'state']

        def call(*args, fail=False):
            proc = subprocess.run([*cmd, *args], env=env, capture_output=True, timeout=50)
            if fail:
                assert proc.returncode, args
                return
            if proc.returncode:
                raise RuntimeError((args, proc.stderr.decode(errors='replace')))
            return json.loads(proc.stdout)
        try:
            info = call('start', '--managed-ibus')
            assert info['state'] == 'running' and info['runtime'] == 'rust'
            call('start', '--managed-ibus', fail=True)
            assert call('status')['pid'] == info['pid']
            view = call('config', 'get')
            assert not view['settings']['input']['learning']
            settings = view['settings']
            settings['input'].update(page_size=7, learning=True)
            proposed = p/'new.json'
            proposed.write_text(json.dumps(settings))
            changed = call('config', 'apply', proposed)
            assert changed['revision'] > view['revision'] and changed['settings']['input']['page_size']==7
            assert call('learning-status')['enabled']
            settings['input']['page_size']=15
            proposed.write_text(json.dumps(settings))
            call('config','apply',proposed,fail=True)
            assert call('config','get')['settings']['input']['page_size']==7
            call('lexicon','phrase','add','你好','ni\'hao','--count','77')
            assert call('reload-lexicon')['entries'] >= 1
            assert call('settings')['opened']
            time.sleep(.25)
            assert call('status')['children']['service']==info['children']['service']
            if check_recovery:
                # The PID is the just-created service, not an existing personal session.
                worker = info['children']['service']
                assert Path(f'/proc/{worker}/exe').resolve() == binary
                assert str(p/'state').encode() in Path(f'/proc/{worker}/cmdline').read_bytes().split(b'\0')
                os.kill(worker, signal.SIGTERM)
                for _ in range(100):
                    time.sleep(.1)
                    status = call('status')
                    if status['state']=='running' and status['children']['service']!=worker:
                        break
                assert status['restarts']['service']==1 and status['state']=='running',status
                assert call('config','get')['settings']['input']['page_size']==7
            assert not call('config','reset')['settings']['input']['learning']
            assert not call('learning-status')['enabled']
        finally:
            result=call('stop')
            for log in (p/'state').glob('*.log'):
                text=log.read_text(errors='replace')
                if any(x in text for x in ('CRITICAL','panicked','assertion failed')):
                    raise RuntimeError((log.name,text[-1500:]))
        assert result['state']=='stopped',result
        print('OK: startup, duplicate rejection, live config, persistence, learning, lexicon, settings, recovery, shutdown')


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == '--session':
        run(sys.argv[2])
    elif len(sys.argv) == 2:
        from benchmark_desktop import PYTHON, isolated_session
        os.umask(0o077)
        binary = Path(sys.argv[1]).resolve(strict=True)
        with tempfile.TemporaryDirectory(prefix='ime-test-', dir='/tmp') as home:
            isolated_session(Path(home), '1', [*PYTHON, Path(__file__).resolve(), '--session', binary])
    else:
        raise SystemExit('Use check_native.py /path/to/bin/server-ime')
