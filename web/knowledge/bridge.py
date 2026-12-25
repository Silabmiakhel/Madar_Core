import json
import os
import subprocess
from pathlib import Path
from django.conf import settings

def registry():
    root = settings.BASE_DIR.parent / 'model_core'
    executable = Path(os.getenv('MADAR_CORE_EXECUTABLE') or root / 'target' / 'release' / ('core_control.exe' if os.name == 'nt' else 'core_control'))
    if not executable.is_absolute():
        executable = root / executable
    try:
        result = subprocess.run([str(executable), 'kb-list'], encoding='utf-8', capture_output=True, cwd=root, timeout=15, check=True, shell=False)
        data = json.loads(result.stdout)
        if isinstance(data, dict) and data.get('protocol') == 1 and isinstance(data.get('books'), list):
            return data
    except (OSError, subprocess.SubprocessError, ValueError):
        pass
    return {'error': 'kb_registry_unavailable'}
