'use strict';
// English signals adapted from https://github.com/MadsLorentzen/ai-job-search @0f6480d (MIT).
// German phrases are original. Classification retains no text and performs no I/O.
const replyRules=[
  // Bare "moving forward" is no signal: rejections say "moving forward with another candidate"
  // and "Moving forward, we will keep your CV". Negated invitations outrank the invitation inside them.
  ['rejected',[
    'moving forward with other candidates','move forward with other candidates','with another candidate',
    'not selected','unable to proceed','decided not to continue','not to move forward',
    'not moving forward','will not be moving forward',"won't be moving forward",
    'andere kandidaten entschieden','anderen kandidaten entschieden','andere kandidatin entschieden',
    'andere bewerber entschieden','anderen bewerber entschieden','andere bewerberin entschieden','andere person entschieden',
    'ihnen absagen','ihnen leider absagen','nicht weiter berücksichtigen','nicht berücksichtigen',
    'nicht weiter berücksichtigt','nicht berücksichtigt','anderweitig besetzt','nicht in die engere auswahl',
    'nicht zu einem vorstellungsgespräch','nicht zum vorstellungsgespräch','nicht zu einem bewerbungsgespräch',
    'nicht zu einem persönlichen gespräch','nicht zu einem gespräch','absage'
  ]],
  ['interview',[
    'online assessment','coding challenge','complete your assessment','hackerrank.com','codility.com',
    'schedule a call','phone screen','technical interview','next round','onsite','final round',
    'pleased to offer you an interview',
    'vorstellungsgespräch','bewerbungsgespräch','kennenlerngespräch','telefoninterview','laden sie zu einem gespräch ein',
    'persönlichen gespräch','gespräch einladen','gespräch einzuladen','online-assessment','eignungstest','nächste runde'
  ]],
  ['offer',[
    'pleased to offer','extend an offer','offer letter',
    'wir bieten ihnen die stelle an','die stelle anbieten','die position anbieten',
    'stellenangebot unterbreiten','arbeitsvertrag anbieten','ihren arbeitsvertrag','vertragsangebot'
  ]]
].flatMap(([stage,phrases])=>phrases.map(phrase=>({stage,phrase})))
  .sort((a,b)=>b.phrase.length-a.phrase.length);

function classifyReply(text,currentStage='applied') {
  if(typeof text!=='string')return {stage:null,reason:'unknown'};
  if(text.length>50000)return {stage:null,reason:'too_long'};
  const normalized=text.normalize('NFC').toLowerCase().replace(/[’‘]/g,"'").replace(/\s+/g,' ');
  const matches=[],word=char=>/[\p{L}\p{N}_]/u.test(char||'');
  for(const {stage,phrase} of replyRules) {
    let start=normalized.indexOf(phrase);
    while(start!==-1) {
      const end=start+phrase.length;
      // Prefer the most specific phrase only where matches actually overlap.
      if(!word(normalized[start-1])&&!word(normalized[end])&&!matches.some(m=>start<m.end&&end>m.start))matches.push({start,end,stage});
      start=normalized.indexOf(phrase,start+1);
    }
  }
  const stages=[...new Set(matches.map(m=>m.stage))];
  if(stages.length>1)return {stage:null,reason:'conflict'};
  if(!stages.length)return {stage:null,reason:'unknown'};
  const stage=stages[0];
  if(['offer','hired','rejected','no_response','withdrawn'].includes(currentStage)&&currentStage!==stage)return {stage:null,reason:'final'};
  return {stage,reason:'match'};
}
