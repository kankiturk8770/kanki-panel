// ==================================================================== logs
// At the bottom of the dashboard: what happened (a line per event with its real cause, kept by the panel for 30 days)
// and the programs' own lines.

// ---------------------------------------------------------------- an event in words
var EV_DID={update:'the update',reboot:'a restart of the server',cores:'a change of its cores',ports:'a change of its ports',domain:'a change of its domain',os_update:'the operating system update',tunnel:'a change of a tunnel',replace:'the move to a new machine',deps:'the update of Caddy and Hysteria2'};
var EV_CORE={wg:'WireGuard',awg:'AmneziaWG',hy2:'Hysteria2',xray:'Xray'};
var EV={
 server_offline:['{s} does not answer','The server is off, its network is cut, or the Kanki agent stopped there'],
 vpn_unreachable:['The VPN part of {s} does not answer','The machine answers, but the panel cannot reach the Kanki node on it'],
 disk_full:['The disk of {s} is almost full ({pct}%)','Delete old files or take a bigger disk'],
 mem_full:['The memory of {s} is almost full ({pct}%)','The server needs more RAM, or a program there takes too much'],
 core_install_failed:['{core} could not be installed on {s}',''],
 core_down:['{core} is stopped on {s}',''],
 xray_down:['Xray does not run on {s}',''],
 cert_failed:['The SSL certificate of {domain} was not renewed',''],
 open_relay:['Strangers can use inbound {inbound} for free','Its REALITY target {target} is on a shared CDN: choose another target'],
 tunnel_controller:['The tunnel controller does not answer','Tunnels go on as they are, but none can be changed'],
 tunnel_agent:['The tunnel agent of {s} does not answer',''],
 tunnel_down:['Tunnel {name} is down',''],
 tunnel_bad:['Tunnel {name} is slow or loses packets','Ping {ping} ms, loss {loss}%'],
 backup_failed:['The daily backup was not sent',''],
 no_report_bot:['The daily backup has no bot to send it','Set the report bot in Settings'],
 bot_offline:['The sales bot is offline',''],
 bot_shared:['Another program uses the token of the sales bot','Stop the old copy, or make a new token in @BotFather'],
 updated:['{s} went from version {from} to {to}','']};
var EV_ACT={update:'Update started on {s}',reboot:'Restart of {s} from the panel',cores:'The cores of {s} were changed',ports:'The ports of {s} were changed',domain:'The domain of {s} was changed',os_update:'Operating system update started on {s}',tunnel:'A tunnel of {s} was changed',replace:'{s} moves to a new machine',deps:'Update of Caddy and Hysteria2 on {s}',logs:'The logs of {s} were cleared',logs_all:'The logs of every server were cleared'};
function evFill(k,e){var a=e.args||{};return t(k).replace(/\{(\w+)\}/g,function(_,x){var v=x=='s'?(e.server||t('the panel')):x=='core'?(EV_CORE[a.core]||a.core):a[x];return '⁨'+(typeof v=='number'?N(v):String(v==null?'?':v))+'⁩'})}
function evText(e){var a=e.args||{};
 if(e.kind=='action')return a.what=='tunnel'&&a.why?evTunnel(e):{h:evFill(EV_ACT[a.what]||'{s}',e),w:[]};
 var d=EV[e.kind]||[e.kind,''],w=[];
 // the cause first: what was done to this server just before
 if(a.after&&a.after.what)w.push(t('It started {n} seconds after {x}').replace('{n}',N(a.after.secs)).replace('{x}',t(EV_DID[a.after.what]||a.after.what)));
 if(a.days!=null)w.push(a.days<0?t('It has expired'):t('It ends in {n} days').replace('{n}',N(a.days)));
 if(a.error)w.push({raw:evError(a.error)});else if(!w.length&&d[1])w.push(evFill(d[1],e));
 return {h:evFill(d[0],e),w:w}}
// a tunnel's change by its name: what it was, then every part that changed
var EV_TUN={'new':'Tunnel {name} was added on {s}',deleted:'Tunnel {name} was deleted from {s}',on:'Tunnel {name} of {s} was switched on',off:'Tunnel {name} of {s} was switched off'};
var EV_WHY={port:'port from {from} to {to}',ends:'the servers at its ends',transport:'transport',carries:'the ports it carries',config:'its settings',name:'name'};
function evTunnel(e){var a=e.args,why=(a.why||[]).filter(function(x){return EV_WHY[x]}),w=[];
 if(why.length)w.push(t('What changed')+': '+why.map(function(x){return evFill(EV_WHY[x],e)}).join(t(', ')));
 if(a.auto)w.push(t('By the panel itself, for the subscription link'));
 return {h:evFill(EV_TUN[a.why[0]]||'The settings of tunnel {name} of {s} changed',e),w:w}}
