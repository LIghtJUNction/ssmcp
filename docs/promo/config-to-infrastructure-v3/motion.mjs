import * as THREE from 'three';
import {GLTFLoader} from 'three/addons/loaders/GLTFLoader.js';
import {RoomEnvironment} from 'three/addons/environments/RoomEnvironment.js';

// Geometry and typography are authored in Blender. This clock controls the
// final physically based render without depending on browser wall time.
const plan = await fetch('./plan.json').then(r=>r.json());
const stage = await fetch('./output/stage-metadata.json').then(r=>r.json());
const scene = new THREE.Scene();
scene.background = new THREE.Color('#f0f2ef');
const renderer = new THREE.WebGLRenderer({canvas:document.querySelector('#stage'),antialias:true,alpha:false,preserveDrawingBuffer:true});
renderer.setSize(innerWidth,innerHeight,false);
renderer.setPixelRatio(1);
renderer.outputColorSpace = THREE.SRGBColorSpace;
renderer.toneMapping = THREE.ACESFilmicToneMapping;
renderer.toneMappingExposure = 1.15;
renderer.shadowMap.enabled = true;
renderer.shadowMap.autoUpdate = false;
renderer.shadowMap.type = THREE.PCFSoftShadowMap;
const pmrem = new THREE.PMREMGenerator(renderer);
const env = new RoomEnvironment();
scene.environment = pmrem.fromScene(env,.04).texture;
scene.environmentIntensity = .55;
env.dispose();
const hemi = new THREE.HemisphereLight('#ffffff','#b9c4cd',1.7);
scene.add(hemi);
const keyLight = new THREE.DirectionalLight('#ffffff',3.2);
keyLight.position.set(-3,18,12);
keyLight.castShadow = true;
keyLight.shadow.mapSize.set(2048,2048);
Object.assign(keyLight.shadow.camera,{left:-17,right:17,top:18,bottom:-18,near:1,far:70});
keyLight.shadow.bias = -.00018;
keyLight.shadow.normalBias = .015;
keyLight.shadow.radius = 3;
scene.add(keyLight);
const rim = new THREE.DirectionalLight('#d9e5ff',1.4);
rim.position.set(10,10,-10);scene.add(rim);
const camera = new THREE.PerspectiveCamera(35,innerWidth/innerHeight,.05,240);
camera.filmGauge = 36;

const asset = await new GLTFLoader().loadAsync('./output/ssmcp-stage.glb');
scene.add(asset.scene);
const byName = new Map();
asset.scene.traverse(o=>{
  byName.set(o.name,o);
  if(o.isMesh){
    o.castShadow = /case|housing|Phone_body|Phone_plinth|Server_tower|Gateway_(left|right|lintel|base)|Mounted_route|Configuration_sheet|Port_carries/.test(o.name);
    o.userData.casts = o.castShadow;
    o.receiveShadow = true;
    o.material = o.material.clone();
    o.material.transparent = true;
    o.material.forceSinglePass = true;
    o.material.roughness = Math.max(.28,o.material.roughness);
    if(o.name==='Stage'){
      o.material.color.set('#e8ece7');o.material.metalness=0;o.material.roughness=.85;
    }
  }
});
const sanitize=n=>n.replace(/\s/g,'_').replace(/[\[\].:\/]/g,'');
const get=n=>{const o=byName.get(n)||byName.get(sanitize(n));if(!o)throw new Error(`Missing authored object: ${n}`);return o;};
const B=([x,y,z])=>new THREE.Vector3(x,z,-y);
const clamp=(x,a=0,b=1)=>Math.min(b,Math.max(a,x));
const smooth=x=>{x=clamp(x);return x*x*(3-2*x);};
const out=x=>1-(1-clamp(x))**4;
const lerp=(a,b,p)=>a+(b-a)*p;
const blend=(a,b,p)=>B(a).lerp(B(b),p);
const setB=(o,p)=>o.position.copy(B(p));
const show=(o,yes=true)=>o.visible=yes;
const alpha=(o,a)=>o.traverse(n=>{
  if(n.isMesh){n.material.transparent=true;n.material.opacity=a;n.material.depthWrite=a>.98;n.castShadow=Boolean(n.userData.casts)&&a>.02;}
});
const pose=(pos,target,lens=45)=>{camera.position.copy(pos);camera.lookAt(target);camera.setFocalLength(lens);camera.updateProjectionMatrix();};
const cam=(pos,target,lens=45)=>pose(B(pos),B(target),lens);

