/** SSMCP film. Product copy lives here; the vendored motion modules stay generic. */
import { makeLattice, drawPointCloud, smooth, smoother, mix, clamp, TAU } from './vendor/point-cloud.mjs';
import { drawText } from './vendor/type-motion.mjs';
import { roundedRect, drawPlane, planeMatrix, planePoint, drawConnector } from './vendor/spatial-motion.mjs';

export const DURATION = 36;
export const CJK_FONT = '"Noto Sans CJK SC", "DejaVu Sans", sans-serif';
export const LATIN_FONT = '"DejaVu Sans", "Noto Sans CJK SC", sans-serif';
const lattice = makeLattice(36, 60);
const phase = (t, a, b) => smoother((t - a) / (b - a));
const gate = (t, a, b, fade = .38) => smooth((t-a)/fade) * (1-smooth((t-(b-fade))/fade));

function text(ctx, value, x, y, t, options = {}) {
  drawText(ctx, value, x, y, t, { family: CJK_FONT, size: 48, blur: 8, enter: .4, ...options });
}
function english(ctx, value, x, y, t, options = {}) {
  text(ctx, value, x, y, t, { family: LATIN_FONT, color: '#969ca2', size: 28, blur: 5, ...options });
}
function caption(ctx, chinese, en, t, start, end, options = {}) {
  text(ctx, chinese, 960, 886, t, { start, end, size: 50, ...options });
  english(ctx, en, 960, 956, t, { start: start + .07, end, size: 27 });
}
function background(ctx) {
  ctx.fillStyle = '#171717'; ctx.fillRect(0, 0, 1920, 1080);
  const g = ctx.createRadialGradient(960, 430, 80, 960, 500, 1120);
  g.addColorStop(0, 'rgba(34,34,34,.25)'); g.addColorStop(1, 'rgba(6,6,6,.25)');
  ctx.fillStyle = g; ctx.fillRect(0, 0, 1920, 1080);
}

function intro(ctx, t) {
  const contract = phase(t, 1.15, 2.65);
  drawPointCloud(ctx, lattice, { time: t, from: 'ribbon', to: 'sphere', progress: contract,
    x: 960, y: mix(520, 405, contract), radius: mix(1000, 263, contract),
    yaw: t*.12, pitch: mix(.38, .12, contract), pointSize: mix(.7, 1.45, contract),
    opacity: mix(.17, 1, contract), mesh: mix(.015, .09, contract), turbulence: .23 });
  text(ctx, '让 AI 连接你的工具。', 960, 525, t, { start: .12, end: 1.65, size: 64 });
  text(ctx, 'SSMCP', 960, 765, t, { start: 2.35, end: 5.0, size: 116, family: LATIN_FONT });
  text(ctx, '让 AI 连接你的工具。', 960, 871, t, { start: 2.85, end: 5.0, size: 46 });
  english(ctx, 'Your tools. One connection.', 960, 944, t, { start: 3.05, end: 5.0, size: 28 });
}

function toolkit(ctx, t) {
  const move = phase(t, 5.0, 5.7), dive = phase(t, 8.0, 9.05);
  drawPointCloud(ctx, lattice, { time: t, x: mix(mix(960, 535, move), 960, dive),
    y: mix(405, 440, move), radius: mix(263, 225, move)*(1+dive*6.0),
    yaw: t*.12, pitch: .12, mesh: .10+dive*.12, pointSize: 1.45+dive,
    opacity: 1-phase(t, 8.55, 9.10) });
  const rows = [
    ['01', 'MCP services', '聚合 MCP 服务'],
    ['02', 'Commands & files', '连接命令与文件'],
    ['03', 'Reusable skills', '复用技能与指南'],
  ];
  rows.forEach((row, i) => {
    const p = gate(t, 5.25+i*.16, 8.45, .32); if (p < .002) return;
    const x = 1000 + (1-phase(t, 5.25+i*.16, 5.8+i*.16))*32, y = 282+i*137;
    ctx.save(); ctx.globalAlpha = p;
    roundedRect(ctx, x, y, 700, 111, 12, '#202020', 'rgba(221,228,233,.13)');
    english(ctx, row[0], x+32, y+54, t, { start: 0, size: 23, align: 'left', blur: 0, color: '#777e84' });
    english(ctx, row[1], x+100, y+40, t, { start: 0, size: 34, align: 'left', blur: 0, color: '#e8ebed' });
    text(ctx, row[2], x+100, y+82, t, { start: 0, size: 23, align: 'left', blur: 0, color: '#8f969d' });
    ctx.restore();
  });
  caption(ctx, '一个入口，连接你的工作环境。', 'MCP services · Commands & files · Reusable skills', t, 5.75, 8.6);
}

