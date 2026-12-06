import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile, readdir} from 'node:fs/promises';
import {resolve, join, extname} from 'node:path';
import {createRequire} from 'node:module';
import {fileURLToPath} from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const require = createRequire(join(root, 'platform/retrom/package.json'));
const {chromium} = require('playwright');
const output = resolve(process.argv[2]);
const fork = JSON.parse(await readFile(join(root, 'retrom-fork.json')));
const core = fork.adapterAbi.replace('-host-v1', '');
const fixture = {};
if (core === 'softpal') {
  fixture['archive.dat'] = [46];
  fixture['Script.src'] = [83,118,50,48,0,0,0,0,12,0,0,0,21,0,1,0];
  for (const name of ['File.dat','Text.dat','Mem.dat','Point.dat']) fixture[name] = [];
} else {
  for (const name of await readdir(join(root, 'tests/fixtures/render'))) {
    fixture[name] = [...await readFile(join(root, 'tests/fixtures/render', name))];
  }
}
const html = `<!doctype html><link rel="icon" href="data:,"><canvas tabindex="0"></canvas><iframe></iframe>
<script type="module">
window.failures=[];
try {
 if(${core==='softpal'}){const {checkRenderer}=await import('/renderer-tests/renderer.browser-test.mjs');checkRenderer();}
 if(typeof WebAssembly.Suspending!=='function')throw new Error('JSPI_REQUIRED');
 const fixture=${JSON.stringify(fixture)}, foreign=document.querySelector('iframe').contentWindow;
 const {create}=await import('/${core}.mjs');
 if(${core==='softpal'}){const {checkBridge}=await import('/renderer-tests/bridge.browser-test.mjs');await checkBridge(create);}
 let reads=0,exited=false;
 const game=await create({canvas:document.querySelector('canvas'),identity:'a'.repeat(64),
  files:Object.entries(fixture).map(([path,data])=>({path,sizeBytes:data.length})),
  readFile:async(path,offset,length)=>{reads++;const bytes=foreign.Uint8Array.from(fixture[path].slice(offset,offset+length));
   if(bytes instanceof Uint8Array||length>262144||bytes.length!==length)throw new Error('READ_CONTRACT_INVALID');return bytes;},
  engineURL:new URL('/${core}-engine.mjs',location).href,wasmURL:new URL('/${core}.wasm',location).href,
  fontURL:new URL('/font.ttf',location).href,onExit:()=>{exited=true},onFailure:error=>window.failures.push(String(error))});
 for(let i=0;i<200&&game.frames()<3&&!exited&&!window.failures.length;i++)await new Promise(r=>setTimeout(r,20));
 if(!reads||game.frames()<1||window.failures.length)throw new Error('BROWSER_BOOT_FAILED:'+window.failures.join(','));
 if(game.status().progress)throw new Error('PLACEHOLDER_SAVE');
 await game.close();window.result={frames:game.frames(),reads};
}catch(error){window.failures.push(String(error));window.result={error:String(error)};}
</script>`;
const server = createServer(async (request, response) => {
  try {
    const name = decodeURIComponent(new URL(request.url, 'http://localhost').pathname).slice(1);
    if (!name) {response.setHeader('Content-Type', 'text/html'); response.end(html); return;}
    if (core==='softpal' && ['renderer-tests/renderer.mjs','renderer-tests/renderer.browser-test.mjs','renderer-tests/bridge.browser-test.mjs'].includes(name)) {response.setHeader('Content-Type','text/javascript');response.end(await readFile(join(root,'platform/retrom',name.split('/')[1])));return;}
    if (name.includes('/') || name.includes('..')) {response.writeHead(404); response.end(); return;}
    response.setHeader('Content-Type', {'.mjs':'text/javascript','.wasm':'application/wasm','.ttf':'font/ttf'}[extname(name)] ?? 'application/octet-stream');
    response.end(await readFile(join(output, name)));
  } catch {response.writeHead(404); response.end();}
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
let browser;
try {
  browser = await chromium.launch({headless:true,
    ...(process.env.RETROM_CHROME_EXECUTABLE ? {executablePath:process.env.RETROM_CHROME_EXECUTABLE} : {}),
    args:['--no-sandbox','--autoplay-policy=no-user-gesture-required']});
  const page = await browser.newPage(), errors = [], logs = [];
  page.on('console', message => logs.push(message.text()));
  page.on('pageerror', error => errors.push(String(error)));
  await page.goto('http://127.0.0.1:' + server.address().port);
  await page.waitForFunction(() => window.result, null, {timeout:60000});
  const result = await page.evaluate(() => ({result:window.result,failures:window.failures}));
  assert.deepEqual(errors, []); assert.deepEqual(result.failures, [], logs.slice(-12).join('\n'));
  console.log('Browser startup and foreign-realm reads verified:', JSON.stringify(result.result));
} finally {await browser?.close(); await new Promise(resolve => server.close(resolve));}
