'use strict';
const canvas = document.getElementById('map');
const ctx = canvas.getContext('2d');
const status = document.getElementById('status');
const palette = ['#88a552','#d4b980','#967d52','#5f9cb5','#426c95','#ad9972','#617e48'];
let request;
async function show() {
    request?.abort();
    const controller = new AbortController();
    request = controller;
    const x = document.getElementById('cx').valueAsNumber;
    const y = document.getElementById('cy').valueAsNumber;
    if (![x,y].every(n => Number.isInteger(n) && n >= 0 && n <= 83)) return;
    status.textContent = '正在读取区块…';
    try {
        const res = await fetch(`/api/v1/worlds/preview/chunks/${x}/${y}`, {signal:controller.signal});
        if (!res.ok) throw new Error();
        const chunk = await res.json();
        if (controller.signal.aborted) return;
        ctx.clearRect(0, 0, 960, 540);
        for (let row=0;row<Math.min(chunk.height,32);row++) {
            for (let col=0;col<Math.min(chunk.width,60);col++) {
                ctx.fillStyle = palette[chunk.tiles[row*chunk.width+col]];
                ctx.fillRect(col*16, 28+row*16,16,16);
            }
        }
        for (const item of chunk.decorations) {
            const dx=item.x-120*x, dy=item.y-120*y;
            if (dx<0 || dx>=60 || dy<0 || dy>=32) continue;
            const px=dx*16,py=28+dy*16;
            if (item.kind<10) {
                ctx.fillStyle='#574632';ctx.fillRect(px+7,py+9,2,6);
                ctx.fillStyle=['#2c6347','#3c7040','#456244'][item.kind%3];ctx.fillRect(px+3,py+2,10,8);
            } else if (item.kind<25) {
                ctx.fillStyle=['#f1c869','#de92a6','#eee5d9'][item.kind%3];ctx.fillRect(px+6,py+5,4,4);
            } else {
                ctx.fillStyle='#6d7774';ctx.fillRect(px+4,py+7,8,5);
            }
        }
        ctx.fillStyle='#20383b';ctx.fillRect(0,0,960,28);
        ctx.fillStyle='#f3f4dc';ctx.font='14px monospace';
        ctx.fillText(`AI 小镇 · 预览    区块 ${x}, ${y}    世界 10000 × 10000`,10,19);
        status.textContent = `区块尺寸：${chunk.width} × ${chunk.height} 格。`;
    } catch {
        if (!controller.signal.aborted) status.textContent='暂时无法读取地图，请稍后重试。';
    }
}
document.getElementById('location').addEventListener('submit', event => {event.preventDefault();show();});
show();
