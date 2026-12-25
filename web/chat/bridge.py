import json
import os
import subprocess
from pathlib import Path
from django.conf import settings

def ask_core(message):
    root = settings.BASE_DIR.parent / 'model_core'
    name = 'core_control.exe' if os.name == 'nt' else 'core_control'
    executable = Path(os.getenv('MADAR_CORE_EXECUTABLE') or root / 'target' / 'release' / name)
    if not executable.is_absolute():
        executable = root / executable
    try:
        result = subprocess.run([str(executable), 'chat'], input=message,
            encoding='utf-8', capture_output=True, cwd=root, timeout=100,
            check=True, shell=False)
        data = json.loads(result.stdout)
        if not isinstance(data, dict) or data.get('protocol') != 1:
            raise ValueError('protocol')
        if isinstance(data.get('reply'), str) and data['reply'].strip():
            return data['reply'], None
        if data.get('error') == 'model_not_configured':
            return None, 'Local model is not configured.'
    except (OSError, subprocess.SubprocessError, ValueError):
        pass
    return None, 'Core or GGUF runtime unavailable. Start the supervisor and load a model from Model Control.'

def list_models():
    root = settings.BASE_DIR.parent / 'model_core'
    name = 'core_control.exe' if os.name == 'nt' else 'core_control'
    executable = Path(os.getenv('MADAR_CORE_EXECUTABLE') or root / 'target' / 'release' / name)
    if not executable.is_absolute():
        executable = root / executable
    try:
        result = subprocess.run([str(executable), 'models'], encoding='utf-8',
            capture_output=True, cwd=root, timeout=5, check=True, shell=False)
        data = json.loads(result.stdout)
        if data.get('protocol') == 1 and isinstance(data.get('models'), list):
            return data['models']
    except (OSError, subprocess.SubprocessError, ValueError, AttributeError):
        pass
    return []

def conversation(user, action, message=None):
    root = settings.BASE_DIR.parent / 'model_core'
    executable = Path(os.getenv('MADAR_CORE_EXECUTABLE') or root / 'target' / 'release' / ('core_control.exe' if os.name == 'nt' else 'core_control'))
    if not executable.is_absolute():
        executable = root / executable
    try:
        result = subprocess.run([str(executable), 'conversation'], input=json.dumps({'user':user,'action':action,'message':message}), encoding='utf-8', capture_output=True, cwd=root, timeout=110, check=True, shell=False)
        data = json.loads(result.stdout)
        if isinstance(data, dict) and data.get('protocol') == 1:
            return data
    except (OSError, subprocess.SubprocessError, ValueError):
        pass
    return {'error':'conversation_unavailable'}
