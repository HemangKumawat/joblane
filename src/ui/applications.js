'use strict';
if(location.pathname==='/applications') {
  $('applications-panel').hidden=false;
  // The same authenticated live viewer, page lease and input handling serve human checks.
  $('application-browser').append($('run-detail'));
  $('run-detail').querySelector('.fallback').hidden=true;
  let application=null, cv=null, dirty=false, last='', suggestions=null, polling=false, saving=false;
  let profile=null, profileGeneration=0;
  let rowSequence=0,replyCurrentStage=null;
  let drafting=false, factsKey='';
  const base=()=>'/api/applications/'+application.id;
  const showList=(id,values,empty)=>{const el=$(id);el.replaceChildren(...(values.length?values:[empty]).map(t=>{const li=document.createElement('li');li.textContent=t;return li;}));};
  const calendarDate=()=>{const date=new Date();return new Date(date-date.getTimezoneOffset()*60000).toISOString().slice(0,10);};
  const funnelStages=['applied','interview','offer','hired'];
  function showDrafts(value) {
    const tracking=value.tracking||{},drafts=tracking.drafts||[],sent=tracking.followup_sent||0,full=drafts.length>=4;
    const applied=tracking.applied_at!=null,previous=Math.max(tracking.applied_at??Infinity,...drafts.filter(d=>d.kind==='followup'&&d.sent_at!=null).map(d=>d.sent_at)),old=applied&&Date.now()/1000-previous>=10*86400;
    const interview=tracking.stage==='interview'||(tracking.stages||[]).some(event=>event.stage==='interview');
    $('application-drafts').hidden=!applied;
    $('draft-followup').disabled=drafting||!old||sent>=2||full;
    $('draft-thankyou').disabled=drafting||!interview||full;
    $('draft-status').textContent=`${sent} / 2 follow-ups marked sent · ${drafts.length} / 4 drafts saved.`+(!old?' Wait ten days after applying or marking the previous follow-up as sent.':'')+(!interview?' Record an interview stage to draft a thank-you.':'');
    $('draft-list').replaceChildren(...drafts.map(draft=>{
      const item=document.createElement('section'),title=document.createElement('h3'),text=document.createElement('pre'),copy=document.createElement('button');
      item.dataset.id=draft.id;title.textContent=(draft.kind==='followup'?'Follow-up':'Interview thank-you')+' · '+draft.language.toUpperCase()+(draft.sent_at?' · Marked sent':'');
      text.textContent=draft.text;copy.type='button';copy.className='quiet';copy.textContent='Copy text';
      copy.onclick=async()=>{try{await navigator.clipboard.writeText(draft.text);notice('Draft copied. Send it yourself when ready.');}catch(e){notice('Could not copy. Select the draft text and copy it yourself.');}};
      item.append(title,text,copy);
      if(draft.kind==='followup'&&!draft.sent_at&&sent<2){
        const button=document.createElement('button');button.type='button';button.className='mark-followup-sent';button.textContent='I sent this';
        button.onclick=async()=>{
          if(button.disabled)return;button.disabled=true;notice('');
          try{const updated=await api('/api/applications/'+value.id+'/tracking','POST',{followup_sent:true,draft_id:draft.id});if(application?.id===updated.id)await display(updated);}
          catch(e){notice(e.message);}finally{button.disabled=false;}
        };item.append(button);
      }
      return item;
    }));
  }
  function suggestReply() {
    replyCurrentStage=application?.tracking?.stage||'drafted';
    const result=classifyReply($('reply-text').value,replyCurrentStage);
    $('reply-stage').value=result.stage||'';
    $('reply-suggestion').textContent=result.stage?`Suggested stage: ${result.stage}. Review it, then click Apply.`:!$('reply-text').value.trim()?'Paste a reply to suggest a stage.':({
      conflict:'Decide yourself: this reply contains conflicting signals.',
      final:'Decide yourself: this reply conflicts with the current offer or final outcome.',
      unknown:'Decide yourself: no clear signal found. Choose a stage if you want to record one.',
      too_long:'Decide yourself: this reply is over 50,000 characters. Shorten it or choose a stage.'
    })[result.reason];
    $('apply-reply').disabled=!$('reply-stage').value||$('reply-fields').disabled;
  }
  function clearReply() {$('reply-form').reset();suggestReply();}
  $('reply-text').oninput=suggestReply;
  $('reply-stage').onchange=()=>{$('apply-reply').disabled=!$('reply-stage').value||$('reply-fields').disabled;};
  function quietDays(value) {
    const tracking=value.tracking;
    if(tracking?.applied_at==null||!['applied','interview'].includes(tracking.stage))return null;
    const latest=Math.max(tracking.applied_at,...[...(tracking.stages||[]),...(tracking.notes||[])].map(item=>item.at));
    return Math.floor((Date.now()/1000-latest)/86400);
  }
  // Once applied, the posting deadline is history: show the date without urgency.
  function deadlineBadge(deadline,sent) {
    const badge=document.createElement('span'),days=sent?Infinity:Math.round((Date.parse(deadline)-Date.parse(calendarDate()))/86400000);
    badge.className='deadline-badge';badge.dataset.urgency=days<0?'past':days<=7?'soon':'future';
    badge.textContent=(days<0?'Deadline passed':days===0?'Due today':days<=7?`Due in ${days} day${days===1?'':'s'}`:'Deadline')+' · '+deadline;
    return badge;
  }
  // Adapted from https://github.com/MadsLorentzen/ai-job-search @0f6480d (MIT).
  function dashboard(values,quiet) {
    const sent=values.filter(v=>v.tracking?.applied_at!=null);
    const reached=sent.map(v=>Math.max(0,...[v.tracking.stage,...(v.tracking.stages||[]).map(item=>item.stage)].map(stage=>funnelStages.indexOf(stage))));
    for(const [index,stage] of funnelStages.entries())$('funnel-'+stage).textContent=reached.filter(rank=>rank>=index).length;
    const final=sent.filter(v=>['hired','rejected','no_response','withdrawn'].includes(v.tracking.stage));
    const rejected=final.filter(v=>['rejected','no_response'].includes(v.tracking.stage)).length;
    $('rejection-rate').textContent=final.length?`Rejection rate: ${Math.round(100*rejected/final.length)}% (${rejected} / ${final.length} final outcomes)`:'Rejection rate: — (no final outcomes)';
    $('quiet-count').textContent=quiet.length;
    $('quiet-applications').replaceChildren(...quiet.map(value=>{
      const row=document.createElement('div'),label=document.createElement('p'),button=document.createElement('button');
      row.className='quiet-application';row.dataset.id=value.id;
      label.textContent=`${value.input.filename} · ${quietDays(value)} days quiet · ${value.input.job_url}`;
      button.type='button';button.className='quiet';button.textContent='Mark no response';
      button.onclick=async()=>{
        if(button.disabled)return;button.disabled=true;notice('');
        try {
          const path='/api/applications/'+value.id,current=await api(path),days=quietDays(current);
          if(days===null||days<60)throw Error('This application changed. Review its latest stage and notes.');
          if(!confirm(`Mark ${current.input.filename} (${current.input.job_url}) as no response after ${days} days quiet?`))return;
          const updated=await api(path+'/tracking','POST',{stage:'no_response'});
          if(application?.id===updated.id)await display(updated);
        }catch(e){notice(e.message);}finally{button.disabled=false;await listApplications().catch(e=>notice(e.message));}
      };
      row.append(label,button);return row;
    }));
    $('quiet-empty').hidden=quiet.length>0;
  }
  function changed(){dirty=true;$('approve-application').disabled=true;$('send-application').disabled=true;$('review-confirm').checked=false;}
  const answerRows=()=>Array.from($('application-answer-rows').children,row=>({question:row.querySelector('.answer-question').value,answer:row.querySelector('.answer-text').value,limit:row.querySelector('.answer-limit').value===''?null:Number(row.querySelector('.answer-limit').value)}));
  function updateAnswers() {
    const rows=answerRows();
    $('application-answers').readOnly=rows.length>0;
    if(rows.length)$('application-answers').value=rows.map(row=>row.question?row.question+'\n'+row.answer:row.answer).join('\n\n');
    $('add-answer-row').disabled=rows.length>=30;
    const bytes=new TextEncoder().encode($('application-answers').value).length;
    $('application-answer-bytes').textContent=bytes>4000?`Answers use ${bytes} bytes; limit is 4000 UTF-8 bytes. Shorten them before saving.`:`${bytes} / 4000 UTF-8 bytes`;
    return bytes;
  }
  function addAnswerRow(value={question:'',answer:'',limit:null}) {
    const row=document.createElement('fieldset'),legend=document.createElement('legend'),count=document.createElement('p'),remove=document.createElement('button');
    row.className='answer-row';legend.textContent='Question and answer';row.append(legend);
    for(const [key,label,tag] of [['question','Question · up to 300 characters','input'],['answer','Answer','textarea'],['limit','Character limit (optional)','input']]) {
      const wrapper=document.createElement('label'),field=document.createElement(tag);
      field.className=key==='answer'?'answer-text':'answer-'+key;field.value=value[key]??'';
      if(key==='limit'){field.type='number';field.min='0';field.max='4294967295';field.step='1';}
      wrapper.append(label,field);row.append(wrapper);
    }
    count.id='answer-count-'+(++rowSequence);count.className='answer-count muted';count.setAttribute('role','status');count.setAttribute('aria-live','polite');
    row.querySelector('.answer-text').setAttribute('aria-describedby',count.id);
    const recount=()=>{const length=Array.from(row.querySelector('.answer-text').value).length,raw=row.querySelector('.answer-limit').value,limit=raw===''?null:Number(raw);count.textContent=limit===null?`${length} characters`:`${length} / ${limit} characters`+(length>limit?`. Over limit by ${length-limit}; you can still continue.`:'');updateAnswers();};
    row.oninput=recount;remove.type='button';remove.className='quiet';remove.textContent='Remove question';
    remove.onclick=()=>{row.remove();if(!answerRows().length)$('application-answers').value='';updateAnswers();changed();};
    row.append(count,remove);$('application-answer-rows').append(row);recount();
  }
  function restoreAnswerRows(rows=[]) {
    const text=$('application-answers').value;
    $('application-answer-rows').replaceChildren();
    for(const row of rows)addAnswerRow(row);
    if(!rows.length)$('application-answers').value=text;
    updateAnswers();
  }
  $('application-answers').oninput=updateAnswers;
  $('add-answer-row').onclick=()=>{if(answerRows().length>=30)return;addAnswerRow({question:'',answer:answerRows().length?'':$('application-answers').value,limit:null});changed();};
  $('application-form').addEventListener('input',changed);
  for(const button of document.querySelectorAll('.fixture-link')) button.onclick=()=>{$('application-job').value=`${fixtureOrigin}/posting/${button.dataset.kind}`;changed();};
  // Lines New derives from structured profile fields; Save to My facts strips them so they never duplicate into typed facts.
  function profileLines(value) {
    const permit=value.work_permit, answers=[];
    if(permit.country)answers.push('Work-permit country: '+permit.country);
    if(permit.authorized_to_work!=='unspecified')answers.push('Authorized to work: '+permit.authorized_to_work);
    if(permit.requires_sponsorship!=='unspecified')answers.push('Requires employer sponsorship: '+permit.requires_sponsorship);
    if(permit.eu_citizen!=='unspecified')answers.push('EU citizen: '+permit.eu_citizen);
    return {languages:value.languages.map(v=>'Language: '+v.language+(v.level==='native'?' (native)':' (CEFR '+v.level+')')),answers};
  }
  function reset() {
    application=cv=suggestions=null;dirty=false;last='';$('application-form').reset();$('check-cv').textContent='Check CV and job →';
    clearReply();
    for(const id of ['ats-report','application-actions','application-browser','application-review','application-receipt','tailor-comparison','application-tracking','application-applied-form','application-hired','application-drafts'])$(id).hidden=true;
    $('draft-list').replaceChildren();$('draft-provider').value='';
    $('check-cv').disabled=false;for(const id of ['application-applied-form','tracking-note-form'])$(id).reset();
    disconnect().catch(e=>notice(e.message));
    if(profile) {
      for(const field of ['name','email','phone'])$('application-'+field).value=profile.fields[field];
      const {languages,answers}=profileLines(profile);
      $('application-facts').value=[profile.confirmed_facts,...languages,...answers].filter(Boolean).join('\n');
      $('application-answers').value=answers.join('\n');
    }
    restoreAnswerRows();$('application-facts-status').textContent='';
  }
  async function loadProfile() {
    const epoch=profileGeneration, value=await api('/api/profile');
    if(epoch!==profileGeneration||$('workspace').hidden)return false;
    profile=value;
    for(const field of ['name','email','phone'])$('profile-'+field).value=value.fields[field];
    $('profile-facts').value=value.confirmed_facts;
    $('profile-languages').value=value.languages.map(v=>v.language+': '+v.level).join('\n');
    $('profile-country').value=value.work_permit.country;
    $('profile-authorized').value=value.work_permit.authorized_to_work;
    $('profile-sponsorship').value=value.work_permit.requires_sponsorship;
    $('profile-eu-citizen').value=value.work_permit.eu_citizen;
    $('profile-confirm').checked=value.synthetic_only;
    $('profile-consent-text').textContent=localMode?'I confirm these details and want them saved on this device.':'I confirm these invented details for the multi-account preview.';
    $('profile-status').textContent='Profile loaded.';
    return true;
  }
  $('new-application').onclick=reset;
  async function saveMyFacts(facts,current,epoch) {
    const {languages,answers}=profileLines(current),derived=new Set([...languages,...answers]);
    const saved=await api('/api/profile','PUT',{...current,confirmed_facts:facts.split('\n').filter(line=>!derived.has(line)).join('\n'),synthetic_only:localMode?current.synthetic_only:true});
    if(epoch===profileGeneration&&!$('workspace').hidden){profile=saved;$('profile-facts').value=saved.confirmed_facts;}
  }
  async function loadTerminalFacts() {
    // A bad inbox file is reported in this panel, not the shared notice the 900 ms poll would keep overwriting.
    const epoch=profileGeneration,value=await api('/api/terminal/facts').catch(e=>({lines:[],error:e.message}));
    if(epoch!==profileGeneration||$('workspace').hidden)return;
    const key=JSON.stringify([value.lines,value.error,profile?.confirmed_facts]);if(key===factsKey)return;factsKey=key;
    if(value.error){$('terminal-facts-status').textContent=value.error;$('terminal-facts-list').replaceChildren();return;}
    const confirmed=new Set((profile?.confirmed_facts||'').split('\n'));
    const lines=value.lines.filter(line=>!confirmed.has(line));
    $('terminal-facts-status').textContent=lines.length?`${lines.length} proposed fact(s). Review before adding.`:'No proposed facts.';
    $('terminal-facts-list').replaceChildren(...lines.map(line=>{
      const row=document.createElement('p'),text=document.createElement('span'),button=document.createElement('button');
      text.textContent=line;button.type='button';button.className='quiet';button.textContent='Add to My facts';
      button.onclick=async()=>{
        if(button.disabled)return;button.disabled=true;notice('');
        try{
          const current=await api('/api/profile');if(epoch!==profileGeneration||$('workspace').hidden)return;
          const facts=current.confirmed_facts.split('\n').includes(line)?current.confirmed_facts:[current.confirmed_facts,line].filter(Boolean).join('\n');
          await saveMyFacts(facts,current,epoch);await loadTerminalFacts();
        }catch(e){notice(e.message);}finally{button.disabled=false;}
      };
      row.append(text,' ',button);return row;
    }));
  }
  $('save-application-facts').onclick=async()=>{
    const button=$('save-application-facts');if(button.disabled)return;button.disabled=true;notice('');
    const epoch=profileGeneration,facts=$('application-facts').value;
    try {
      if(!$('synthetic-consent').checked)throw Error('Confirm the application consent before saving to My facts.');
      const current=await api('/api/profile');
      if(epoch!==profileGeneration||$('workspace').hidden)return;
      // ponytail: strip only exact derived lines from the current profile.
      await saveMyFacts(facts,current,epoch);
      if(epoch===profileGeneration&&!$('workspace').hidden)$('application-facts-status').textContent='Saved to My facts.';
    }catch(e){notice(e.message);}finally{button.disabled=false;}
  };
  $('profile-form').onsubmit=async event=>{
    event.preventDefault();const button=$('save-profile');if(button.disabled)return;button.disabled=true;notice('');
    const epoch=profileGeneration;
    try {
      const languages=$('profile-languages').value.split('\n').map(s=>s.trim()).filter(Boolean).map(line=>{
        const match=line.match(/^(.+):\s*(A1|A2|B1|B2|C1|C2|native)$/i);
        if(!match)throw Error('Use one language and CEFR level (or native) per line, for example English: C2.');
        const level=match[2].toUpperCase();
        return {language:match[1].trim(),level:level==='NATIVE'?'native':level};
      });
      const input={fields:Object.fromEntries(['name','email','phone'].map(k=>[k,$('profile-'+k).value])),confirmed_facts:$('profile-facts').value,languages,work_permit:{country:$('profile-country').value,authorized_to_work:$('profile-authorized').value,requires_sponsorship:$('profile-sponsorship').value,eu_citizen:$('profile-eu-citizen').value},synthetic_only:$('profile-confirm').checked};
      const saved=await api('/api/profile','PUT',input);
      if(epoch===profileGeneration&&!$('workspace').hidden){profile=saved;$('profile-status').textContent='Saved. Choose New to use these facts.';}
    }catch(e){notice(e.message);}finally{button.disabled=false;}
  };
  async function selectApplication(value) {
    application=value;cv=null;dirty=false;last='';suggestions=null;$('tailor-comparison').hidden=true;$('review-confirm').checked=false;
    clearReply();
    $('draft-provider').value='';
    for(const id of ['application-applied-form','tracking-note-form'])$(id).reset();
    for(const [id,key] of [['application-job','job_url'],['application-job-text','job_text'],['application-cover','cover'],['application-answers','answers'],['application-facts','confirmed_facts']])$(id).value=value.input[key]||'';
    restoreAnswerRows(value.input.answer_rows);$('application-facts-status').textContent='';
    for(const field of ['name','email','phone'])$('application-'+field).value=value.input.fields[field];
    $('synthetic-consent').checked=true;$('application-cv').value='';$('check-cv').textContent='Save edits and check again →';
    await display(value);
  }
  async function display(value) {
    application=value;
    const key=value.id+'|'+value.hash+'|'+value.status+'|'+JSON.stringify(value.browser?.check_cleared)+'|'+JSON.stringify(value.tracking)+'|'+(Date.now()/1000-Math.max(value.tracking?.applied_at??Infinity,...(value.tracking?.drafts||[]).filter(d=>d.kind==='followup'&&d.sent_at!=null).map(d=>d.sent_at))>=10*86400);
    if(last===key)return;last=key;
    $('ats-report').hidden=false;$('application-actions').hidden=false;
    const r=value.report;
    $('ats-explanation').textContent=`${r.readability.toUpperCase()} · ${r.pages} page(s). ${r.explanation}`;
    $('ats-fields').replaceChildren(...Object.entries(r.fields).flatMap(([k,v])=>{const dt=document.createElement('dt'),dd=document.createElement('dd');dt.textContent=k;dd.textContent=Array.isArray(v)?v.join(' · ')||'Not detected':v||'Not detected';return[dt,dd];}));
    $('ats-structured').textContent=`${r.structured.status.toUpperCase()}: ${r.structured.explanation}`;
    $('ats-warning').textContent=r.untrusted_job_warning||'';
    const host=value.host_check||'';
    $('ats-host-check').hidden=!host;
    $('ats-host-check').textContent=host==='owned'?'Owned test fixture':host.startsWith('known:')?'Known ATS: '+host.slice(6):host?'Unverified host':'';
    showList('ats-fixes',r.fix_first,'No immediate format fixes detected. Review the extracted text.');
    showList('ats-layout',r.layout,'No obvious layout problem detected. Check the reading order below.');
    showList('ats-advisories',r.advisories||[],'No additional layout or date advisories detected.');
    $('ats-fit').hidden=!r.fit;
    $('ats-fit-checks').replaceChildren(...['language','work_permit'].flatMap(kind=>(r.fit?.[kind]||[]).map(check=>{
      const li=document.createElement('li'),label=document.createElement('strong'),evidence=document.createElement('p');
      label.textContent=(kind==='language'?'Language':'Work permit')+' · '+check.status;
      li.append(label,document.createTextNode(' — '+check.explanation));
      if(check.quote){const quote=document.createElement('q');quote.textContent=check.quote;evidence.append('Posting: ',quote);}else evidence.textContent='Posting evidence: not stated.';
      li.append(evidence);return li;
    })));
    const words=r.keywords;
    const missing=Array.isArray(words.in_facts_not_cv)&&Array.isArray(words.truly_missing)
      ?`In confirmed facts but missing from CV: ${words.in_facts_not_cv.join(', ')||'none'}. Missing from CV and confirmed facts: ${words.truly_missing.join(', ')||'none'}.`
      :`Missing: ${words.missing.join(', ')||'none'}.`;
    $('ats-keywords').textContent=words.coverage===null?'No job words compared. Paste the job text above, then save and check again.':`Found in CV: ${words.matched.join(', ')||'none'}. ${missing}`;
    $('ats-text').textContent=r.text||'No usable text layer.';$('ats-posting').textContent=value.posting||'No automated fetch: use the supplied job text and your native browser.';
    $('application-permission').textContent=value.permission.evidence;
    $('application-pack').href=base()+'/documents/pack';$('application-native').href=value.input.job_url;
    $('application-state').textContent='Status: '+value.status+(dirty?' · unsaved edits clear approval':'');
    const applied=value.tracking?.applied_at!=null, attempted=value.attempted_at!=null;
    $('check-cv').disabled=applied||attempted;
    $('application-applied-form').hidden=value.permission.allowed||!!value.run||applied||attempted;
    const today=calendarDate();
    if(!$('application-applied-date').value)$('application-applied-date').value=today;
    $('application-applied-date').max=today;
    $('application-tracking').hidden=!applied&&!attempted;
    const tracking=value.tracking||{},stage=tracking.stage||(attempted?'applied':'drafted');
    showDrafts(value);
    if(replyCurrentStage!==stage)suggestReply();
    const appliedAt=tracking.applied_at??value.attempted_at;
    $('tracking-summary').textContent=`Stage: ${stage.replaceAll('_',' ')}${appliedAt!=null?' · Applied: '+new Date(appliedAt*1000).toISOString().slice(0,10):''}`;
    $('tracking-stage').value=stage;
    $('tracking-deadline').value=tracking.deadline||'';
    $('application-hired').hidden=stage!=='hired'||!$('application-hired').querySelector('a');
    $('save-tracking-stage').disabled=stage==='drafted';
    // The applied event and its note carry the entered date as UTC midnight: show that date, not a local time.
    const history=item=>(item.at===tracking.applied_at?new Date(item.at*1000).toISOString().slice(0,10):new Date(item.at*1000).toLocaleString('en-GB'))+' · ';
    showList('tracking-stages',(tracking.stages||[]).map(item=>history(item)+item.stage.replaceAll('_',' ')),'No stage changes recorded.');
    showList('tracking-notes',(tracking.notes||[]).map(item=>history(item)+item.text),'No notes yet.');
    $('fill-application').hidden=applied||!value.permission.allowed||!!value.run||r.readability!=='readable';
    $('fill-application').disabled=dirty;
    const review=['review','approved'].includes(value.status), sent=['submitted','submitted-unconfirmed'].includes(value.status);
    $('application-review').hidden=!review;$('application-receipt').hidden=!sent;
    $('approve-application').disabled=dirty||!review;$('send-application').disabled=dirty||value.status!=='approved';
    $('review-cv').href=base()+'/documents/cv';$('review-cover').href=base()+'/documents/cover';
    $('application-exact').textContent=JSON.stringify({job:value.input.job_url,filename:value.input.filename,fields:value.input.fields,cover:value.input.cover,answers:value.input.answers,approval_hash:value.hash,cv_sha256:value.cv_hash,cover_sha256:value.cover_hash,answers_sha256:value.answers_hash},null,2);
    const preview=$('application-preview');
    if(preview.src.startsWith('blob:'))URL.revokeObjectURL(preview.src);
    if(review){const image=await fetch(base()+'/preview');if(!image.ok)throw Error('Preview unavailable');preview.src=URL.createObjectURL(await image.blob());}else preview.removeAttribute('src');
    $('application-browser').hidden=!value.browser||sent;
    if(value.browser){await choose(value.browser);render(value.browser);}
    if(sent) {
      $('application-outcome').textContent=value.status==='submitted'?'Test application received.':'Confirmation uncertain. Do not resend.';
      const at=value.receipt.browser?.finished_at||(value.receipt.attempted_at*1000);
      $('application-time').textContent=new Date(at).toLocaleString('en-GB',{dateStyle:'medium',timeStyle:'long'});
      $('application-receipt-text').textContent=JSON.stringify(value.receipt,null,2);
      $('application-confirmation').hidden=!value.receipt.screenshot;$('application-confirmation').href=value.receipt.screenshot||'#';$('download-receipt').href=base()+'/documents/receipt';
    }
  }
  async function listApplications() {
    if(polling||saving||$('workspace').hidden)return;polling=true;
    try {
      const values=await api('/api/applications');
      const quiet=values.filter(v=>{const days=quietDays(v);return days!==null&&days>=60;});
      const key=values.map(v=>v.id+v.hash+v.status+JSON.stringify(v.tracking)).join('|')+'|'+calendarDate()+'|'+quiet.map(v=>v.id+quietDays(v)).join('|');
      if($('applications-list').dataset.key!==key){
        $('applications-list').dataset.key=key;dashboard(values,quiet);
        $('applications-list').replaceChildren(...values.map(v=>{
          const b=document.createElement('button'),title=document.createElement('strong'),status=document.createElement('small');
          b.className='run-item';b.dataset.id=v.id;title.textContent=v.input.filename;
          status.textContent=v.status+' · '+(v.permission.allowed?'Owned test':'Manual')+(v.tracking?.applied_at!=null?' · '+v.tracking.stage.replaceAll('_',' '):'');b.append(title,status);
          if(v.tracking?.deadline)b.append(document.createElement('br'),deadlineBadge(v.tracking.deadline,v.tracking.applied_at!=null));
          b.onclick=()=>selectApplication(v).catch(e=>notice(e.message));return b;
        }));
      }
      const current=values.find(v=>v.id===application?.id);if(current)await display(current);
      await loadTerminalFacts();
    } finally {polling=false;}
  }
  async function encoded(file) {
    if(file.size>2_000_000)throw Error('PDF limit is 2 MB.');
    return new Promise((resolve,reject)=>{const r=new FileReader();r.onload=()=>resolve(r.result.split(',')[1]);r.onerror=()=>reject(Error('Could not read the file'));r.readAsDataURL(file);});
  }
  $('application-form').onsubmit=async event=>{
    event.preventDefault();if(saving)return;saving=true;$('check-cv').disabled=true;notice('');
    try {
      if(updateAnswers()>4000)throw Error($('application-answer-bytes').textContent);
      if(answerRows().some(row=>Array.from(row.question).length>300))throw Error('Each question is limited to 300 characters.');
      const file=$('application-cv').files[0];let filename=file?.name||application?.input.filename;
      if(file)cv=await encoded(file);
      else if(application&&!cv){const response=await fetch(base()+'/documents/cv');if(!response.ok)throw Error('CV download failed');cv=await encoded(new File([await response.blob()],filename));}
      if(!cv)throw Error(localMode?'Choose a CV PDF first.':'Choose a synthetic CV PDF first.');
      const fields=Object.fromEntries(['name','email','phone'].map(k=>[k,$('application-'+k).value]));
      const input={filename,cv_base64:cv,job_url:$('application-job').value,job_text:$('application-job-text').value,fields,cover:$('application-cover').value,answers:$('application-answers').value,answer_rows:answerRows(),confirmed_facts:$('application-facts').value,synthetic_only:$('synthetic-consent').checked};
      const value=await api(application?base():'/api/applications',application?'PUT':'POST',input);await selectApplication(value);
    }catch(e){notice(e.message);}finally{saving=false;$('check-cv').disabled=false;await listApplications().catch(e=>notice(e.message));}
  };
  function action(id,fn){$(id).onclick=async()=>{const button=$(id);if(button.disabled)return;button.disabled=true;notice('');try{await fn();}catch(e){notice(e.message);}finally{button.disabled=false;last='';await listApplications().catch(e=>notice(e.message));}};}
  function trackingForm(id,endpoint,input) {
    $(id).onsubmit=async event=>{
      event.preventDefault();const button=$(id).querySelector('button');if(button.disabled)return;button.disabled=true;notice('');
      const selected=application.id;
      if(id==='reply-form')$('reply-fields').disabled=true;
      try {
        if(endpoint==='/applied'&&dirty)throw Error('Save your document edits before marking this application as applied.');
        const value=await api('/api/applications/'+selected+endpoint,'POST',input());
        if(application?.id===selected){if(id==='application-applied-form'||id==='tracking-note-form')$(id).reset();if(id==='reply-form')clearReply();await display(value);}
      }catch(e){notice(e.message);}finally{button.disabled=false;if(id==='reply-form'){$('reply-fields').disabled=false;button.disabled=!$('reply-stage').value;}}
    };
  }
  trackingForm('application-applied-form','/applied',()=>({date:$('application-applied-date').value,...($('application-applied-note').value?{note:$('application-applied-note').value}:{})}));
  trackingForm('tracking-stage-form','/tracking',()=>({stage:$('tracking-stage').value}));
  trackingForm('tracking-note-form','/tracking',()=>({note:$('tracking-note').value}));
  trackingForm('tracking-deadline-form','/tracking',()=>({deadline:$('tracking-deadline').value}));
  trackingForm('reply-form','/tracking',()=>({stage:$('reply-stage').value,...($('reply-note').value?{note:$('reply-note').value}:{})}));
  action('fill-application',async()=>{if(dirty)throw Error('Save your edits first.');await display(await api(base()+'/fill','POST',{}));});
  action('approve-application',async()=>{if(dirty||!$('review-confirm').checked)throw Error('Review the exact files and answers and tick the confirmation first.');await display(await api(base()+'/approve','POST',{hash:application.hash}));});
  action('send-application',async()=>{if(dirty)throw Error('Save and review your edits first.');await display(await api(base()+'/send','POST',{hash:application.hash}));});
  action('tailor-application',async()=>{suggestions=await api(base()+'/tailor','POST',{provider:$('tailor-provider').value});for(const field of ['original-cv','suggested-cv','original-cover','suggested-cover'])$('tailor-'+field).textContent=suggestions[field.replaceAll('-','_')];$('tailor-comparison').hidden=false;});
  for(const kind of ['followup','thankyou'])$('draft-'+kind).onclick=async()=>{
    if(drafting||$('draft-'+kind).disabled)return;
    const selected=application.id,provider=$('draft-provider').value;drafting=true;showDrafts(application);notice('');
    try{const value=await api('/api/applications/'+selected+'/draft','POST',{kind,...(provider?{provider}:{})});if(application?.id===selected)await display(value);}
    catch(e){notice(e.message);}finally{drafting=false;if(application)showDrafts(application);}
  };
  $('use-suggested-cover').onclick=()=>{$('application-cover').value=suggestions.suggested_cover;changed();$('application-cover').focus();};
  action('prepare-terminal',async()=>{if(dirty)throw Error('Save your document edits before preparing terminal context.');const value=await api(base()+'/terminal','POST',{});notice('Ready in Terminal: '+value.path);});
  action('delete-application',async()=>{await api(base(),'DELETE');reset();});
  document.addEventListener('joblane-signin',()=>{const saved=sessionStorage.getItem('joblane-saved-job');sessionStorage.removeItem('joblane-saved-job');loadProfile().then(async loaded=>{
    if(!loaded||application||dirty)return;
    reset();
    if(!localMode||!saved)return;
    const epoch=profileGeneration,job=await api('/api/saved-jobs/'+encodeURIComponent(saved));
    if(epoch!==profileGeneration||$('workspace').hidden||application||dirty)return;
    const url=new URL(job.url);url.hash='';
    $('application-job').value=url.href;$('application-job-text').value=job.description;
    changed();$('application-job').focus();
  }).catch(e=>notice(e.message));listApplications().catch(e=>notice(e.message));});
  document.addEventListener('joblane-signout',()=>{profileGeneration++;profile=null;factsKey='';$('terminal-facts-list').replaceChildren();$('terminal-facts-status').textContent='No proposed facts.';$('profile-form').reset();$('profile-status').textContent='';reset();$('applications-list').replaceChildren();$('applications-list').dataset.key='';dashboard([],[]);});
  setInterval(()=>listApplications().catch(e=>notice(e.message)),900);
}