// a program's own words: short, and left to right when they are English
function evError(m){m=String(m).trim();if(m.length>260)m=m.slice(0,257)+'…';return m}
function evWhen(ts){var d=new Date(ts*1000),x=new Date();return d.toDateString()==x.toDateString()?p2(d.getHours())+':'+p2(d.getMinutes()):ago(ts)}
var EV_LV={1:'i',2:'y',3:'r'};
function evRow(e){var x=evText(e),last=e.closed&&!e.open?t('Over after {x}').replace('{x}',dur(e.closed-e.ts)):e.n>1?N(e.n)+'×':'';
 return '<li class="evr '+(EV_LV[e.level]||'i')+(e.open?' open':'')+'"><time title="'+esc(jdate(e.ts,true))+'">'+N(evWhen(e.ts))+'</time><div><b>'+esc(x.h)+'</b>'+x.w.map(function(w){return '<span>'+(w.raw!=null?'<bdi>'+esc(w.raw)+'</bdi>':esc(w))+'</span>'}).join('')+'</div>'+(last?'<small>'+esc(last)+'</small>':'')+'</li>'}
function dur(s){s=Math.max(0,Math.round(s));return s<90?N(s)+' '+t('seconds'):s<5400?N(Math.round(s/60))+' '+t('minutes'):N(Math.round(s/3600))+' '+t('hours')}
function evList(l){return '<ul class="evl">'+l.map(evRow).join('')+'</ul>'}
// the problems that last, for the top of the dashboard
function evOpen(l){l=l.filter(function(x){return x.open});if(!l.length)return '';
 return '<section class="pnl att"><div class="pnl-h"><h3>'+t('Needs a look')+'</h3><small>'+N(l.length)+'</small></div>'+evList(l)+'</section>'}

// ---------------------------------------------------------------- the panel at the bottom of the dashboard
var EVP={lv:'1',sid:'',k:'events'};
window.logsPanel=function(){return '<section class="pnl dlog" id="dlogs"><div class="pnl-h evf"><h3>'+t('Logs')+'</h3><div class="seg" id="lg_t" role="group" aria-label="'+esc(t('Logs'))+'">'+
 [['events','What happened'],['lines','Program logs']].map(function(x){return '<button type="button" data-lk="'+x[0]+'">'+t(x[1])+'</button>'}).join('')+'</div><span class="sp"></span><span class="evf-r" id="lg_f"></span></div><div id="lg">'+skel()+'</div></section>'};
window.logsWire=function(){$('#lg_t').onclick=function(e){var b=e.target.closest('[data-lk]');if(b&&b.dataset.lk!=EVP.k){EVP.k=b.dataset.lk;logsShow()}};logsShow()};
function logsShow(){clearInterval(S.timer3);$$('#lg_t [data-lk]').forEach(function(b){b.classList.toggle('on',b.dataset.lk==EVP.k)});
 if(EVP.k=='lines'){$('#lg_f').innerHTML='';$('#lg').innerHTML=logCard();logWire();return}
 $('#lg_f').innerHTML='<select id="ev_v" aria-label="'+esc(t('Level'))+'">'+[['1','Everything'],['2','Faults'],['3','Serious faults']].map(function(x){return '<option value="'+x[0]+'"'+(EVP.lv==x[0]?' selected':'')+'>'+t(x[1])+'</option>'}).join('')+'</select>'+
  '<select id="ev_s" aria-label="'+esc(t('Server'))+'"><option value="">'+t('Every server')+'</option></select><button type="button" class="kib" id="ev_c" title="'+esc(t('Clear the list'))+'" aria-label="'+esc(t('Clear the list'))+'">'+ic('trash',15)+'</button>';
 $('#lg').innerHTML='<div id="ev_l" class="evbox">'+skel()+'</div>';
 $('#ev_v').onchange=function(){EVP.lv=this.value;evLoad()};$('#ev_s').onchange=function(){EVP.sid=this.value;evLoad()};
 $('#ev_c').onclick=function(){kAsk(t('Clear the list? Faults that still last stay.'),t('Logs')).then(function(ok){if(ok)api('DELETE','/api/events').then(function(){toast(t('Done'));evLoad()}).catch(fail)})};
 api('GET','/api/servers').then(function(d){var s=$('#ev_s');if(!s)return;(d.servers||[]).forEach(function(x){var o=document.createElement('option');o.value=x.agent?x.agent.id:x.key;o.textContent=x.name;if(o.value==EVP.sid)o.selected=true;s.appendChild(o)})}).catch(function(){});
 evLoad()}
