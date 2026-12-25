const input = document.getElementById('message');
const conversation = document.getElementById('conversation');
conversation.scrollTop = conversation.scrollHeight;
document.querySelectorAll('[data-prompt]').forEach(button => button.addEventListener('click', () => {input.value = button.dataset.prompt; input.focus();}));
document.getElementById('composer').addEventListener('submit', () => {document.getElementById('send').disabled = true; document.getElementById('notice').textContent = 'Model is generating a response…';});
input.addEventListener('keydown', event => {if(event.key === 'Enter' && !event.shiftKey && !event.isComposing){event.preventDefault();document.getElementById('composer').requestSubmit();}});