function field(ctx, t) {
  const p = gate(t, 8.65, 12.15, .5); if (p < .002) return;
  const arrive = phase(t, 8.65, 9.55), travel = mix(.25, .7, phase(t, 9, 11.6));
  ctx.save(); ctx.globalAlpha = p;
  const cards = [];
  for (let row=-2; row<=2; row++) for (let col=-3; col<=3; col++) {
    if (Math.abs(col)<=1 && Math.abs(row)<=1) continue;
    const angle = col*.33 + Math.sin(t*.08)*.02;
    const z = 5.8*Math.cos(angle)+1.4-travel, s = 1150/z;
    cards.push({x:960+Math.sin(angle)*5.8*s, y:465+row*.78*s, w:s*.88*Math.cos(angle), h:s*.52, z, col, row});
  }
  cards.sort((a,b)=>b.z-a.z);
  for (const c of cards) {
    ctx.save(); ctx.translate(c.x,c.y+(1-arrive)*25);ctx.rotate(c.col*-.025);
    roundedRect(ctx,-c.w/2,-c.h/2,c.w,c.h,6,'#242424','rgba(211,221,228,.17)');
    ctx.fillStyle='rgba(212,221,228,.35)';
    for(let k=0;k<3;k++)ctx.fillRect(-c.w*.34,-c.h*.23+k*c.h*.17,c.w*(.3+(k%2)*.2),1.4);
    ctx.fillStyle='#758995';ctx.beginPath();ctx.arc(c.w*.31,-c.h*.22,2,0,TAU);ctx.fill();
    ctx.restore();
  }
  text(ctx, '按路径组织，按需调用。', 960, 476, t, { start: 9.2, end: 11.9, size: 61 });
  english(ctx, 'Visible paths. Discoverable resources.', 960, 556, t, { start: 9.32, end: 11.9, size: 29 });
  ctx.restore();
}

function layers(ctx, t) {
  const opacity = gate(t, 11.7, 18.15, .5); if (opacity < .002) return;
  ctx.save();ctx.globalAlpha=opacity;
  const setup=phase(t,11.7,12.65), scale=mix(1.11,1.0,setup), roll=mix(-.12,-.22,setup);
  const ys=[648,442,236];
  const groups=[['LOCAL RESOURCES',['MCP','CLI','Files']],['SSMCP',['Mount','Route','Authorize']],['AI CLIENTS',['Agents','Desktop','Editors']]];
  const mats=ys.map(y=>planeMatrix({x:960,y,scale,tilt:.86,roll}));
  for(let layer=0;layer<3;layer++){
    const enter=phase(t,11.82+layer*.09,12.52+layer*.09);
    ctx.save();ctx.globalAlpha*=enter;
    drawPlane(ctx,{x:960,y:ys[layer]+(1-enter)*60,scale,tilt:.86,roll},c=>{
      roundedRect(c,-490,-174,980,348,17,layer===1?'#212324':'#1d1e1f','rgba(224,232,237,.24)');
      english(c,groups[layer][0],-436,-120,t,{start:0,size:31,align:'left',color:layer===1?'#d9e7f0':'#a2abb2',blur:0});
      for(let k=0;k<3;k++){
        roundedRect(c,-436+k*296,-51,264,155,10,'#282a2c','rgba(216,228,236,.13)');
        english(c,groups[layer][1][k],-405+k*296,13,t,{start:0,size:35,align:'left',color:'#e3e7ea',blur:0});
        c.strokeStyle=layer===1&&k===1?'#6f91a9':'rgba(210,224,233,.25)';c.lineWidth=2;
        c.beginPath();c.moveTo(-403+k*296,66);c.lineTo(-246+k*296,66);c.stroke();
      }
    });
    ctx.restore();
    if(layer<2)for(let k=0;k<3;k++)drawConnector(ctx,planePoint(mats[layer],-306+k*296,100),planePoint(mats[layer+1],-306+k*296,100),{
      progress:phase(t,12.85+k*.08,13.35+k*.08),pulse:t*.37+k*.23,opacity:.76,accent:k===1});
  }
  ctx.restore();
  caption(ctx,'一个入口，连接 AI 与本地资源。','Local resources → SSMCP → AI clients',t,12.75,15.0,{size:48});
  caption(ctx,'挂载 · 路由 · 授权','Mount. Route. Authorize.',t,15.14,17.95,{size:55});
}

function ownership(ctx,t){
  let from='sphere',to='torus',q=phase(t,18.8,19.7);
  if(t>=20.6){from='torus';to='cube';q=phase(t,21.0,22.0);}
  if(t>=23.2){from='cube';to='sphere';q=phase(t,23.5,24.5);}
  const sphereMix=to==='sphere'?q:from==='sphere'?1-q:0;
  drawPointCloud(ctx,lattice,{time:t,from,to,progress:q,x:960,y:420,radius:273,
    yaw:.22+(t-18)*.14,pitch:mix(.58,.12,sphereMix),roll:-.07,
    opacity:phase(t,17.7,18.4),mesh:.12,pointSize:1.35,turbulence:.19});
  caption(ctx,'部署在你自己的环境里。','Self-hosted.',t,18.5,20.9);
  caption(ctx,'只读、共享与人工确认。','Read-only resources · Sharing · Human approval',t,21.1,24.95);
}

