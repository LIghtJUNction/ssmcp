import * as THREE from 'three';
import {RoomEnvironment} from 'three/addons/environments/RoomEnvironment.js';
import {FontLoader} from 'three/addons/loaders/FontLoader.js';
import {TextGeometry} from 'three/addons/geometries/TextGeometry.js';
import {RoundedBoxGeometry} from 'three/addons/geometries/RoundedBoxGeometry.js';

const plan = await (await fetch('./plan.json')).json();
const ev = Object.fromEntries(plan.events.map(e => [e.id,e.at]));
const W=1920,H=1080;
const clamp=(x,a=0,b=1)=>Math.max(a,Math.min(b,x));
const mix=(a,b,t)=>a+(b-a)*t;
const smooth=x=>{x=clamp(x);return x*x*(3-2*x)};
const out=x=>1-Math.pow(1-clamp(x),4);
const phase=(t,a,d)=>clamp((t-a)/d);
const P={ink:'#080b0d',paper:'#edece5',lime:'#c8ff5f',muted:'#8d999b'};
const renderer=new THREE.WebGLRenderer({antialias:true,alpha:false,preserveDrawingBuffer:true,powerPreference:'high-performance'});
renderer.setSize(innerWidth,innerHeight);
renderer.setPixelRatio(1);
renderer.setClearColor(P.ink);
renderer.outputColorSpace=THREE.SRGBColorSpace;
renderer.toneMapping=THREE.ACESFilmicToneMapping;
renderer.toneMappingExposure=.95;
const host=document.querySelector('#frame');
host.prepend(renderer.domElement);
const overlay=document.querySelector('#type');overlay.width=W;overlay.height=H;
const ctx=overlay.getContext('2d');
const scene=new THREE.Scene();
scene.background=new THREE.Color(P.ink);
const camera=new THREE.PerspectiveCamera(42,W/H,.1,120);
const environment=new RoomEnvironment();
const pmrem=new THREE.PMREMGenerator(renderer);
scene.environment=pmrem.fromScene(environment,.03).texture;
scene.environmentIntensity=.9;
environment.dispose();
const amb=new THREE.HemisphereLight(0xd9e9ff,0x171b13,.8);scene.add(amb);
const key=new THREE.DirectionalLight(0xffffff,2.1);key.position.set(-4,6,9);scene.add(key);
const rim=new THREE.DirectionalLight(0xb4fd67,2.1);rim.position.set(6,-3,2);scene.add(rim);
const fill=new THREE.DirectionalLight(0xe2efff,1.1);fill.position.set(-10,0,5);scene.add(fill);
const mats={
  silver:new THREE.MeshStandardMaterial({color:0xcfd5d1,roughness:.2,metalness:.92}),
  paper:new THREE.MeshStandardMaterial({color:0xedece5,roughness:.3,metalness:.34}),
  graphite:new THREE.MeshStandardMaterial({color:0x263033,roughness:.28,metalness:.87}),
  lime:new THREE.MeshStandardMaterial({color:0xbdfc4d,roughness:.25,metalness:.36,emissive:0x527414,emissiveIntensity:.18}),
  dark:new THREE.MeshStandardMaterial({color:0x0d1315,roughness:.3,metalness:.72})
};
const font=await new FontLoader().loadAsync('./node_modules/three/examples/fonts/helvetiker_bold.typeface.json');
const groups={};
const group=name=>{const g=new THREE.Group();scene.add(g);groups[name]=g;return g};
const box=(w,h,d,mat=mats.paper,r=.06)=>new THREE.Mesh(new RoundedBoxGeometry(w,h,d,3,r),mat);
function word(text,size,mat=mats.silver,depth=.26){
  const g=new TextGeometry(text,{font,size,depth,curveSegments:10,bevelEnabled:true,bevelSegments:3,bevelSize:.025,bevelThickness:.035});
  g.computeBoundingBox(); const b=g.boundingBox;g.translate(-(b.max.x+b.min.x)/2,-(b.max.y+b.min.y)/2,0);
  return new THREE.Mesh(g,mat);
}
function ribbon(points,width,thickness,mat){
  const curve=new THREE.CatmullRomCurve3(points.map(p=>new THREE.Vector3(...p)),false,'catmullrom',.18);
  const n=160, pos=[],idx=[];
  for(let i=0;i<=n;i++){
    const u=i/n,p=curve.getPoint(u),tan=curve.getTangent(u).normalize();
    const side=new THREE.Vector3(-tan.y,tan.x,0).normalize().multiplyScalar(width/2);
    for(const [s,z] of [[-1,-1],[1,-1],[1,1],[-1,1]])pos.push(p.x+s*side.x,p.y+s*side.y,p.z+z*thickness/2);
    if(i<n)for(let j=0;j<4;j++){const a=4*i+j,b=4*i+(j+1)%4,c=4*(i+1)+j,d=4*(i+1)+(j+1)%4;idx.push(a,b,d,a,d,c)}
  }
  idx.push(0,3,2,0,2,1,4*n,4*n+1,4*n+2,4*n,4*n+2,4*n+3);
  const geometry=new THREE.BufferGeometry();geometry.setAttribute('position',new THREE.Float32BufferAttribute(pos,3));geometry.setIndex(idx);geometry.computeVertexNormals();
  const mesh=new THREE.Mesh(geometry,mat);mesh.userData.curve=curve;return mesh;
}
function poseCursor(mesh,curve,u,z=.16){
  const p=curve.getPoint(clamp(u)),v=curve.getTangent(clamp(u));mesh.position.copy(p);mesh.position.z+=z;mesh.rotation.set(0,0,Math.atan2(v.y,v.x));
}
function printedTape(points,name,index){
  const curve=new THREE.CatmullRomCurve3(points.map(p=>new THREE.Vector3(...p)),false,'catmullrom',.24);
  const textureCanvas=document.createElement('canvas');textureCanvas.width=4096;textureCanvas.height=512;
  const c=textureCanvas.getContext('2d');c.fillStyle=index===1?'#c8ff5f':'#edece5';c.fillRect(0,0,4096,512);
  c.font='bold 340px Arial';c.fillStyle='#0b1011';c.textBaseline='middle';c.textAlign='center';
  for(const x of [620,2150,3650])c.fillText(name,x,274);
  const texture=new THREE.CanvasTexture(textureCanvas);texture.colorSpace=THREE.SRGBColorSpace;texture.anisotropy=4;
  const face=new THREE.MeshStandardMaterial({map:texture,roughness:.48,metalness:.08,side:THREE.DoubleSide});
  const n=180,positions=[],uv=[],indices=[];
  for(let i=0;i<=n;i++){
    const u=i/n,p=curve.getPoint(u),tan=curve.getTangent(u).normalize();
    const side=new THREE.Vector3(-tan.y,tan.x,0).normalize();
    const width=mix(2.25,.82,smooth((u-.34)/.44));
    const twist=Math.sin(u*Math.PI*2)*(.13+index*.045);
    side.applyAxisAngle(tan,twist);
    for(const sign of [-1,1])positions.push(p.x+sign*side.x*width/2,p.y+sign*side.y*width/2,p.z+sign*side.z*width/2);
    uv.push(u,0,u,1);
    if(i<n){const a=i*2;indices.push(a,a+1,a+3,a,a+3,a+2)}
  }
  const g=new THREE.BufferGeometry();g.setAttribute('position',new THREE.Float32BufferAttribute(positions,3));g.setAttribute('uv',new THREE.Float32BufferAttribute(uv,2));g.setIndex(indices);g.computeVertexNormals();
  const mesh=new THREE.Mesh(g,face);mesh.userData.curve=curve;return mesh;
}
const hero=group('hero');const letters=[];
const letterXs=[-5.45,-2.92,.05,3.22,6.18];
for(let i=0;i<5;i++){const m=word('SSMCP'[i],2.45,mats.silver,.46);m.userData.x=letterXs[i];hero.add(m);letters.push(m)}
const heroCursor=box(.25,2.9,.5,mats.lime);hero.add(heroCursor);
const under=ribbon([[-7.2,-2.05,0],[-2,-2.05,0],[4,-2.05,0],[7.6,-2.05,0]],.045,.05,mats.graphite);hero.add(under);

