import { test } from 'node:test';
import assert from 'node:assert/strict';
import { downloadRequest, handoff } from '../extensions/syphon/handoff.js';
import { withBrowserContext } from '../extensions/syphon/request-context.js';
function api({enabled=true,permission=true,fail=false}={}) {
 const state={useBrowserSignin:enabled},sent=[],reads=[];
 return {state,sent,reads,permissions:{contains:async()=>permission},cookies:{getAll:async q=>{reads.push(q);return [{name:'session',value:'test-login-secret',domain:'site.test',path:'/',secure:true,hostOnly:true},{name:'partition',value:'partition-secret',domain:'site.test',path:'/',partitionKey:{topLevelSite:'https://other.test'}}];}},
 storage:{local:{get:async key=>({[key]:structuredClone(state[key])}),set:async v=>Object.assign(state,structuredClone(v))}},
 runtime:{sendNativeMessage:async(_,request)=>{sent.push(request);assert.equal(JSON.stringify(state).includes('test-login-secret'),false);if(fail)throw Error('offline');return{version:1,requestId:request.requestId,status:'accepted',taskId:'task',message:'Saved'};}},
 action:{setBadgeText:async()=>{},setBadgeBackgroundColor:async()=>{},setTitle:async()=>{}}};
}
test('sign-in is opt-in and never reads cookies while disabled',async()=>{const mock=api({enabled:false});const request=downloadRequest('https://site.test/file');await handoff(mock,request);assert.equal(mock.reads.length,0);assert.equal(mock.sent[0].context,undefined);});
test('original page survives handoff with browser sign-in enabled or disabled',async()=>{
 for(const enabled of [false,true]) {
  const mock=api({enabled}),page='https://page.test/watch/episode?part=2';
  await handoff(mock,downloadRequest('https://site.test/video.mp4',undefined,{sourcePage:page}));
  assert.equal(mock.sent[0].sourcePage,page);
 }
});
test('matching cookies and scoped referrer travel only in native message',async()=>{const mock=api();const request=downloadRequest('https://site.test/file',undefined,{sourcePage:'https://page.test/watch?secret=page-token#fragment'});await handoff(mock,request);assert.deepEqual(mock.reads,[{url:request.url}]);assert.equal(mock.sent[0].context.cookies.length,1);assert.equal(mock.sent[0].context.referrer,'https://page.test/');assert.equal(JSON.stringify(mock.state).includes('test-login-secret'),false);assert.equal(mock.state.lastHandoff.request.action,'status');});
test('uncertain retry reacquires cookies and never saves credentials',async()=>{const mock=api({fail:true}),request=downloadRequest('https://site.test/file');await handoff(mock,request);assert.equal(mock.state.lastHandoff.request.context,undefined);assert.equal(JSON.stringify(mock.state).includes('test-login-secret'),false);await handoff(mock,mock.state.lastHandoff.request);assert.equal(mock.reads.length,2);assert.equal(mock.sent[0].requestId,mock.sent[1].requestId);});
test('declined permissions keep browser fallback and do not call native host',async()=>{const mock=api({permission:false}),request=downloadRequest('https://site.test/file');const response=await handoff(mock,request);assert.equal(response.status,'unavailable');assert.equal(mock.reads.length,0);assert.equal(mock.sent.length,0);});
test('opted-in media handoffs acquire scoped cookies without saving them',async()=>{const mock=api();for(const request of [downloadRequest('https://site.test/master.m3u8',undefined,{format:'mp4'}),downloadRequest('https://www.youtube.com/watch?v=BaW_jenozKc')]){const wire=await withBrowserContext(mock,request);assert.equal(wire.context.url,request.url);assert.equal(wire.context.cookies.length,1);}assert.equal(mock.reads.length,2);assert.equal(JSON.stringify(mock.state).includes('test-login-secret'),false);});
test('caller-provided context is discarded and oversized sign-in data is rejected',async()=>{const mock=api({enabled:false});const result=await withBrowserContext(mock,{...downloadRequest('https://site.test/file'),context:{cookies:[{value:'injected'}]}});assert.equal(result.context,undefined);const large=api();large.cookies.getAll=async()=>Array.from({length:65},(_,i)=>({name:'n'+i,value:'x',domain:'site.test',path:'/'}));await assert.rejects(withBrowserContext(large,downloadRequest('https://site.test/file')));});
test('opted-in media inspection acquires fresh cookies while activation cannot',async()=>{const mock=api();const result=await withBrowserContext(mock,{version:1,action:'media-inspect',requestId:'inspection',url:'https://site.test/watch'});assert.equal(result.context.cookies.length,1);assert.equal((await withBrowserContext(mock,{action:'activate'})).context,undefined);assert.equal(mock.reads.length,1);});
test('one cookie Syphon cannot carry is left out instead of failing the request',async()=>{
 const cookie=(name,value,more={})=>({name,value,domain:'.x.com',path:'/',secure:true,hostOnly:false,...more});
 const mock=api();mock.cookies.getAll=async()=>[cookie('auth_token','made-up'),cookie('personalization_id','"v1_VNPIYj3NYEjXWY4lhMbIcA=="'),cookie('g_state','{"i_l":0,"i_ll":1}'),
  cookie('','unnamed'),cookie('odd name','x'),cookie('accent','caf\u00e9'),cookie('tab','a\tb'),cookie('semi','a;b'),cookie('path','x',{path:'/a\u0001'})];
 const wire=await withBrowserContext(mock,{version:1,action:'media-inspect',requestId:'inspection',url:'https://x.com/a/status/1'});
 assert.deepEqual(wire.context.cookies.map(c=>c.name),['auth_token','personalization_id','g_state']);
 assert.equal(wire.context.cookies[1].value,'"v1_VNPIYj3NYEjXWY4lhMbIcA=="');
});
test('a page address too long for Syphon is shortened to its site',async()=>{
  // The app's helper refuses the whole request when the address is over 2,048 characters.
  const page=length=>'https://site.test/'.padEnd(length,'p');
  const sent=async sourcePage=>(await withBrowserContext(api(),downloadRequest('https://site.test/file',undefined,{sourcePage}))).context.referrer;
  assert.equal(await sent(page(2048)),page(2048));
  assert.equal(await sent(page(2049)),'https://site.test/');
});
test('a cookie path too long for Syphon is left out instead of failing the request',async()=>{
  const mock=api(),cookie=path=>({name:'a',value:'b',domain:'site.test',path,secure:true,hostOnly:true});
  mock.cookies.getAll=async()=>[cookie('/'),cookie('/'.padEnd(2048,'p')),cookie('/'.padEnd(2049,'p'))];
  const sent=await withBrowserContext(mock,downloadRequest('https://site.test/file'));
  assert.deepEqual(sent.context.cookies.map(c=>c.path.length),[1,2048]);
});