function collaboration(ctx,t){
  const enter=phase(t,25,25.7),leave=phase(t,28.8,29.5);
  drawPointCloud(ctx,lattice,{time:t,x:mix(mix(960,535,enter),960,leave),y:mix(420,440,enter),
    radius:mix(273,220,enter),yaw:.22+(t-18)*.14,pitch:.12,roll:-.07,
    pointSize:1.35,mesh:.12,dispersion:Math.sin(phase(t,25.7,27.25)*Math.PI)*.23});
  const opacity=gate(t,25.2,29.35,.32);
  ctx.save();ctx.globalAlpha=opacity;
  english(ctx,'SSMCP + p2mcp',1000,325,t,{start:25.35,end:29.35,size:50,align:'left',color:'#eff0f0'});
  roundedRect(ctx,1000,406,760,230,14,'#1e2021','rgba(217,228,236,.17)');
  english(ctx,'LOCAL CODEX SESSION',1040,451,t,{start:25.5,end:29.35,size:21,align:'left',color:'#8b989f',letterSpacing:1});
  text(ctx,'›',1040,525,t,{start:25.7,end:29.35,size:40,align:'left',color:'#7fa2bc',blur:0});
  text(ctx,'p2mcp wrap codex',1084,525,t,{start:25.8,end:29.35,size:39,align:'left',family:'"DejaVu Sans Mono", monospace',blur:5});
  english(ctx,'One session. Shared progress.',1040,591,t,{start:26.1,end:29.35,size:25,align:'left'});
  ctx.restore();
  caption(ctx,'远程协作，继续本地 Codex 会话。','SSMCP + p2mcp · Work with your local Codex',t,25.65,29.35,{size:47});
}

function bezier(p0,p1,p2,p3,t){const q=1-t;return p0.map((_,k)=>q*q*q*p0[k]+3*q*q*t*p1[k]+3*q*t*t*p2[k]+t*t*t*p3[k]);}
function sCurve(u){
  const segments=[[[.66,.69],[.13,1.11],[-.75,.95],[-.61,.46]],
    [[-.61,.46],[-.50,.08],[.68,.09],[.62,-.42]],
    [[.62,-.42],[.57,-.98],[-.23,-1.02],[-.65,-.66]]];
  const j=Math.min(2,Math.floor(u*3)),f=Math.min(1,u*3-j);
  return bezier(...segments[j],f);
}
export function monogram(u,v){
  const p=sCurve(u),a=sCurve(Math.max(0,u-.0001)),b=sCurve(Math.min(1,u+.0001));
  const dx=b[0]-a[0],dy=b[1]-a[1],len=Math.max(.00001,Math.hypot(dx,dy)),angle=TAU*v;
  return [p[0]-dy/len*.107*Math.cos(angle),p[1]+dx/len*.107*Math.cos(angle),.107*Math.sin(angle)];
}
function ending(ctx,t){
  const shape=phase(t,29.5,30.9);
  drawPointCloud(ctx,lattice,{time:t,from:'sphere',to:monogram,progress:shape,x:960,
    y:mix(440,365,shape),radius:mix(220,238,shape),yaw:mix(.22+(t-18)*.14,.035,shape),
    pitch:mix(.12,0,shape),roll:mix(-.07,0,shape),mesh:mix(.12,.035,shape),
    pointSize:1.45,turbulence:.16});
  text(ctx,'SSMCP',960,710,t,{start:30.65,size:112,family:LATIN_FONT});
  text(ctx,'安全私有的 MCP 服务器聚合网关',960,810,t,{start:31.15,size:44});
  english(ctx,'Self-hosted. Open source. Your control.',960,878,t,{start:31.45,size:27});
  english(ctx,'github.com/LIghtJUNction/ssmcp',960,972,t,{start:31.85,size:31,color:'#e1e6ea',blur:5});
}

export function render(ctx,time,width=1920,height=1080){
  const t=clamp(time,0,DURATION);
  ctx.save();ctx.setTransform(width/1920,0,0,height/1080,0,0);ctx.globalAlpha=1;ctx.filter='none';
  background(ctx);
  if(t<5)intro(ctx,t);
  if(t>=5&&t<9.1)toolkit(ctx,t);
  if(t>=8.65&&t<12.15)field(ctx,t);
  if(t>=11.7&&t<18.15)layers(ctx,t);
  if(t>=17.7&&t<25)ownership(ctx,t);
  if(t>=25&&t<29.5)collaboration(ctx,t);
  if(t>=29.5)ending(ctx,t);
  ctx.restore();
}
