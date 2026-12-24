import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawn, spawnSync } from 'node:child_process';
import { readVerifiedHelperBundle, verifyHelperBundle, writeVerifiedFileAtomically } from './tunnel-helper.mjs';

const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..');
function run(command,args){return new Promise((resolve,reject)=>{
 const child=spawn(command,args,{cwd:root,stdio:'inherit',windowsHide:true});
 child.on('error',reject);child.on('exit',(code,signal)=>code===0?resolve():reject(new Error(`${command} exited ${code??signal}`)));
});}

function ensureRealDirectory(dir){
 try{
  const fd=fs.openSync(dir,fs.constants.O_RDONLY|(fs.constants.O_NOFOLLOW??0));
  try{
   const stat=fs.fstatSync(fd,{bigint:true});
   const leaf=fs.lstatSync(dir,{bigint:true});
   if(!stat.isDirectory()||!leaf.isDirectory()||leaf.isSymbolicLink()||stat.ino===0n||stat.dev!==leaf.dev||stat.ino!==leaf.ino){
    throw new Error('Invalid helper resources directory');
   }
  }finally{fs.closeSync(fd);}
 }catch(error){
  if(error?.code!=='ENOENT')throw error;
  fs.mkdirSync(dir,{recursive:true});
 }
}

export function stageProduct(source,output,extension,notices,license,helper,options={}){
 const{onBeforeStageVerify}=options;
 // The hosted tunnel helper is not part of the product (MP-R1-WP09.8, O4). Its
 // verified staging stays for a later return; main() passes no helper, and then
 // any helper file in the package is refused below.
 const verifiedBundle=helper?readVerifiedHelperBundle(helper.directory,helper.pin):null;
 fs.mkdirSync(output,{recursive:true});
 const exe=process.platform==='win32'?'.exe':'';
 for(const name of [`mind-place${exe}`,`mind-place-capture-host${exe}`]){
  const file=path.join(source,name);if(!fs.statSync(file).isFile())throw new Error(`Missing product ${name}`);
  fs.copyFileSync(file,path.join(output,name));
 }
 fs.cpSync(extension,path.join(output,'extension'),{recursive:true,filter:source=>!fs.lstatSync(source).isSymbolicLink()});
 fs.copyFileSync(notices,path.join(output,'THIRD-PARTY-NOTICES.txt'));
 fs.copyFileSync(license,path.join(output,'LICENSE'));
 if(helper&&verifiedBundle){
  if(helper.pin.executable.name!=='tunnel-client.exe')throw new Error('Unexpected helper executable name');
  const hook=onBeforeStageVerify?{onBeforeVerify:onBeforeStageVerify}:undefined;
  writeVerifiedFileAtomically(path.join(output,helper.pin.executable.name),verifiedBundle.executable,helper.pin.executable.sha256,helper.pin.executable.bytes,hook);
  const tunnelDir=path.join(output,'tunnel');
  ensureRealDirectory(tunnelDir);
  for(const [name,hash] of Object.entries(helper.pin.resources)){
   const resourceTarget=path.join(tunnelDir,name);
   if(path.basename(name)!==name||name==='receipt.json')throw new Error('Unexpected tunnel helper resource name');
   writeVerifiedFileAtomically(resourceTarget,verifiedBundle.resources.get(name),hash,undefined,hook);
  }
  writeVerifiedFileAtomically(path.join(tunnelDir,'receipt.json'),verifiedBundle.receipt,verifiedBundle.receiptSha256,verifiedBundle.receipt.length,hook);
  verifyHelperBundle(output,helper.pin,'tunnel');
 }
 const manifest=JSON.parse(fs.readFileSync(path.join(output,'extension/manifest.json'),'utf8'));
 if(manifest.content_scripts?.length||manifest.host_permissions?.length)throw new Error('Capture package cannot contain unconditional page scripts or host access');
 if(JSON.stringify(manifest.optional_host_permissions)!==JSON.stringify(['https://chatgpt.com/*','https://claude.ai/*','https://gemini.google.com/*']))throw new Error('Only optional ChatGPT, Claude and Gemini origin access may be packaged');
 if(manifest.background?.service_worker!=='worker.mjs'||manifest.background?.type!=='module'||Object.keys(manifest.background).length!==2)throw new Error('Only the explicit manual-capture worker can be packaged');
 if(JSON.stringify(manifest.permissions)!==JSON.stringify(['activeTab','scripting','nativeMessaging','storage']))throw new Error('Unexpected capture permissions');
 const files=[];
 function walk(dir){for(const entry of fs.readdirSync(dir,{withFileTypes:true})){const file=path.join(dir,entry.name);if(entry.isDirectory())walk(file);else if(entry.isFile())files.push({path:path.relative(output,file).replaceAll('\\','/'),bytes:fs.statSync(file).size});else throw new Error('Unexpected package link or special file');}}
 walk(output);
 const helperFiles=new Set(helper?['tunnel-client.exe',...Object.keys(helper.pin.resources).map(name=>`tunnel/${name}`),'tunnel/receipt.json']:[]);
 if(files.some(f=>!helperFiles.has(f.path)&&(/app\.asar|cloudflared|tunnel-client|node_modules|node-pty|koffi|tree-sitter|pets\//i.test(f.path)||f.path.startsWith('tunnel/'))))throw new Error('Unexpected legacy payload found in reader package. Delete the old output folder and build again.');
 const receipt={date:new Date().toISOString(),platform:process.platform,arch:process.arch,bytes:files.reduce((n,f)=>n+f.bytes,0),files};
 fs.mkdirSync(path.join(root,'outputs'),{recursive:true});fs.writeFileSync(path.join(root,'outputs/lean-package-footprint.json'),JSON.stringify(receipt,null,2)+'\n');
 console.log(`Reader payload: ${(receipt.bytes/1e6).toFixed(2)} MB (${(receipt.bytes/1048576).toFixed(2)} MiB); ${files.length} files`);
 return receipt;
}

async function main(){
 const [operation,...args]=process.argv.slice(2);
 if(!['dev','build'].includes(operation))throw new Error('Usage: node scripts/tauri.mjs dev|build [Tauri arguments]');
 if(args.some(a=>a==='--target'||a.startsWith('--target=')))throw new Error('This wrapper builds the native host architecture; cross compilation is not configured');
 const version=spawnSync('rustc',['-vV'],{encoding:'utf8',windowsHide:true});if(version.status!==0)throw new Error('Rust compiler is unavailable');
 const triple=version.stdout.match(/^host:\s*(.+)$/m)?.[1].trim();if(!triple)throw new Error('Cannot determine Rust target');
 const profile=operation==='build'?'release':'debug';
 await run('cargo',['build','-p','mind-place-capture-host',...(profile==='release'?['--release']:[])]);
 const exe=process.platform==='win32'?'.exe':'';
 const source=path.join(root,'target',profile);fs.mkdirSync(path.join(root,'src-tauri/binaries'),{recursive:true});
 fs.copyFileSync(path.join(source,`mind-place-capture-host${exe}`),path.join(root,'src-tauri/binaries',`mind-place-capture-host-${triple}${exe}`));
 await run(process.execPath,[path.join(root,'scripts/generate-notices.mjs')]);
 await run(process.execPath,[path.join(root,'node_modules/@tauri-apps/cli/tauri.js'),operation,...args]);
 if(operation==='build')stageProduct(source,path.join(root,'release',`${process.platform}-${process.arch}`),path.join(root,'extension'),path.join(root,'THIRD-PARTY-NOTICES.txt'),path.join(root,'LICENSE'));
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url))main().catch(error=>{console.error(error.message);process.exitCode=1;});