const mountG=group('mounts');const mountRails=[],mountCursors=[];
for(let i=0;i<4;i++){
  const y=(1.5-i)*2.6,z=(i-1.5)*.55;
  const rail=printedTape([[-14,y,z],[-7,y,z],[-3,y*.9,1.1+z],[.4,(1.5-i)*1.2,1.35+z],[4,(1.5-i)*.92,z],[9,(1.5-i)*.92,z],[14,(1.5-i)*.92,z]],['MCP','CLI','FILES','SKILLS'][i],i);
  mountG.add(rail);mountRails.push(rail);
  const c=box(.22,.92,.19,i===1?mats.paper:mats.lime);mountG.add(c);mountCursors.push(c);
}

const routeG=group('route');
const addressWords=[];
['_hosts','light','bash'].forEach((s,i)=>{
  const m=word(s,2.15,i===1?mats.paper:mats.silver,.32);m.position.set(.45,0,-i*8);routeG.add(m);addressWords.push(m);
  const slash=box(.22,5.6,.25,i===1?mats.lime:mats.paper);slash.position.set(-6.8,0,-i*8+.3);slash.rotation.z=-.34;routeG.add(slash);
});
const track=box(.08,.08,40,mats.lime,.02);track.position.set(-6.8,-3,-8);routeG.add(track);
const routeCursor=box(.6,1.2,.3,mats.lime);routeG.add(routeCursor);

