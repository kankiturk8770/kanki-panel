// ==================================================================== updating the panel and every server
// (3.62) every server at once, live: one line per server (its flag, its version now) that turns into a green tick when
// the server runs the new version; the panel asks all of them at the same moment
var UPD={t:0,until:0,target:'',res:null},UPD_MAX=15*60000,UPD_EVERY=4000;
// again = nothing new waits: the same version is installed once more
function updateAll(again){modal(mhead(t(again?'Install the same version again?':'Update all'))+'<p class="kask">'+t('The panel, then the agent of every server: each one restarts once, and the users reconnect within seconds.')+'</p>'+
  swField('ua_os',t('The operating systems too'),false,t('Installs the waiting Ubuntu updates on every server. A server that then needs a restart says so.'))+mfoot('ua_go',t(again?'Install again':'Update all'),{warn:again}));
 $('#ua_go').onclick=function(){var os=$('#ua_os').checked,me=this;me.disabled=true;(os?api('GET','/api/servers').then(function(d){return Promise.all((d.servers||[]).map(function(s){return api('POST','/api/servers/'+encodeURIComponent(s.key)+'/upkeep',{what:'os'}).catch(function(e){toast(s.name+': '+t(e.message||''),1)})}))}):Promise.resolve()).then(updateGo).catch(function(e){me.disabled=false;fail(e)})}}
function updVer(s){var a=s.agent,n=s.node,v=[];if(a&&a.version)v.push(a.version);if(n&&n.info&&n.info.version)v.push(n.info.version);return v}
function updDraw(d){var box=$('#upd_l');if(!box)return false;var r=UPD.res||{},tg=UPD.target,l=((d&&d.servers)||[]).slice().sort(srvOrder),done=0,man=r.manual||[],bad={};(r.nodes||[]).forEach(function(z){if(!z.ok)bad[z.name]=z.error||''});
 box.innerHTML=l.map(function(s){var v=updVer(s),old=man.indexOf(s.name)>=0,ok=tg&&v.length&&v.every(function(x){return x==tg});if(ok)done++;
  var st=!tg?['now',t('Asking…')]:ok?['ok',kTech('v'+tg)]:!srvUp(s)?['next',t('Not connected: it updates when it comes back')]:old?['warn',t('Too old: run kanki on it and choose 3 (Update) once')]:['now',(bad[s.name]?esc(t(bad[s.name]))+' · ':'')+(v.length?kTech('v'+v[0]+' → v'+tg):t('Updating…'))];
  return '<div class="upd-r '+st[0]+'">'+(st[0]=='ok'?ic('check',16):st[0]=='now'?'<span class="spin"></span>':st[0]=='warn'?ic('warn',16):'<i></i>')+flagOf(s.cc)+'<span><b><bdi>'+esc(s.name)+'</bdi></b><small>'+st[1]+'</small></span></div>'}).join('');
 $('#upd_b').innerHTML='<span class="uc-bar"><i style="width:'+(l.length?Math.round(100*done/l.length):0)+'%"></i></span><small>'+(tg?kTech(N(done)+' / '+N(l.length))+' '+t('up to date')+' · '+kTech('v'+tg):t('Asking every server for the new version'))+'</small>';
 return done==l.length}
function updTick(){clearTimeout(UPD.t);if(!$('#upd_l')||!modalOn())return;
 api('GET','/api/servers').then(function(d){SV.d=d;var fin=updDraw(d);if(S.page=='nodes')srvDraw();if(fin){updCheck(true);toast(t('Every server is up to date'))}else if(Date.now()<UPD.until)UPD.t=setTimeout(updTick,UPD_EVERY)})
  // the panel restarts onto its new version: a few seconds without answers
  .catch(function(e){console.warn(e);if(Date.now()<UPD.until)UPD.t=setTimeout(updTick,UPD_EVERY)})}
function updateGo(){UPD.res=null;UPD.target='';UPD.until=Date.now()+UPD_MAX;
 modal(mhead(t('Update all'))+'<div id="upd_b" class="upd-h"></div><div class="upd-l" id="upd_l"></div><p class="hint">'+t('A tick shows each server that runs the new version. You can close this window.')+'</p>'+mfoot('','',{no:'Close'}),'wide');if(SV.d)updDraw(SV.d);
 return api('POST','/api/update-all').then(function(r){UPD.res=r;UPD.target=r.latest||panelVer();
  if(String(r.panel).indexOf('failed')==0)toast(t('Panel')+': '+r.panel,1);
  // kanki-tunnel (the tunnel controller and agents): every server that runs it takes the new program by itself
  var kt=r.tunnel||{};if(kt.ok===false)toast('kanki-tunnel: '+(kt.error||''),1);else if(kt.done=='updated')toast(t('kanki-tunnel was updated on this server; the other servers take it within a few minutes'));
  updTick()}).catch(function(e){closeModal();fail(e)})}
