'use strict';
const pairingToken = location.hash.slice(1);
history.replaceState(null, '', '/pair');
document.getElementById('pair-form').onsubmit = async event => {
  event.preventDefault();
  const button=event.currentTarget.querySelector('button'), status=document.getElementById('pair-status');
  button.disabled=true;
  try {
    const response=await fetch('/api/phone-pair',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({token:pairingToken,name:document.getElementById('phone-name').value})});
    if(!response.ok)throw Error(await response.text());
    localStorage.setItem('joblane-phone', (await response.json()).proof);
    location.replace('/applications');
  }catch(error){status.textContent=error.message;button.disabled=false;}
};
