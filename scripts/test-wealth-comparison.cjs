const ts = require('typescript');
const fs = require('node:fs');
const assert = require('node:assert/strict');
const vm = require('node:vm');
const root=require('node:path').resolve(__dirname, '..');
const source=fs.readFileSync(root+'/src/wealthComparison.ts','utf8');
const compiled=ts.transpileModule(source,{compilerOptions:{module:ts.ModuleKind.CommonJS}}).outputText;
const context={exports:{}}; vm.runInNewContext(compiled,context);
const {WEALTH_BANDS,estimatedPercentile:p}=context.exports;
for(const band of WEALTH_BANDS){
 assert.equal(p(band,band.median),50);
 band.deciles.forEach((n,i)=>assert.equal(p(band,n),10*(i+1)));
 assert.equal(p(band,-1),null); assert.equal(p(band,Infinity),null); assert.equal(p(band,NaN),null);
 assert.equal(p(band,1e12),99);
 let previous=0; for(let x=0;x<=band.deciles[8]*3;x+=Math.max(1,band.deciles[8]/1000)){
  const rank=p(band,x); assert(rank>=previous && rank>=1 && rank<=99); previous=rank;
 }
}
assert.equal(Math.round(p(WEALTH_BANDS[3],525000)),66); // observed Stuff UI
assert.equal(p(WEALTH_BANDS[2],(185000+265600)/2),65);
console.log('Passed: all 63 decile anchors, medians, interpolation, invalid values, tails and monotonicity across all ages; live Stuff example matches.');
