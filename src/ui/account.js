'use strict';
if (location.pathname === '/privacy') {
  $('privacy-notice').hidden = false;
  $('account-panel').hidden = false;
  fetch('/api/privacy').then(r => r.json()).then(value => {
    $('privacy-text').replaceChildren(...Object.entries(value).map(([title, text]) => {
      const section = document.createElement('section'), heading = document.createElement('h2'), p = document.createElement('p');
      heading.textContent = title.replaceAll('_', ' '); p.textContent = text; section.append(heading, p); return section;
    }));
  }).catch(e => notice(e.message));
}
$('revoke-sessions').onclick = async () => {
  try { await api('/api/account/revoke', 'POST', {}); location.reload(); } catch (e) { notice(e.message); }
};
$('password-form').onsubmit = async event => {
  event.preventDefault();
  const current = $('current-password').value, password = $('new-password').value;
  $('current-password').value = $('new-password').value = '';
  try { await api('/api/account/password', 'POST', {current, password}); location.reload(); } catch (e) { notice(e.message); }
};
$('delete-account-form').onsubmit = async event => {
  event.preventDefault();
  if ($('delete-confirm').value !== 'DELETE') return;
  try { await api('/api/account', 'DELETE'); location.reload(); } catch (e) { notice(e.message); }
};