const system=get('Actual role relationships');
const config=get('Configuration becomes routes');
const laptop=get('Publisher light laptop');
const phone=get('Publisher phone');
const server=get('Publisher server');
const gateway=get('Receiver ssmcpd gateway');
const client=get('MCP client');
const laptopConfig=get('Local bash mapping');
const command=get('Observed command on laptop');
const laptopOwner=get('Laptop owner');
const laptopMounts=get('Laptop mounts');
const shellLabel=get('Laptop shell identity');
const stdout=get('Observed stdout on laptop');
const returned=get('Returned value at client');
const selected=get('Selected route sweep');
const selectedLabel=get('Selected complete path');
const packet=get('Selected request carrier');
const https=get('HTTPS transport identity');
setB(https,[-3.6,-3.25,.025]);
const ports=['server/notes','phone/files','light/bash'].map(n=>get('Mounted route '+n));
const labels=['server/notes','phone/files','light/bash'].map(n=>get('Route label '+n));
const configKey=get('Mount key notes');
const configValue=get('Resource reference value');
const configEq=get('Mount assignment');
const configRail=get('Port carries source key notes');
const configUnderline=get('Correspondence underline notes');
const oldBinding=get('Mount becomes an interface');
show(oldBinding,false);
const baseMaterial = ports[0].material.clone();
const textInk = configKey.material.clone();
const textWhite = labels[0].material.clone();

const paths = stage.paths;
const outPath = stage.out_path;
const routeMaterial=new THREE.MeshStandardMaterial({color:'#245aff',metalness:.32,roughness:.28,emissive:'#123cc5',emissiveIntensity:.13,transparent:true});
function route(name,points,radius,parent=system){
  const curve=new THREE.CatmullRomCurve3(points.map(B),false,'centripetal');
  const geometry=new THREE.TubeGeometry(curve,160,radius,8,false);
  const mesh=new THREE.Mesh(geometry,routeMaterial.clone());mesh.name=name;
  mesh.castShadow=false;mesh.receiveShadow=true;parent.add(mesh);
  return {mesh,curve,total:geometry.index.count,grow(p){geometry.setDrawRange(0,Math.max(0,Math.floor(clamp(p)*160))*8*6);}};
}
for(let i=0;i<3;i++)show(get(`Publisher ${i} HTTPS stream`),false);
show(get('One MCP endpoint stream'),false);
const routes=paths.map((p,i)=>route('Animated HTTPS '+i,p,.075));
const uplink=route('One animated MCP endpoint',outPath,.1);
scene.updateMatrixWorld(true);
const declarationRight = new THREE.Box3().setFromObject(get('Resource declaration')).max.x;
const valueRight = new THREE.Box3().setFromObject(configValue).max.x;
const arcRight = Math.max(declarationRight,valueRight)+1.2;
const binding=route('Registered resource resolves by name',[[declarationRight+.15,-.12,7.9],[arcRight,-.12,7.9],[arcRight,-.12,3.1],[valueRight+.15,-.12,3.1]],.055,config);
const connection=route('Assignment becomes a physical connection',[[-4.2,-1.0,3.1],[-3.55,-.65,3.1],[-3.0,-.07,3.1]],.06,config);
const pulses=routes.map((r,i)=>{
  const p=packet.clone();p.material=new THREE.MeshStandardMaterial({color:'#fafcfe',metalness:.1,roughness:.25,emissive:'#507aff',emissiveIntensity:.15});
  p.name='Publisher signal '+i;system.add(p);return p;
});
const reset=()=>{
  system.visible=true;config.visible=false;alpha(config,1);alpha(system,1);
  setB(laptop,[-7,-2.6,.12]);setB(phone,[-4.5,4.1,.12]);setB(server,[-9.4,5.7,.12]);setB(gateway,[1.4,.4,.08]);setB(client,[8.5,-.1,.12]);
  config.position.set(0,0,0);config.rotation.set(0,0,0);
  for(const o of [shellLabel,command,stdout,returned,selected,selectedLabel,packet,...pulses])show(o,false);
  show(laptopConfig);show(laptopOwner);show(laptopMounts);show(https);for(const o of [...ports,...labels])show(o);
  for(const r of [...routes,uplink]){r.grow(1);r.mesh.material.opacity=1;r.mesh.material.transparent=true;}
  for(const p of ports)p.material.copy(baseMaterial);
  selected.scale.set(1,1,1);selectedLabel.scale.set(1,1,1);
  configRail.visible=false;configRail.scale.set(1,1,1);setB(configRail,[-6.25,-.2,3.1]);
  setB(configKey,[-8.1,-.04,3.1]);configKey.material.copy(textInk);configKey.visible=true;
  setB(configValue,[-2.7,-.04,3.1]);show(configEq);show(configUnderline,false);show(oldBinding,false);
  binding.grow(0);connection.grow(0);binding.mesh.visible=true;connection.mesh.visible=true;
  // Export includes all geometry; these replaced native curves stay hidden.
  for(let i=0;i<3;i++)show(get(`Publisher ${i} HTTPS stream`),false);
  show(get('One MCP endpoint stream'),false);
};

