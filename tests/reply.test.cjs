'use strict';
const {test}=require('node:test'),assert=require('node:assert/strict');
const fs=require('node:fs'),path=require('node:path');
const {classifyReply}=require('node:vm').runInNewContext(fs.readFileSync(path.resolve(__dirname,'../src/ui/reply.js'),'utf8')+'\n({classifyReply})');
for(const [name,text,stage] of [
  ['EN rejection','We are moving forward with other candidates.','rejected'],
  ['EN not selected','You were not selected.','rejected'],
  ['EN unable to proceed','We are unable to proceed.','rejected'],
  ['EN discontinued','We decided not to continue.','rejected'],
  ['EN assessment','Please complete your assessment.','interview'],
  ['EN online assessment','Your online assessment is ready.','interview'],
  ['EN coding challenge','Please finish the coding challenge.','interview'],
  ['EN assessment link','Visit https://www.hackerrank.com/test/example.','interview'],
  ['EN Codility link','Visit https://app.codility.com/test/example.','interview'],
  ['EN invitation','Can we schedule a call?','interview'],
  ['EN phone screen','Your phone screen is scheduled.','interview'],
  ['EN technical interview','Your technical interview is confirmed.','interview'],
  ['EN next round','Welcome to the next round.','interview'],
  ['EN onsite','We invite you onsite for the final round.','interview'],
  ['EN offer','We are pleased to offer you the role.','offer'],
  ['EN extended offer','We would like to extend an offer.','offer'],
  ['EN offer letter','Attached is your offer letter.','offer'],
  ['DE rejection','Leider müssen wir Ihnen absagen.','rejected'],
  ['DE other candidates','Wir haben uns für andere Kandidaten entschieden.','rejected'],
  ['DE not considered','Wir können Ihre Bewerbung nicht weiter berücksichtigen.','rejected'],
  ['DE interview','Wir laden Sie zum Vorstellungsgespräch ein.','interview'],
  ['DE call','Wir laden Sie zu einem Gespräch ein.','interview'],
  ['DE assessment','Bitte bearbeiten Sie den Eignungstest.','interview'],
  ['DE offer','Wir bieten Ihnen die Stelle an.','offer'],
  ['DE contract','Anbei Ihr Vertragsangebot.','offer'],
  ['case and whitespace','PLEASED\n TO   OFFER you the role.','offer'],
  ['DE combining umlaut','Ein Vorstellungsgespra\u0308ch ist geplant.','interview'],
  ['specific negative wins','We will not be moving forward.','rejected'],
  ['curly apostrophe',"We won’t be moving forward.",'rejected'],
  ['EN another candidate','We are moving forward with another candidate.','rejected'],
  ['EN move forward with others','We have decided to move forward with other candidates.','rejected'],
  ['EN not to move forward','We have decided not to move forward with your application.','rejected'],
  ['EN interview offered','We are pleased to offer you an interview for the role.','interview'],
  ['DE another candidate','Leider müssen wir Ihnen mitteilen, dass wir uns für einen anderen Kandidaten entschieden haben.','rejected'],
  ['DE leider absagen','Wir müssen Ihnen leider absagen.','rejected'],
  ['DE nicht berücksichtigt','Ihre Bewerbung konnte leider nicht berücksichtigt werden.','rejected'],
  ['DE filled elsewhere','Die Stelle ist bereits anderweitig besetzt.','rejected'],
  ['DE shortlist','Sie sind leider nicht in die engere Auswahl gekommen.','rejected'],
  ['DE negated interview','Leider können wir Sie nicht zu einem Vorstellungsgespräch einladen.','rejected'],
  ['DE negated conversation','Wir können Sie leider nicht zu einem persönlichen Gespräch einladen.','rejected'],
  ['DE Bewerbungsgespräch','Wir laden Sie zu einem Bewerbungsgespräch ein.','interview'],
  ['DE personal conversation','Wir möchten Sie zu einem persönlichen Gespräch einladen.','interview'],
  ['DE first conversation','Wir freuen uns, Sie zu einem ersten Gespräch einzuladen.','interview'],
  ['DE offer phrasing','Wir freuen uns, Ihnen die Stelle anbieten zu können.','offer'],
  ['DE contract enclosed','Anbei erhalten Sie Ihren Arbeitsvertrag.','offer']
])test(name,()=>assert.equal(classifyReply(text).stage,stage));
for(const [name,text,reason] of [
  ['two opposite signals','We are moving forward with other candidates. Can we schedule a call?','conflict'],
  ['offer and rejection','Here is an offer letter, but you were not selected.','conflict'],
  ['DE conflicting signals','Vorstellungsgespräch. Leider müssen wir Ihnen absagen.','conflict'],
  ['longest phrase does not hide a separate signal','Leider können wir Sie nicht zu einem Vorstellungsgespräch einladen. Für die zweite Stelle laden wir Sie zum Vorstellungsgespräch ein.','conflict'],
  ['receipt is not a stage change',"We've received your application.",'unknown'],
  ['"moving forward" alone is no signal','Moving forward, we will keep your CV on file for future roles.','unknown'],
  ['word boundaries','onsites and unabsagebar','unknown'],
  ['empty input','','unknown'],
  ['oversize email asks for manual choice','x'.repeat(50001)+' offer letter','too_long']
])test(name,()=>{const result=classifyReply(text);assert.equal(result.stage,null);assert.equal(result.reason,reason);});
for(const current of ['offer','hired','rejected','no_response','withdrawn'])test('already-final '+current+' needs a decision',()=>{
  const result=classifyReply('Please schedule a call.',current);assert.equal(result.stage,null);assert.equal(result.reason,'final');
});
test('an offer blocks a contrary rejection',()=>assert.equal(classifyReply('We are moving forward with other candidates.','offer').reason,'final'));
test('a matching outcome is not a conflict',()=>assert.equal(classifyReply('You were not selected.','rejected').stage,'rejected'));
test('independent calls retain no reply',()=>{classifyReply('Your offer letter.');assert.equal(classifyReply('Thank you.').stage,null);});
