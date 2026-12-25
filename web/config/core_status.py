"""CORE-FN-002: authenticated, read-only local Rust status bridge."""
import json
import os
import subprocess
from pathlib import Path
from django.conf import settings
from django.contrib.admin.views.decorators import staff_member_required
from django.http import JsonResponse
from django.views.decorators.http import require_GET

@staff_member_required
@require_GET
def core_status(request):
    root = settings.BASE_DIR.parent / 'model_core'
    name = 'core_control.exe' if os.name == 'nt' else 'core_control'
    configured = os.getenv('MADAR_CORE_EXECUTABLE')
    executable = Path(configured).expanduser() if configured else root / 'target' / 'release' / name
    if not executable.is_absolute():
        executable = root / executable
    if not executable.is_file():
        return JsonResponse({'status': 'not_built'}, status=503)
    try:
        result = subprocess.run([str(executable), 'health'], cwd=root,
                                capture_output=True, text=True, timeout=5,
                                check=True, shell=False)
        data = json.loads(result.stdout)
        if not isinstance(data, dict) or data.get('protocol') != 1 or any(type(data.get(k)) is not bool for k in ('mysql', 'faiss')):
            raise ValueError('Invalid protocol')
        return JsonResponse(data, status=200 if data['mysql'] and data['faiss'] else 503)
    except (OSError, subprocess.SubprocessError, ValueError):
        return JsonResponse({'status': 'unavailable'}, status=503)