function evLoad(){api('GET','/api/events?limit=200&level='+EVP.lv+(EVP.sid?'&sid='+encodeURIComponent(EVP.sid):'')).then(function(r){var el=$('#ev_l');if(!el)return;var l=r.events||[];
  el.innerHTML=l.length?evList(l):'<p class="muted pnl-e">'+t('Nothing here: no fault and no change yet')+'</p>'}).catch(function(e){var el=$('#ev_l');if(el)el.innerHTML='<p class="muted pnl-e">'+esc(t(e.message||'Could not load'))+'</p>'})}

// ---------------------------------------------------------------- the programs' own lines (All / Errors / Debug)
var LG={src:lsGet('kk_lsrc')||'all',lv:'all',paused:false,lines:[],err:''};
var LSRC=[['all','All services'],['panel','Kanki Panel'],['wireguard','WireGuard'],['amneziawg','AmneziaWG'],['hysteria2','Hysteria2'],['xray','Xray'],['tunnel','Tunnels'],['web','Web (Caddy)'],['system','The whole system']];
// a line as a person reads it: of a JSON line (Caddy writes JSON) its message, the error and the host
function lgText(x){var m=String(x.m||'').trim(),i=m.indexOf('{'),j=null;if(i>=0)try{j=JSON.parse(m.slice(i))}catch(e){j=null}
 if(j){var p=[j.msg||j.message||'',j.error||j.err||'',(j.request&&j.request.host)||j.host||j.server_name||''].filter(Boolean);if(p.length)m=p.join(' · ')}
 return m}
function lgLevel(x){var m=x.m||'';
 // (3.77.1) Caddy waiting for the panel while it restarts (an update): information, never an error
 if(x.restart)return 'i';
 if(x.p<=3||/\b(error|err|fatal|panic|fail(ed|ure)?|critical|denied|refused)\b|"level":"(error|fatal)"/i.test(m))return 'e';
 if(x.p>=7||/\b(debug|dbg|trace)\b|"level":"debug"/i.test(m))return 'd';return 'i'}
function logCard(){return '<div class="klog" id="lgc">'+
 '<div class="klog-tools"><label class="klog-q"><span class="vh">'+t('Search')+'</span><input id="lg_q" type="search" placeholder="'+esc(t('Search'))+'" value="'+esc(LG.q||'')+'"></label>'+
 '<label><span class="vh">'+t('Server')+'</span><select id="lg_srv"><option value="">'+t('Panel server')+'</option></select></label>'+
 '<label><span class="vh">'+t('Source')+'</span><select id="lg_src">'+LSRC.map(function(s){return '<option value="'+s[0]+'"'+(s[0]==LG.src?' selected':'')+'>'+t(s[1])+'</option>'}).join('')+'</select></label>'+
 '<button type="button" class="kib" id="lg_pause" aria-pressed="'+LG.paused+'" aria-label="'+esc(t(LG.paused?'Resume':'Pause'))+'" title="'+esc(t(LG.paused?'Resume':'Pause'))+'">'+ic(LG.paused?'play':'pause',16)+'</button>'+
 '<button type="button" class="kib" id="lg_copy" aria-label="'+esc(t('Copy'))+'" title="'+esc(t('Copy'))+'">'+ic('copy',16)+'</button>'+
 '<button type="button" class="kib" id="lg_rf" aria-label="'+esc(t('Refresh'))+'" title="'+esc(t('Refresh'))+'">'+ic('refresh',16)+'</button>'+
 '<button type="button" class="kib" id="lg_del" aria-label="'+esc(t('Clear the logs'))+'" title="'+esc(t('Clear the logs'))+'">'+ic('trash',16)+'</button></div>'+
 '<div class="lgt" id="lg_tabs" role="group" aria-label="'+esc(t('Level'))+'"></div><div class="klog-wrap"><div class="lgb" id="lg_box" role="log" aria-live="off" tabindex="0"><span class="muted">'+t('Loading…')+'</span></div>'+
 '<button type="button" class="b2 sm klog-latest" id="lg_latest" hidden>'+t('Return to latest')+' ↓</button></div></div>'}
