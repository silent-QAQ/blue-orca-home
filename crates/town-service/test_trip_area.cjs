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

const gestures = source.slice(source.indexOf('function bindMapGestures('), source.indexOf('async function world('));
function fixture(work=null) {
  const canvas = {style:{}, dataset:{}, before(){}, setPointerCapture(){},
    getBoundingClientRect:()=>({left:0,top:0,width:480,height:270})};
  const b = {setAttribute(k,v){this[k]=v;}};
  const ctx = {navigator:{maxTouchPoints:1}, view:1, selected:null, tripCorner:null,
    button(p,label,fn){b.click=fn;return b;}};
  require('node:vm').runInNewContext(gestures+';bindMapGestures',ctx)(canvas,{},
    {location:{x:0,y:0},work},1,()=>{});
  function send(event,x,y,type='touch') {
    canvas['onpointer'+event]({clientX:244+8*x,clientY:146+8*y,pointerType:type,
      pointerId:1,isPrimary:true,button:0});
  }
  return {canvas,b,ctx,send};
}
test('touch scroll is default; quick drag selects only in area mode',()=>{
  const {canvas,b,ctx,send}=fixture();
  assert.equal(canvas.style.touchAction,'pan-y pinch-zoom');
  send('down',0,0);send('up',2,3);assert.equal(ctx.tripCorner,null);
  b.click();assert.equal(canvas.style.touchAction,'none');
  assert.equal(canvas.dataset.touchArea,'true');
  send('down',-3,1);send('up',4,6);
  assert.deepEqual({...ctx.tripCorner},{x:-3,y:1});assert.deepEqual({...ctx.selected},{x:4,y:6});
  b.click();assert.equal(canvas.dataset.touchArea,undefined);assert.equal(b['aria-pressed'],'false');assert.equal(ctx.tripCorner.x,-3);
});
test('cancel restores both corners; mouse still selects without toggle',()=>{
  const {canvas,b,ctx,send}=fixture();
  send('down',1,2,'mouse');send('up',3,4,'mouse');b.click();
  send('down',5,6);send('move',7,8);assert.equal(ctx.selected.x,7);send('cancel',7,8);
  assert.equal(ctx.tripCorner.x,1);assert.equal(ctx.selected.y,4);assert.equal(canvas.dataset.dragging,undefined);
  assert.equal(fixture({}).b.click,undefined);
});

test('touch swipes never replace a tap, even after returning to the start',()=>{
  const {ctx,send}=fixture();
  send('down',1,1);send('up',1,1);
  assert.deepEqual({...ctx.selected},{x:1,y:1});
  send('down',0,0);send('up',6,5);
  assert.deepEqual({...ctx.selected},{x:1,y:1});
  send('down',0,0);send('move',6,5);send('up',0,0);
  assert.deepEqual({...ctx.selected},{x:1,y:1});
});