const wide=[12.5,-29,18.5], wideTarget=[-.4,1.1,2.0];
const configFront=[0,-23.3,6.0], configAim=[0,0,5.8], configThree=[4.6,-24,8.7];
let shadowState=null;
function animate(t){
  t=clamp(t,0,plan.video.duration-1/plan.video.fps);
  reset();
  if(t<6.8){
    const p=smooth((t-1.3)/2.5);
    pose(blend([-6.7,-8.7,3.3],wide,p),blend([-7,-1.32,1.9],wideTarget,p),lerp(52,45,p));
    gateway.position.y=.08-7*(1-out((t-.55)/1.1));
    phone.position.y=.12-5*(1-out((t-.9)/1.2));
    server.position.y=.12-5*(1-out((t-1.25)/1.2));
    client.position.y=.12-5*(1-out((t-1.6)/1.2));
    routes.forEach((r,i)=>r.grow(out((t-[3.2,4.1,5][i]+.25)/.65)));
    uplink.grow(out((t-5.7+.2)/.65));
    https.visible=t>3.05;
    if(t>3.2&&t<3.95){packet.visible=true;packet.position.copy(routes[0].curve.getPoint(clamp((t-3.2)/.75)));}
  }else if(t<15.8){
    system.visible=false;config.visible=true;
    const intro=smooth((t-6.8)/.7);
    pose(blend([0,-22.4,6.8],configFront,intro),B(configAim),44);
    binding.grow(out((t-8.2)/1.25));
    if(t>=10.3){
      const q=smooth((t-10.3)/2.5),r=out((t-10.6)/1.15);
      pose(blend(configFront,configThree,q),blend(configAim,[0,0,5.4],q),44);
      configRail.visible=r>.05;
      configRail.scale.y=Math.max(.01,r);
      setB(configRail,[-6.25,-.20-r*.55,3.1]);
      setB(configKey,[-8.1+r*.25,-.04-r*1.0,3.1]);
      if(r>.3)configKey.material.copy(textWhite);
      configEq.visible=r<.7;
      connection.grow(smooth((t-11.15)/.6));
    }
    if(t>=13.1){
      const p=smooth((t-13.1)/2.7);
      system.visible=true;
      const reveal=smooth((t-13.35)/1.1);
      alpha(system,reveal);
      // A single server-owned /notes interface survives the representation change.
      // The frame, namespace and other independently owned device routes arrive around it.
      ports[0].visible=p>.995;
      const rest=1-smooth((t-13.1)/.9);
      alpha(config,rest);
      alpha(configRail,1);alpha(configKey,1-smooth((p-.65)/.35));
      labels[0].visible=p>.65;alpha(labels[0],smooth((p-.65)/.35));
      configRail.position.copy(blend([-6.25,-.75,3.1],[1.4,.48,4.43],p));
      configRail.scale.set(lerp(1,3.72/4.7,p),lerp(1,.81/1.15,p),lerp(1,.3/.28,p));
      configKey.position.copy(blend([-7.85,-1.04,3.1],[.02,.285,4.43],p));
      pose(blend(configThree,wide,p),blend([0,0,5.4],wideTarget,p),lerp(44,45,p));
      routes.forEach((r,i)=>r.grow(out((t-14.3-i*.14)/.7)));
      uplink.grow(out((t-14.7)/.6));
    }
  }else if(t<21){
    const p=smooth((t-15.8)/5.2);
    pose(blend(wide,[7.5,-28.8,15.8],p),B([-.4,1.1,2]),45);
    routes.forEach((r,i)=>{
      const u=(t-16.1-i*.48)/2.15;
      if(u>0&&u<1){pulses[i].visible=true;pulses[i].position.copy(r.curve.getPoint(u));}
    });
  }else if(t<28.5){
    labels[2].visible=false;selected.visible=true;selectedLabel.visible=true;
    selected.scale.x=Math.max(.001,out((t-21.6)/.5));
    selectedLabel.visible=t>=21.65;
    if(t<24.8){
      const p=smooth((t-21)/1.1);
      pose(blend([7.5,-28.8,15.8],[2,-14.2,6.4],p),blend([-.4,1.1,2],[1.4,.4,3.4],p),lerp(45,51,p));
      if(t>=22.9){packet.visible=true;packet.position.copy(uplink.curve.getPoint(1-clamp((t-22.9)/1.4)));}
    }else{
      const p=smooth((t-24.8)/.7);
      pose(blend([2,-14.2,6.4],[-7,-8,3.1],p),blend([1.4,.4,3.4],[-7,-1.3,1.95],p),lerp(51,52,p));
      laptopConfig.visible=false;laptopOwner.visible=false;laptopMounts.visible=false;shellLabel.visible=true;command.visible=t>=25.3;stdout.visible=t>=26.4;
      if(t<25.5){packet.visible=true;packet.position.copy(routes[0].curve.getPoint(1-clamp((t-24.8)/.7)));}
    }
  }else{
    laptopConfig.visible=false;laptopOwner.visible=false;laptopMounts.visible=false;shellLabel.visible=true;command.visible=true;stdout.visible=true;
    const p=smooth((t-28.5)/4.5);
    pose(blend([-7,-8,3.1],wide,p),blend([-7,-1.3,1.95],wideTarget,p),lerp(52,45,p));
    if(t<31.4){packet.visible=true;packet.position.copy(t<30.3?routes[0].curve.getPoint(clamp((t-28.5)/1.8)):uplink.curve.getPoint(clamp((t-30.3)/1.1)));}
    returned.visible=t>=31.4;
    // The camera settles at 33s; retain the resolved architecture for 3s.
    if(t>=33)cam(wide,wideTarget,45);
  }
  scene.updateMatrixWorld(true);
  const shadowKey=t<3.3?t:t<6.8?'opening':t<10.6?'config':t<15.8?t:'system';
  renderer.shadowMap.needsUpdate=shadowKey!==shadowState;shadowState=shadowKey;
  renderer.render(scene,camera);
  return {time:t,width:innerWidth,height:innerHeight,drawCalls:renderer.info.render.calls,triangles:renderer.info.render.triangles,bindingOpacity:binding.mesh.material.opacity,connectionOpacity:connection.mesh.material.opacity};
}
window.renderFrame=animate;
window.renderPreview=t=>{
  // A matched resolved state brackets this ten-second explanatory loop.
  // Both endpoint states have the same camera, configuration and connections.
  const x=((t%10)+10)%10;
  const at=x<1.6?6.6:x<4.8?7.6+(x-1.6):x<8.3?10.8+(x-4.8)*(5/3.5):15.8;
  return animate(at);
};
window.motionReady=true;
animate(0);
