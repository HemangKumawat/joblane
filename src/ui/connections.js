'use strict';
// Existing workspace styles and session flow; credentials never enter storage or URLs.
const connectionView = location.pathname;
function showConnectionView() {
  const terminal = connectionView === '/workspace-terminal', settings = connectionView === '/settings', applications = connectionView === '/applications', privacy=connectionView==='/privacy', discover=connectionView==='/find-jobs';
  document.querySelector('.intro').hidden = terminal || settings || applications || privacy || discover;
  document.querySelector('.layout').hidden = terminal || settings || applications || privacy || discover;
  $('terminal-panel').hidden = !terminal; $('settings-panel').hidden = !settings;
  for (const link of document.querySelectorAll('.workspace-nav a')) {
    if (link.getAttribute('href') === connectionView) link.setAttribute('aria-current', 'page');
  }
}
showConnectionView();
$('check-updates').onclick = async () => {
  $('check-updates').disabled = true; $('update-status').textContent = 'Checking GitHub…';
  $('update-command').hidden = true; $('update-command').textContent = '';
  try {
    const result = await api('/api/update-check', 'POST', {});
    $('update-status').textContent = result.message;
    if (result.command) { $('update-command').textContent = result.command; $('update-command').hidden = false; }
  } catch (error) { $('update-status').textContent = error.message; }
  finally { $('check-updates').disabled = false; }
};
async function loadKeys() {
  const result = await api('/api/keys');
  $('connected-keys').replaceChildren(); $('ai-provider').replaceChildren();
  if (!result.keys.length) $('connected-keys').textContent = 'No API key connected yet.';
  for (const key of result.keys) {
    const row = document.createElement('div'); row.className = 'connected-key';
    const text = document.createElement('p'); text.textContent = `${key.provider} · ••••${key.last4} · ${key.model}`;
    const option = document.createElement('option'); option.value = key.provider; option.textContent = key.provider;
    $('ai-provider').append(option);
    const remove = document.createElement('button'); remove.className = 'quiet'; remove.textContent = `Delete ${key.provider} key`;
    remove.onclick = async () => {
      try { await api('/api/keys/' + key.provider, 'DELETE'); $('ai-result').textContent = 'Key deleted. App requests can no longer use it.'; await loadKeys(); }
      catch (e) { notice(e.message); }
    };
    row.append(text, remove); $('connected-keys').append(row);
  }
}
$('key-form').onsubmit = async event => {
  event.preventDefault(); $('save-key').disabled = true; notice('');
  const key = $('api-key').value; $('api-key').value = '';
  try {
    if (!localMode && !key.startsWith('test-mock-')) throw new Error('Use a synthetic test-mock- key in this TEST worker. Real keys belong in your separate VM.');
    await api('/api/keys/' + $('key-provider').value, 'POST', {key, model: $('key-model').value, paid_service_confirmed: $('paid-confirmed').checked});
    await loadKeys(); $('ai-result').textContent = 'Key saved encrypted.';
  } catch (e) { notice(e.message); } finally { $('save-key').disabled = false; }
};
$('ai-form').onsubmit = async event => {
  event.preventDefault(); $('ask-ai').disabled = true; $('ai-result').textContent = 'Request running…'; notice('');
  try { const result = await api('/api/ai', 'POST', {provider: $('ai-provider').value, prompt: 'Confirm this connection with a short response.'}); $('ai-result').textContent = result.text; }
  catch (e) { $('ai-result').textContent = e.message; }
  finally { $('ask-ai').disabled = false; }
};
$('stop-ai').onclick = () => api('/api/ai/stop', 'POST', {}).catch(e => notice(e.message));
$('open-terminal').onclick = () => {
  $('terminal-frame').src = '/terminal/'; $('terminal-frame').hidden = false;
  $('open-terminal').hidden = true; $('close-terminal').hidden = false; $('terminal-frame').focus();
};
$('close-terminal').onclick = () => {
  $('terminal-frame').removeAttribute('src'); $('terminal-frame').hidden = true;
  $('open-terminal').hidden = false; $('close-terminal').hidden = true; $('open-terminal').focus();
};
document.addEventListener('joblane-signin', () => { if (connectionView === '/settings') loadKeys().catch(e => notice(e.message)); });
document.addEventListener('joblane-signout', () => {
  $('close-terminal').onclick(); $('api-key').value='';
  $('connected-keys').replaceChildren(); $('ai-provider').replaceChildren(); $('ai-result').textContent='';
});
