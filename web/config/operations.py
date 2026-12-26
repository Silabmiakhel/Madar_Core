"""Staff workspace for the Rust core. Access checks and presentation only."""
import json

from django.contrib.admin.views.decorators import staff_member_required
from django.core.exceptions import PermissionDenied
from django.http import Http404, HttpResponseBadRequest
from django.shortcuts import render
from django.views.decorators.http import require_http_methods

from .bridge import invoke


PAGES = {
    'answers': ('Questions & answers', 'overview', {'draft', 'approve', 'revoke'}),
    'verification': ('Answer verification', 'overview', {'verify', 'similar_questions'}),
    'evaluation': ('Evaluation & calibration', 'history', {'calibrate'}),
    'experience': ('Validated experience', 'library', {'distill'}),
    'experiments': ('Evidence experiments', 'history', {'experiment'}),
    'reasoning': ('Reasoning & synthesis', 'history', {'synthesis', 'contradiction'}),
    'resources': ('Hardware & runtime', 'overview', set()),
    'provenance': ('Source governance', 'library', {'source_check', 'invalidate_book_skills'}),
    'memory': ('Persistent memory', 'library', set()),
    'skills': ('Skills & lifecycle', 'library', {'skill_lifecycle', 'skill_feedback'}),
    'discovery': ('Cross-book discovery', 'history', {'discovery'}),
    'diagnostics': ('Diagnostics', 'overview', set()),
    'optimization': ('Cost & risk', 'history', {'compare'}),
    'benchmarks': ('Benchmarks', 'history', {'benchmark'}),
    'datasets': ('Training datasets', 'evolution', {'weekly_books', 'nightly_experience'}),
    'evolution': ('Model versions', 'evolution', {'register_version', 'evaluate_version', 'promote_version'}),
}


def navigation(request):
    return {'core_pages': [(key, title) for key, (title, _, _) in PAGES.items()]}


def core_request(user, action, **fields):
    return invoke('core-ops', payload={**fields, 'operator': user.pk, 'action': action}, timeout=100)


@staff_member_required(login_url='login')
@require_http_methods(['GET', 'POST'])
def operations(request, page):
    if page not in PAGES:
        raise Http404
    if not request.user.is_superuser:
        raise PermissionDenied
    title, read_action, actions = PAGES[page]
    operator = request.user
    result = {}
    if request.method == 'POST':
        action = request.POST.get('action')
        if action not in actions:
            return HttpResponseBadRequest('Unsupported operation')
        fields = {name: value for name, value in request.POST.items()
                  if name not in {'csrfmiddlewaretoken', 'action', 'operator'}}
        fields['entries'] = request.POST.getlist('entries')
        for name in ('experiment_approved', 'teacher_authorized', 'validation_approved',
                     'kb_evidence_verified', 'persist', 'export_approved', 'succeeded'):
            if name in fields:
                fields[name] = fields[name] == 'yes'
        result = core_request(operator, action, **fields)
    overview = core_request(operator, 'overview')
    status = overview if read_action == 'overview' else core_request(operator, read_action)
    book = request.GET.get('book', '')
    passages = core_request(operator, 'passages', book=book) if page in ('answers', 'verification') and book else {}
    data = status.get('data', {})
    report = result.get('data')
    return render(request, 'operations.html', {
        'section': 'core', 'page': page, 'title': title,
        'overview': overview.get('data', {}), 'status': data,
        'book': book, 'passages': passages.get('data', []),
        'error': result.get('error') or overview.get('error') or status.get('error') or passages.get('error'),
        'report': json.dumps(report, indent=2, ensure_ascii=False) if report is not None else '',
        'details': json.dumps(data, indent=2, ensure_ascii=False),
    })
