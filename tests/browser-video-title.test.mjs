import {test} from 'node:test';import assert from 'node:assert/strict';
import {readableVideoTitle,resolveVideoTitle,pageTitleCandidates} from '../extensions/syphon/video-title.js';
import {createRequire} from 'node:module';import fs from 'node:fs/promises';
const {JSDOM}=createRequire(new URL('../.tools/extension-test/package.json',import.meta.url))('jsdom');
test('numeric player IDs are replaced by real metadata titles',()=>{assert.equal(readableVideoTitle(['620526','Video','  The Pilot  ']),'The Pilot');assert.equal(readableVideoTitle(['abcdef0123456789abcdef0123456789']),'');});
test('embedded player resolves surrounding page metadata and rejects stale navigation',async()=>{const sender={tab:{id:7,url:'https://site.test/watch'},frameId:2};let url=sender.tab.url;const api={scripting:{executeScript:async args=>{assert.deepEqual(args.target,{tabId:7,frameIds:[0]});return [{result:['The episode title']}];}},tabs:{get:async()=>({url,title:'Page',incognito:false})}};assert.equal(await resolveVideoTitle(api,sender,['620526']),'The episode title');url='https://site.test/other';assert.equal(await resolveVideoTitle(api,sender,['620526']),'');});
test('local media title avoids unnecessary frame access and inaccessible parents use browser tab title',async()=>{const sender={tab:{id:7,url:'https://site.test/watch',title:'The parent episode'}};const api={scripting:{executeScript:async()=>{throw Error('Frame unavailable')}}};assert.equal(await resolveVideoTitle(api,sender,['Real local title']),'Real local title');assert.equal(await resolveVideoTitle(api,sender,['620526']),'The parent episode');});
test('page title lookup reads media metadata and bounded JSON-LD without executing it',()=>{const dom=new JSDOM('<title>620526</title><script type="application/ld+json">{"@type":"VideoObject","name":"A proper title"}</script><h1>Episode</h1>',{runScripts:'outside-only'});try{const rows=dom.window.eval('('+pageTitleCandidates.toString()+')()');assert.equal(readableVideoTitle(rows),'A proper title');}finally{dom.window.close();}});
test('player-specific structured data and readable metadata replace numeric iframe titles',async()=>{const dom=new JSDOM('<title>620526</title><meta property="og:title" content="A proper episode"><video src="/video.mp4"></video>',{url:'https://fixture.test/embed/620526',runScripts:'outside-only'});try{dom.window.eval(await fs.readFile(new URL('../extensions/syphon/media-model.js',import.meta.url),'utf8'));const m=dom.window.SyphonMedia;assert.equal(m.readableTitle(m.titleCandidates(dom.window.document.querySelector('video'))),'A proper episode');}finally{dom.window.close();}});

test('direct file URL titles use the decoded leaf and preserve spelling',async()=>{
 const url="https://dn720409.ca.archive.org/0/items/the-suite-life-of-zack-cody-s-01-e-09-band-in-boston/That%27s%20So%20Raven_S02E08_Blue%20in%20the%20Face.mp4";
 const expected="That's So Raven_S02E08_Blue in the Face.mp4";
 const dom=new JSDOM('',{runScripts:'outside-only'});
 try{dom.window.eval(await fs.readFile(new URL('../extensions/syphon/media-model.js',import.meta.url),'utf8'));
 for(const value of [url,url.replace('https://',''),url+'?token=secret#fragment']) {
 assert.equal(readableVideoTitle([value]),expected);assert.equal(dom.window.SyphonMedia.readableTitle([value]),expected);
 }
 assert.equal(readableVideoTitle(['https://example.test/watch?id=1','Real title']),'Real title');
 assert.equal(readableVideoTitle(['https://example.test/song%2520name.mp4']),'song%20name.mp4');
 assert.equal(readableVideoTitle(['https://example.test/bad%ZZ.mp4']),'bad%ZZ.mp4');
 }finally{dom.window.close();}
});
