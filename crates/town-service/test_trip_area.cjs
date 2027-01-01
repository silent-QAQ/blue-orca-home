const test = require('node:test');
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {join} = require('node:path');
const source = readFileSync(join(__dirname,'src/game/frontier/web/world.js'),'utf8');
const start = source.indexOf('function tripAreaWarning(');
const end = source.indexOf('function tripContext(', start);
assert.ok(start >= 0 && end > start);
const warning = require('node:vm').runInNewContext(source.slice(start,end)+';tripAreaWarning');
for (const [x,y] of [[0,0],[-81,125],[204,-99]]) {
  const check = (l,t,r,b) => warning([x+l,y+t,x+r,y+b], {x,y});
  test(`inclusive dimensions at ${x},${y}`,()=>{
    assert.equal(check(-32,-32,31,31),'');
    assert.equal(check(0,0,0,0),'');
    assert.match(check(-32,0,32,0),/64 格/);
    assert.match(check(0,-32,0,32),/64 格/);
  });
  test(`four edges and diagonal at ${x},${y}`,()=>{
    assert.equal(check(-80,-80,-17,-17),'');
    assert.equal(check(17,17,80,80),'');
    for (const area of [[-81,0,-80,0],[80,0,81,0],[0,-81,0,-80],[0,80,0,81]])
      assert.match(check(...area),/80 格/);
  });
}
