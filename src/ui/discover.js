'use strict';
let discoveryEnabled = false, discoveryGeneration = 0, savedGeneration = 0;
const discoveryOff = 'Job search is off. Turn it on in Settings.';
function discoveryRow(job, saved = false) {
  const row = document.createElement('article'); row.className = 'card'; row.dataset.jobKey = job.job_key;
  if (saved) row.dataset.id = job.id;
  const heading = document.createElement('h2');
  if (job.url) {
    const link = document.createElement('a'); link.href = job.url; link.target = '_blank'; link.rel = 'noopener noreferrer'; link.textContent = job.title;
    heading.append(link);
  } else { heading.textContent = job.title; }
  row.append(heading);
  const posted = job.posted_at ? new Date(job.posted_at) : null;
  const validDate = posted && !Number.isNaN(posted.getTime());
  const date = validDate ? posted.toLocaleDateString('en-GB', {timeZone:'Europe/Berlin',year:'numeric',month:'short',day:'numeric'}) : 'date not stated';
  const texts = ['Company: ' + (job.company || 'company not stated'), 'Location: ' + (job.location || 'location not stated'), 'Posted: ' + date];
  if (saved) {
    texts.push('Status: ' + job.status);
    if (Date.now() - (validDate ? posted.getTime() : job.saved_at * 1000) > 30 * 86400000) texts.push('More than 30 days old');
  }
  for (const text of texts) { const p = document.createElement('p'); p.textContent = text; row.append(p); }
  function action(label, run) {
    const button = document.createElement('button'); button.type = 'button'; button.textContent = label;
    button.onclick = async () => {
      button.disabled = true;
      try { await run(); } catch (e) { $('saved-jobs-status').textContent = e.message; }
      finally { button.disabled = false; }
    };
    row.append(button); return button;
  }
  if (!saved) {
    action('Save job', async () => {
      await api('/api/saved-jobs', 'POST', job);
      await savedJobs();
      $('saved-jobs-status').textContent = 'Job saved.';
    });
  } else {
    const label = document.createElement('label'), status = document.createElement('select');
    label.textContent = 'Job status';
    for (const value of ['new','applied','expired']) { const option = document.createElement('option'); option.value = option.textContent = value; status.append(option); }
    status.value = job.status; label.append(status); row.append(label);
    action('Update status', async () => { await api('/api/saved-jobs/' + job.id + '/status', 'POST', {status:status.value}); await savedJobs(); });
    action('Start application', async () => { sessionStorage.setItem('joblane-saved-job', job.id); location.assign('/applications'); }).disabled = !job.url;
    action('Delete saved job', async () => { await api('/api/saved-jobs/' + job.id, 'DELETE'); await savedJobs(); });
  }
  return row;
}
async function savedJobs() {
  // Own counter: a search must not drop this refresh; the newest refresh wins.
  const generation = ++savedGeneration, jobs = await api('/api/saved-jobs');
  if (generation !== savedGeneration || $('workspace').hidden) return;
  $('saved-jobs').replaceChildren(...jobs.map(job => discoveryRow(job, true)));
  $('saved-jobs-status').textContent = jobs.length ? `${jobs.length} / 200 saved jobs.` : 'No saved jobs yet.';
}
function discoverySetting(enabled) {
  discoveryEnabled = enabled;
  $('discovery-enabled').checked = enabled;
  $('discovery-enabled').disabled = false;
  $('discover-submit').disabled = !enabled;
  $('discover-words').disabled = !enabled;
  $('discover-status').textContent = enabled ? 'Enter words to find open jobs.' : discoveryOff;
}
document.addEventListener('joblane-signin', async () => {
  $('discover-nav').hidden = !localMode;
  $('discovery-settings').hidden = !localMode;
  $('discover-panel').hidden = !localMode || location.pathname !== '/find-jobs';
  if (!localMode || !['/settings', '/find-jobs'].includes(location.pathname)) return;
  const generation = ++discoveryGeneration;
  if (location.pathname === '/find-jobs') savedJobs().catch(e => { $('saved-jobs-status').textContent = e.message; });
  try {
    const result = await api('/api/discover/settings');
    if (generation === discoveryGeneration) discoverySetting(result.enabled);
  } catch (e) {
    if (generation !== discoveryGeneration) return;
    discoverySetting(false);
    $('discovery-setting-status').textContent = $('discover-status').textContent = e.message;
  }
});
$('discovery-enabled').onchange = async () => {
  const checkbox = $('discovery-enabled'); checkbox.disabled = true;
  try {
    const result = await api('/api/discover/settings', 'POST', {enabled:checkbox.checked});
    discoverySetting(result.enabled);
    $('discovery-setting-status').textContent = result.enabled ? 'Job search is on.' : discoveryOff;
  } catch (e) {
    checkbox.checked = discoveryEnabled;
    $('discovery-setting-status').textContent = e.message;
  } finally { checkbox.disabled = false; }
};
$('discover-form').onsubmit = async event => {
  event.preventDefault();
  if (!discoveryEnabled) { $('discover-status').textContent = discoveryOff; return; }
  const generation = ++discoveryGeneration;
  $('discover-submit').disabled = true;
  $('discover-results').replaceChildren();
  $('discover-status').textContent = 'Searching freehire.me…';
  try {
    const result = await api('/api/discover/search?q=' + encodeURIComponent($('discover-words').value.trim()));
    if (generation !== discoveryGeneration) return;
    const rows = result.data.map(job => discoveryRow(job));
    $('discover-results').replaceChildren(...rows);
    $('discover-status').textContent = rows.length ? `Showing ${rows.length} of ${result.meta.total} jobs.${result.meta.total > rows.length ? ' Narrow your search words to see other matches.' : ''}` : 'No results for these words';
  } catch (e) {
    if (generation === discoveryGeneration) $('discover-status').textContent = e.message;
  } finally {
    if (generation === discoveryGeneration) $('discover-submit').disabled = !discoveryEnabled;
  }
};
document.addEventListener('joblane-signout', () => {
  discoveryGeneration++; savedGeneration++;
  discoverySetting(false);
  $('discover-words').value = '';
  $('discover-results').replaceChildren();
  $('saved-jobs').replaceChildren();
  $('saved-jobs-status').textContent = '';
  sessionStorage.removeItem('joblane-saved-job');
  $('discovery-setting-status').textContent = '';
});
