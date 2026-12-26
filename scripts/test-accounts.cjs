'use strict';
const fs = require('node:fs/promises');
const { createHash } = require('node:crypto');
exports.environment = state => ({JOBLANE_MODE:'multi',JOBLANE_BIND:'127.0.0.1',JOBLANE_TEST_ACCOUNTS:'1',JOBLANE_SECRETS_DIR:'/tmp/joblane-test-secrets-'+createHash('sha256').update(state).digest('hex').slice(0,20)});
exports.cleanup = async state => fs.rm(exports.environment(state).JOBLANE_SECRETS_DIR,{recursive:true,force:true});
