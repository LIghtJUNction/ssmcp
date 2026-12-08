import {chromium} from 'playwright';
import {createServer} from 'node:http';
import {readFile,stat,mkdir,writeFile} from 'node:fs/promises';
import {resolve,extname,dirname} from 'node:path';
import {spawn} from 'node:child_process';
import {fileURLToPath} from 'node:url';

const root=dirname(fileURLToPath(import.meta.url));
const args=process.argv.slice(2);
const val=(key,def)=>args.includes(key)?args[args.indexOf(key)+1]:def;
const plan=JSON.parse(await readFile(resolve(root,'plan.json'),'utf8'));
const width=Number(val('--width',plan.video.width));
const height=Math.round(width*plan.video.height/plan.video.width);
if(width%2||height%2)throw new Error('H.264 output requires even dimensions; use width 960, 1280 or 1920.');
const fps=Number(val('--fps',plan.video.fps));
const preview=args.includes('--preview');
const out=resolve(root,val('--output','output/picture.mp4'));
await mkdir(dirname(out),{recursive:true});
const mime={'.html':'text/html','.mjs':'text/javascript','.js':'text/javascript','.json':'application/json','.svg':'image/svg+xml','.png':'image/png','.mp4':'video/mp4','.gif':'image/gif'};
const server=createServer(async(req,res)=>{
  try{const target=resolve(root,'.'+decodeURIComponent(new URL(req.url,'http://localhost').pathname));if(!target.startsWith(root+'/')&&target!==root)throw Error('path');const file=(await stat(target)).isDirectory()?resolve(target,'index.html'):target;res.setHeader('Content-Type',mime[extname(file)]||'application/octet-stream');res.end(await readFile(file))}catch{res.statusCode=404;res.end('Not found')}
});
await new Promise(r=>server.listen(0,'127.0.0.1',r));
const browser=await chromium.launch({...(process.env.CHROMIUM_PATH?{executablePath:process.env.CHROMIUM_PATH}:{}),headless:true,args:['--no-sandbox','--use-gl=angle','--use-angle=swiftshader','--enable-unsafe-swiftshader','--disable-dev-shm-usage','--hide-scrollbars']});
const page=await browser.newPage({viewport:{width,height},deviceScaleFactor:1});
const errors=[];page.on('pageerror',e=>errors.push(String(e)));page.on('console',m=>{if(m.type()==='error')errors.push(m.text())});
await page.goto(`http://127.0.0.1:${server.address().port}/`);
await page.waitForFunction(()=>window.motionReady,null,{timeout:90000});
const sample=val('--stills',null);
if(sample){
  for(const time of sample.split(',').map(Number)){
    const stats=await page.evaluate(t=>window.renderFrame(t),time);
    const name=resolve(dirname(out),`frame-${String(time).replace('.','_')}.png`);
    await page.screenshot({path:name});console.log(JSON.stringify({path:name,...stats}));
  }
}else{
  const start=Number(val('--start',0));
  const duration=Number(val('--duration',(preview?10:plan.video.duration)-start));
  const ff=spawn('ffmpeg',['-hide_banner','-loglevel','warning','-y','-f','image2pipe','-vcodec','mjpeg','-framerate',String(fps),'-i','pipe:0','-an','-vf','scale=in_range=full:out_range=limited,format=yuv420p','-c:v','libx264','-preset','fast','-crf','17','-pix_fmt','yuv420p','-color_range','tv','-movflags','+faststart',out],{stdio:['pipe','inherit','inherit']});
  const done=new Promise((ok,no)=>{ff.on('exit',c=>c===0?ok():no(Error('ffmpeg exit '+c)));ff.on('error',no)});
  const frames=Math.round(duration*fps);const begin=Date.now();
  for(let i=0;i<frames;i++){
    await page.evaluate(({time,preview})=>preview?window.renderPreview(time):window.renderFrame(time),{time:start+i/fps,preview});
    const b=await page.screenshot({type:'jpeg',quality:96});
    if(!ff.stdin.write(b))await new Promise(r=>ff.stdin.once('drain',r));
    if(i%Math.max(1,Math.round(fps*2))===0)console.log(JSON.stringify({frame:i,total:frames,elapsed_seconds:((Date.now()-begin)/1000).toFixed(1)}));
  }
  ff.stdin.end();await done;console.log(JSON.stringify({output:out,frames,width,height,fps,elapsed_seconds:(Date.now()-begin)/1000}));
}
await browser.close();server.close();
if(errors.length){console.error(JSON.stringify(errors));process.exitCode=1;}
