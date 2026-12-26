const input = document.getElementById('message');
const conversation = document.getElementById('conversation');
const composer = document.getElementById('composer');
const send = document.getElementById('send');
conversation.scrollTop = conversation.scrollHeight;
document.querySelectorAll('[data-prompt]').forEach(button => button.addEventListener('click', () => {input.value = button.dataset.prompt; input.focus();}));
composer.addEventListener('submit', event => {
    if (event.submitter?.value === 'select_model') {
        document.getElementById('notice').textContent = 'Updating the shared local model…';
    } else {
        send.disabled = true;
        document.getElementById('notice').textContent = 'Model is generating a response…';
    }
});
input.addEventListener('keydown', event => {if(event.key === 'Enter' && !event.shiftKey && !event.isComposing){event.preventDefault();composer.requestSubmit(send);}});