const returnG=group('return');
const returnCurve=new THREE.CatmullRomCurve3([[-10,-2.5,2],[-5,-2,1.5],[-1,0,0],[4,1,-3],[11,1,-8]].map(p=>new THREE.Vector3(...p)),false,'catmullrom',.18);
const resultLetters=[];
for(let i=0;i<5;i++){const m=word('SSMCP'[i],2.25,mats.lime,.28);returnG.add(m);resultLetters.push(m)}
const returnCursor=box(.24,2.7,.32,mats.paper);returnG.add(returnCursor);

function type(text,x,y,size=80,color=P.paper,weight=700,align='left',family='Arial'){
  ctx.fillStyle=color;ctx.font=`${weight} ${size}px ${family},sans-serif`;ctx.textAlign=align;ctx.textBaseline='alphabetic';ctx.fillText(text,x,y);
}
function mono(text,x,y,size=62,color=P.paper,weight=500){type(text,x,y,size,color,weight,'left','"DejaVu Sans Mono"')}
function line(x1,y1,x2,y2,color=P.paper,width=2){ctx.strokeStyle=color;ctx.lineWidth=width;ctx.beginPath();ctx.moveTo(x1,y1);ctx.lineTo(x2,y2);ctx.stroke()}
function rect(x,y,w,h,color){ctx.fillStyle=color;ctx.fillRect(x,y,w,h)}
function label(text,x,y,color=P.muted){mono(text,x,y,30,color)}
function revealText(text,x,y,size,t,start,d=.65,color=P.paper){const p=out((t-start)/d);ctx.save();ctx.beginPath();ctx.rect(x-6,y-size-8,W-x,size+24);ctx.clip();type(text,x,y+(1-p)*size*1.1,size,color,700);ctx.restore()}
function heroShot(t){
  hero.visible=true;
  const settle=out((t-.25)/1.35);
  camera.position.set(mix(1.2,0,settle),mix(1.4,.2,settle),mix(14.8,16.5,settle));camera.lookAt(0,-.3,0);
  hero.position.set(0,.25,0);hero.rotation.set(0,0,0);
  letters.forEach((m,i)=>{const p=out((t-i*.12)/1.1);m.position.set(m.userData.x,mix(-2.3,0,p),mix(-3.3,0,p));m.rotation.set(mix(-.7,0,p),mix(-.35,0,p),0);m.visible=p>0});
  heroCursor.position.set(mix(-8.1,8.35,phase(t,.15,1.8)),0,.16);heroCursor.scale.y=1;
  label('REMOTE TOOLS. REAL EXECUTION.',96,98,P.muted);
  type('FOLLOW THE COMMAND',98,944,47,P.paper,500);label('01 → 07',W-320,944,P.muted);
  if(t>3.35){const p=smooth((t-3.35)/.65);hero.position.z=p*11;hero.position.x=-p*2;heroCursor.visible=false}else heroCursor.visible=true;
}
function mountsShot(t){
  const l=t-4;mountG.visible=true;
  const p=smooth(l/4.8);
  camera.position.set(mix(-1.8,3.6,p),mix(3.2,.9,p),mix(15.8,11.2,p));camera.lookAt(mix(-.4,2.4,p),-.15,0);
  mountG.position.set(0,0,0);mountG.rotation.set(-.08,0,-.14);
  mountRails.forEach((r,i)=>{r.position.x=mix(-17,0,out((l-i*.12)/.85));const u=phase(l,.6+i*.14,3.5);poseCursor(mountCursors[i],r.userData.curve,u);mountCursors[i].position.x+=r.position.x;mountCursors[i].visible=i===1;});
  if(l>3.0){ctx.globalAlpha=out((l-3)/.55);mono('/mcp',1180,950,88,P.paper);ctx.globalAlpha=1;}
}
function routeShot(t){
  const l=t-9;routeG.visible=true;routeG.position.set(0,0,0);routeG.rotation.set(0,0,0);
  const travel=smooth((l-.15)/3.7);
  camera.position.set(mix(-1.1,.0,travel),mix(.5,.0,travel),mix(10.5,-8.1,travel));camera.lookAt(.2,0,mix(-4,-16,travel));
  const active=camera.position.z>2?0:camera.position.z>-5.8?1:2;
  addressWords.forEach((m,i)=>m.visible=i===active);
  routeCursor.position.set(-5.8,0,mix(1,-15.6,travel));routeCursor.rotation.set(0,0,0);
  if(l>3.1){ctx.globalAlpha=out((l-3.1)/.35);mono('/_hosts/light/bash',96,958,71,P.lime);ctx.globalAlpha=1;}
  if(l>4.55){const q=smooth((l-4.55)/.45);ctx.globalAlpha=q;rect(0,0,W,H,P.ink);ctx.globalAlpha=1;rect(96,357,28,64,P.lime);}
}
function executeShot(t){
  const l=t-14;camera.position.set(0,0,17);camera.lookAt(0,0,0);
  label('04  /  OBSERVED MCP CALL',96,80,P.muted);
  revealText('A real call.',96,226,130,t,14,.65);
  const full='call /_hosts/light/bash bash';
  const n=Math.floor(full.length*out((t-ev['command-enter'])/1.0));
  mono(full.slice(0,n),96,409,63,P.paper);
  if(t<16.6){const mm=ctx.measureText(full.slice(0,n));rect(98+mm.width,357,28,64,P.lime)}
  const args='{"args":["-lc","printf SSMCP"]}';
  ctx.globalAlpha=out((t-15.3)/.6);mono(args,96,506,58,P.muted);ctx.globalAlpha=1;
  const sent=phase(t,ev['call-sent'],.5);
  line(96,583,1824,583,'#263033',2);line(96,583,96+(W-192)*out(sent),583,P.lime,4);
  if(t>=ev['stdout-arrive']){
    const q=out((t-ev['stdout-arrive'])/.65);
    ctx.save();ctx.beginPath();ctx.rect(90,633,1740,300);ctx.clip();
    mono('stdout',98,685+(1-q)*130,44,P.muted);
    type('SSMCP',95,864+(1-q)*130,170,P.lime,700);
    ctx.restore();
    ctx.globalAlpha=out((t-18.2)/.4);mono('exitCode',1325,685,38,P.muted);type('0',1324,865,170,P.paper,700);ctx.globalAlpha=1;
  }
  if(t>20.45){const p=smooth((t-20.45)/.55);rect(W-p*W,0,p*W,H,P.lime)}
}
function returnShot(t){
  const l=t-21;returnG.visible=true;returnG.position.set(0,0,0);returnG.rotation.set(0,0,0);
  camera.position.set(mix(3,0,smooth(l/3.5)),mix(2.3,.4,smooth(l/3.5)),15.6);camera.lookAt(0,-.25,0);
  const travel=phase(l,.25,2.8),settle=smooth((l-2.7)/.9);
  const u=clamp(.68-travel*.42),p=returnCurve.getPointAt(u),tan=returnCurve.getTangentAt(u);
  const angle=mix(Math.atan2(tan.y,tan.x)*.38,0,settle),scale=mix(.8,1,settle);
  const center=new THREE.Vector3(mix(p.x,0,settle),mix(p.y,0,settle),mix(p.z,0,settle));
  resultLetters.forEach((m,i)=>{
    const x=letterXs[i]*.92*scale;
    m.position.set(center.x+x*Math.cos(angle),center.y+x*Math.sin(angle),center.z);
    m.rotation.set(0,mix(-.18,0,settle),angle);
    m.scale.setScalar(scale);
  });
  returnCursor.position.set(center.x-7.2*scale*Math.cos(angle),center.y-7.2*scale*Math.sin(angle),center.z+.1);
  returnCursor.rotation.set(0,0,angle);returnCursor.scale.y=scale;
  if(l>.1){ctx.globalAlpha=out((l-.1)/.5);mono('stdout',96,146,62,P.muted);ctx.globalAlpha=1;}
  if(l>3.4){ctx.globalAlpha=out((l-3.4)/.4);mono('exitCode  0',96,955,54,P.paper);type('BACK TO YOU.',1824,955,54,P.paper,500,'right');ctx.globalAlpha=1;}
}
function scopeShot(t){
  const l=t-26;scene.background.set(P.paper);camera.position.set(0,0,17);camera.lookAt(0,0,0);
  rect(0,0,W,H,P.paper);
  const morph=smooth((l-.85)/1.25),sweep=smooth((l-.5)/2.4);
  type('bash',466,731,460,P.ink,700);
  ctx.save();ctx.translate(342,487);ctx.rotate(morph*.35);rect(-28,-180,56,mix(300,470,morph),P.ink);ctx.restore();
  const dot=56*(1-morph);rect(314+(56-dot)/2,681+(56-dot)/2,dot,dot,P.ink);
  mono('LOCAL CLI',96,122,43,'#39443e');
  ctx.globalAlpha=out((l-2.4)/.5);mono('"/bash" = "!bash"',96,955,61,P.ink);ctx.globalAlpha=1;
  // The same glyph mask crosses a traveling polarity field; bash never resets.
  ctx.globalCompositeOperation='difference';rect(0,0,W*sweep,H,'#ffffff');ctx.globalCompositeOperation='source-over';
  if(l>2.9){ctx.globalAlpha=out((l-2.9)/.4);rect(1720,301,26,420,P.lime);ctx.globalAlpha=1;}
  if(l>4.55){ctx.globalAlpha=smooth((l-4.55)/.45);rect(0,0,W,H,P.ink);ctx.globalAlpha=1;}
}
function resolveShot(t){
  const l=t-31;scene.background.set(P.ink);camera.position.set(0,0,17);camera.lookAt(0,0,0);
  const scan=out(l/1.7),x=mix(70,1820,scan);
  ctx.save();ctx.beginPath();ctx.rect(70,250,W-140,550);ctx.clip();
  ctx.font='bold 420px Arial';ctx.textBaseline='alphabetic';ctx.textAlign='left';
  ctx.strokeStyle='#2d393a';ctx.lineWidth=2;ctx.strokeText('SSMCP',82,700);
  ctx.save();ctx.beginPath();ctx.rect(0,0,x,H);ctx.clip();ctx.fillStyle=P.paper;ctx.fillText('SSMCP',82,700);ctx.restore();
  ctx.restore();rect(x,290,26,430,P.lime);
  const trail=1-smooth(l/1.7);
  ctx.globalAlpha=trail;for(let i=0;i<4;i++)line(70,470+i*54,x,470+i*54,i===1?P.lime:P.paper,8);ctx.globalAlpha=1;
  revealText('Your tools. One resource tree.',96,899,77,t,32.25,.6,P.lime);
  ctx.globalAlpha=out((l-2)/.4);mono('github.com/LIghtJUNction/ssmcp',96,1000,37,P.muted);ctx.globalAlpha=1;
  if(l>4.55){const q=smooth((l-4.55)/.45);ctx.globalAlpha=q;rect(0,0,W,H,P.ink);ctx.globalAlpha=1;rect(96,448,25,184,P.lime);}
}
window.renderFrame=(time)=>{
  const t=clamp(time,0,35.9999);
  for(const g of Object.values(groups))g.visible=false;
  scene.background.set(P.ink);ctx.clearRect(0,0,W,H);ctx.globalAlpha=1;
  if(t<4)heroShot(t);else if(t<9)mountsShot(t);else if(t<14)routeShot(t);else if(t<21)executeShot(t);else if(t<26)returnShot(t);else if(t<31)scopeShot(t);else resolveShot(t);
  scene.updateMatrixWorld(true);camera.updateMatrixWorld(true);
  renderer.render(scene,camera);
  return {time:t,drawCalls:renderer.info.render.calls,triangles:renderer.info.render.triangles};
};
window.renderPreview=(time)=>{
  const t=((time%9)+9)%9;
  const source=t<1.4?33.4+t*.12:t<4.2?4.4+(t-1.4)*(4/2.8):t<5.8?26.6+(t-4.2)*(2.6/1.6):t<7?18.6+(t-5.8):31+(t-7)*1.25;
  return window.renderFrame(source);
};
window.renderFrame(2.4);window.motionReady=true;
if(new URLSearchParams(location.search).has('play')){const origin=performance.now();function play(now){window.renderFrame((now-origin)/1000%36);requestAnimationFrame(play)}requestAnimationFrame(play)}