function logWire(){if(!$('#lgc'))return;
 $('#lg_src').onchange=function(){LG.src=this.value;lsSet('kk_lsrc',LG.src);logLoad()};
 // another server: the warnings and errors its agent sends once a minute
 LG.srv=LG.srv||'';api('GET','/api/servers').then(function(r){var sel=$('#lg_srv');if(!sel)return;
  (r.servers||[]).filter(function(x){return !x.local}).forEach(function(x){var o=document.createElement('option');o.value=x.key;o.textContent=x.name;if(x.key==LG.srv)o.selected=true;sel.appendChild(o)})}).catch(function(){});
 $('#lg_srv').onchange=function(){LG.srv=this.value;$('#lg_src').disabled=!!LG.srv;logLoad()};
 $('#lg_pause').onclick=function(){LG.paused=!LG.paused;var l=t(LG.paused?'Resume':'Pause');this.innerHTML=ic(LG.paused?'play':'pause',16);this.title=l;this.setAttribute('aria-label',l);this.setAttribute('aria-pressed',LG.paused)};
 $('#lg_rf').onclick=logLoad;$('#lg_del').onclick=logClear;
 $('#lg_copy').onclick=function(){copy(logRows().map(function(x){return logTime(x.ts)+' '+x.u+' '+x.m}).join('\n'))};
 $('#lg_q').oninput=function(){LG.q=this.value;logDraw()};
 $('#lg_tabs').onclick=function(e){var b=e.target.closest('[data-lv]');if(!b)return;LG.lv=b.dataset.lv;logDraw()};
 var bx=$('#lg_box');bx.onscroll=function(){LG.away=bx.scrollHeight-bx.scrollTop-bx.clientHeight>40;$('#lg_latest').hidden=!LG.away};
 $('#lg_latest').onclick=function(){LG.away=false;bx.scrollTop=bx.scrollHeight;this.hidden=true};
 LG.away=false;logLoad();clearInterval(S.timer3);S.timer3=setInterval(function(){if($('#lgc')&&!LG.paused&&document.visibilityState=='visible')logLoad()},5000)}
function logLoad(){return api('GET','/api/logs?src='+encodeURIComponent(LG.src)+'&n=300'+(LG.srv?'&server='+encodeURIComponent(LG.srv):'')).then(function(r){LG.lines=r.lines||[];LG.err='';logDraw()}).catch(function(e){LG.err=e.message||'error';logDraw()})}
// empties the logs themselves, not only the list: of the server that is shown, or of every one
function logClear(){var sel=$('#lg_srv'),name=sel.options[sel.selectedIndex].textContent;
 kuMenu(t('Clear the logs'),t('The files on the server are emptied too. New lines keep coming.'),[[t('Of this server')+': '+esc(name),"logClearGo('"+jsa(LG.srv||'local')+"')",'danger'],[t('Of every server'),"logClearGo('all')",'danger']])}
function logClearGo(id){LG.lines=[];logDraw();api('POST','/api/logs/clear',{server:id}).then(function(r){toast(t(r&&r.later&&id!='local'?'Done. The other servers do it within a minute.':'Done'));logLoad()}).catch(fail)}
function logRows(){var q=String(LG.q||'').trim().toLowerCase();return LG.lines.filter(function(x){return (LG.lv=='all'||lgLevel(x)==LG.lv)&&(!q||(String(x.m)+' '+String(x.u)).toLowerCase().indexOf(q)>=0)})}
function logTime(ts){var d=new Date(ts*1000);return p2(d.getHours())+':'+p2(d.getMinutes())+':'+p2(d.getSeconds())}
function logDraw(){var tb=$('#lg_tabs'),bx=$('#lg_box');if(!tb||!bx)return;
 var c={all:LG.lines.length,e:0,d:0};LG.lines.forEach(function(x){var l=lgLevel(x);if(l!='i')c[l]++});
 tb.innerHTML=[['all','All'],['e','Errors'],['d','Debug']].map(function(x){return '<button type="button" data-lv="'+x[0]+'" aria-pressed="'+(LG.lv==x[0])+'" class="lv-'+x[0]+(LG.lv==x[0]?' on':'')+'">'+t(x[1])+' <b>'+N(c[x[0]])+'</b></button>'}).join('');
 if(LG.err){bx.innerHTML='<span class="bad2">'+t('Logs are not available')+' ('+esc(LG.err)+')</span>';return}
 var rows=logRows(),top=bx.scrollTop;
 bx.innerHTML=rows.length?rows.map(function(x){var l=lgLevel(x);return '<div class="lr '+l+'"><time class="lt">'+logTime(x.ts)+'</time><span class="lv" aria-label="'+esc(t(l=='e'?'Error':l=='d'?'Debug':'Info'))+'">'+(l=='e'?'ERR':l=='d'?'DBG':'INF')+'</span><span class="lu">'+esc(String(x.u||'').replace(/\.service$/,''))+'</span><span class="lm">'+esc(lgText(x))+'</span></div>'}).join(''):
  '<span class="muted">'+t(LG.lv=='e'?'No errors':LG.lv=='d'?'No debug lines':'No log lines yet')+'</span>';
 // follow the newest line, unless you have scrolled back to read
 if(LG.away)bx.scrollTop=top;else bx.scrollTop=bx.scrollHeight}
