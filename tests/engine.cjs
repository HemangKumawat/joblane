// External development driver for the shipped Rust PDF/ATS implementation.
const {spawnSync}=require('node:child_process'),path=require('node:path');
const root=path.resolve(__dirname,'..');
function inspect(input){
  const result=spawnSync(root+'/var/target/debug/joblane',['--inspect-pdf'],{input:JSON.stringify(input),encoding:'utf8',timeout:20000,env:{...process.env,TOKIO_WORKER_THREADS:'2'}});
  if(result.status!==0)throw Error(result.stderr||String(result.error));return JSON.parse(result.stdout);
}
module.exports={inspect,report:(pages,job_text,confirmed_facts='')=>inspect({pages,job_text,confirmed_facts}).report,normalize:s=>inspect({normalize:s}).normalized};
