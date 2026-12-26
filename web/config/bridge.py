"""Fixed local core commands. Never expose stderr or deployment secrets."""
import json
import os
import subprocess
from pathlib import Path
from django.conf import settings


def invoke(*args, payload=None, timeout=15):
    root = settings.BASE_DIR.parent / 'model_core'
    name = 'core_control.exe' if os.name == 'nt' else 'core_control'
    executable = Path(os.getenv('MADAR_CORE_EXECUTABLE') or root / 'target' / 'release' / name)
    if not executable.is_absolute():
        executable = root / executable
    if not executable.is_file():
        return {'error': 'core_not_built'}
    if isinstance(payload, dict):
        payload = json.dumps(payload).encode()
    try:
        result = subprocess.run([str(executable), *args], input=payload,
                                capture_output=True, cwd=root, timeout=timeout, shell=False)
        if result.returncode:
            if result.returncode & 0xffffffff == 0xc0000135:
                return {'error': 'native_library_missing'}
            return {'error': 'core_command_failed'}
        data = json.loads(result.stdout)
        if isinstance(data, dict) and data.get('protocol') == 1:
            return data
    except subprocess.TimeoutExpired:
        return {'error': 'core_timeout'}
    except OSError:
        return {'error': 'core_start_failed'}
    except ValueError:
        pass
    return {'error': 'invalid_core_response'}
