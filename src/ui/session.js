'use strict';
// Browser storage is scoped to the complete origin, including its port. Cookies are not.
{
  const fragment = new URLSearchParams(location.hash.slice(1)), value = fragment.get('local');
  if (value && /^[a-f0-9]{64}$/.test(value)) {
    sessionStorage.setItem('joblane-local', value);
    history.replaceState(null, '', location.pathname + location.search);
  }
  const original = window.fetch.bind(window);
  window.fetch = (input, options = {}) => {
    const url = new URL(input instanceof Request ? input.url : input, location.href);
    const token = sessionStorage.getItem('joblane-local');
    const phone = localStorage.getItem('joblane-phone');
    if ((token || phone) && url.origin === location.origin) {
      const headers = new Headers(options.headers || (input instanceof Request ? input.headers : undefined));
      if (token) headers.set('X-Joblane-Launch', token);
      if (phone) headers.set('X-Joblane-Phone-Proof', phone);
      options = {...options, headers, redirect:'error'};
    }
    return original(input, options);
  };
  document.addEventListener('click', async event => {
    const link = event.target.closest('a[href]');
    if (!link || !(sessionStorage.getItem('joblane-local') || localStorage.getItem('joblane-phone'))) return;
    const url = new URL(link.href);
    if (url.origin !== location.origin || !url.pathname.startsWith('/api/')) return;
    event.preventDefault();
    try {
      const response = await fetch(url);
      if (!response.ok) throw Error('Download failed. Reopen the app launch URL if access expired.');
      const blob = URL.createObjectURL(await response.blob()), download = document.createElement('a');
      download.href = blob; download.download = link.download || url.pathname.split('/').pop(); download.click();
      setTimeout(() => URL.revokeObjectURL(blob), 60000);
    } catch (error) { alert(error.message); }
  });
}
