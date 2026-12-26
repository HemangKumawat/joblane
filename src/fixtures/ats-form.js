'use strict';
const form=document.querySelector('#application'), kind=form.dataset.kind;
let ready=false, solved=kind!=='personio';
window.vendorSolved=()=>{solved=true;document.querySelector('#submit').disabled=false;document.querySelector('#check-message').textContent='Check completed. Resume in Joblane, then review and Send.';};
window.vendorExpired=()=>{solved=false;document.querySelector('#submit').disabled=true;};
document.querySelector('#ready').onclick=()=>{
  ready=true;document.querySelector('#ready').hidden=true;
  if(kind==='personio') {
    document.querySelector('#gate').hidden=false;
    const script=document.createElement('script');script.src='https://challenges.cloudflare.com/turnstile/v0/api.js';document.head.append(script);
  }else document.querySelector('#submit').disabled=false;
};
form.onsubmit=async event=>{
  event.preventDefault();if(!ready||!solved)return;
  const file=document.querySelector('#cv').files[0];
  const cv_base64=await new Promise((resolve,reject)=>{const r=new FileReader();r.onload=()=>resolve(r.result.split(',')[1]);r.onerror=reject;r.readAsDataURL(file);});
  const fields=Object.fromEntries(['name','email','phone','cover','answers'].map(k=>[k,document.getElementById(k).value]));
  const response=await fetch('/ats/submit/'+kind,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({...fields,run:new URL(location.href).searchParams.get('run'),filename:file.name,cv_base64,turnstile:document.querySelector('[name="cf-turnstile-response"]')?.value})});
  if(!response.ok){document.querySelector('#check-message').textContent='Fixture rejected the application';return;}
  const receipt=await response.json();form.hidden=true;
  const box=document.querySelector('#confirmation');box.hidden=false;
  const heading=document.createElement('h1');heading.dataset.confirmation='';heading.textContent=receipt.confirmation;
  const message=document.createElement('p');message.textContent='Owned synthetic receipt. No real job application.';
  box.append(heading,message);
};
