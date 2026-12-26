from django.contrib.admin.views.decorators import staff_member_required
from django.shortcuts import render, redirect
from django.views.decorators.http import require_http_methods
from .bridge import conversation, list_models
from model_control.bridge import control


def _select_model(runtime, models, name):
    """Use the existing single-model supervisor; never load an unlisted file."""
    if not name or not any(model.get('name') == name for model in models):
        return {'error': 'Select a local model.'}
    if runtime.get('error'):
        return runtime
    if runtime.get('model') == name:
        return runtime  # Ready or starting; no unnecessary reload.
    if runtime.get('model'):
        result = control('unload', model=runtime['model'])
        if result.get('error'):
            return result
    return control('load', model=name)


@staff_member_required(login_url='login')
@require_http_methods(['GET', 'POST'])
def chat_page(request):
    user = request.user.pk
    runtime = control('status')
    models = list_models()
    context = {'section': 'chat', 'runtime': runtime, 'models': models,
               'selected_model': runtime.get('model')}
    if request.method == 'POST':
        action = request.POST.get('action')
        if action == 'clear':
            result = conversation(user, 'clear')
        else:
            message = request.POST.get('message', '').strip()
            context['message'] = message[:1200]
            selected = request.POST.get('model')
            if selected is not None:
                context['selected_model'] = selected
            if action == 'select_model':
                result = _select_model(runtime, models, selected)
                context['runtime'] = control('status') if result.get('error') else result
            elif selected is not None and not any(m.get('name') == selected for m in models):
                result = {'error': 'Select a local model.'}
            elif selected is not None and (runtime.get('model') != selected or runtime.get('state') != 'ready'):
                result = {'error': 'Load the selected model and wait until it is ready before sending.'}
            elif not message or len(message) > 1200:
                result = {'error': 'Enter a message of 1–1200 characters.'}
            else:
                result = conversation(user, 'grounded', message)
        if result.get('error'):
            reasons = {
                'no_active_indexed_books': 'Enable an indexed book in Knowledge Base.',
                'no_matching_passages': 'No matching passage was found in the active books.',
                'insufficient_evidence': 'Related passages were found, but they do not answer this question.',
                'answer_truncated': 'The model reached its answer limit. Ask about one part of the topic at a time.',
                'runtime_busy': 'The model is processing another request. Try again when it finishes.',
                'missing_source_citation': 'The model did not cite a valid passage. Try a more specific question.',
                'knowledge_search_failed': 'Knowledge search failed. Check the book index in Knowledge Base.',
            }
            context['error'] = reasons.get(result['error'], result['error'])
        elif action != 'select_model':
            return redirect('model-chat')
    result = conversation(user, 'history')
    context['history'] = result.get('history', [])
    if result.get('error'):
        context.setdefault('error', result['error'])
    return render(request, 'chat/index.html', context)
