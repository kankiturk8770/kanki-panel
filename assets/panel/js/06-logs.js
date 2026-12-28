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
var EV_ACT={update:'Update started on {s}',reboot:'Restart of {s} from the panel',cores:'The cores of {s} were changed',ports:'The ports of {s} were changed',domain:'The domain of {s} was changed',os_update:'Operating system update started on {s}',tunnel:'A tunnel of {s} was changed',replace:'{s} moves to a new machine',deps:'Update of Caddy and Hysteria2 on {s}',logs:'The logs of {s} were cleared',logs_all:'The logs of every server were cleared',own_address:'The configs of {s} give its own address again: the one they had led to a server that was deleted'};
function evFill(k,e){var a=e.args||{};return t(k).replace(/\{(\w+)\}/g,function(_,x){var v=x=='s'?(e.server||t('the panel')):x=='core'?(EV_CORE[a.core]||a.core):a[x];return '⁨'+(typeof v=='number'?N(v):String(v==null?'?':v))+'⁩'})}
function evText(e){var a=e.args||{};
 if(e.kind=='action')return {h:evFill(EV_ACT[a.what]||'{s}',e),w:[]};
 var d=EV[e.kind]||[e.kind,''],w=[];
 // the cause first: what was done to this server just before
 if(a.after&&a.after.what)w.push(t('It started {n} seconds after {x}').replace('{n}',N(a.after.secs)).replace('{x}',t(EV_DID[a.after.what]||a.after.what)));
 if(a.days!=null)w.push(a.days<0?t('It has expired'):t('It ends in {n} days').replace('{n}',N(a.days)));
 if(a.error)w.push({raw:evError(a.error)});else if(!w.length&&d[1])w.push(evFill(d[1],e));
 return {h:evFill(d[0],e),w:w}}
// a program's own words: short, and left to right when they are English
function evError(m){m=t(String(m).trim());if(m.length>260)m=m.slice(0,257)+'…';return m}
function evWhen(ts){return jdate(ts)==jdate(Date.now()/1000)?jdate(ts,true).split(' ')[1]:agoS(ts)}
var EV_LV={1:'i',2:'y',3:'r'};
function evRow(e){var x=evText(e),last=e.closed&&!e.open?t('Over after {x}').replace('{x}',dur(e.closed-e.ts)):e.n>1?N(e.n)+'×':'';
 return '<li class="evr '+(EV_LV[e.level]||'i')+(e.open?' open':'')+'"><time title="'+esc(jdate(e.ts,true))+'">'+N(evWhen(e.ts))+'</time><div><b>'+esc(x.h)+'</b>'+x.w.map(function(w){return '<span>'+(w.raw!=null?'<bdi>'+esc(w.raw)+'</bdi>':esc(w))+'</span>'}).join('')+'</div>'+(last?'<small>'+esc(last)+'</small>':'')+'</li>'}
function dur(s){s=Math.max(0,Math.round(s));return s<90?N(s)+' '+t('seconds'):s<5400?N(Math.round(s/60))+' '+t('minutes'):N(Math.round(s/3600))+' '+t('hours')}
function evList(l){return '<ul class="evl">'+l.map(evRow).join('')+'</ul>'}
// the problems that last, for the top of the dashboard
function evOpen(l){l=l.filter(function(x){return x.open});if(!l.length)return '';
 return kPanel(t('Needs a look'),evList(l),{open:1,cls:'att',act:kBadge(N(l.length),l.some(function(x){return x.level==3})?'r':'y')})}

// ---------------------------------------------------------------- the panel at the bottom of the dashboard
// Two lists with the same tools: what to look at on one line, how much of it and the buttons on the next.
var EVP={lv:'1',sid:'',k:'events'};
function logsPanel(){return '<section class="pnl dlog" id="dlogs"><div class="pnl-h"><h3>'+t('Events and logs')+'</h3></div><k-tabs class="ftabs" id="lg_t" role="tablist">'+
 [['events','Panel events'],['lines','Logs of the services']].map(function(x){return '<button type="button" role="tab" data-lk="'+x[0]+'">'+t(x[1])+'</button>'}).join('')+'</k-tabs><div id="lg"></div></section>'}
function logsWire(){$('#lg_t').onclick=function(e){var b=e.target.closest('[data-lk]');if(b&&b.dataset.lk!=EVP.k){EVP.k=b.dataset.lk;logsShow()}};logsShow()}
function logBtn(id,icon,label,more){return '<button type="button" class="ib" id="'+id+'" title="'+esc(t(label))+'" aria-label="'+esc(t(label))+'"'+(more||'')+'>'+ic(icon,16)+'</button>'}
function logLv(l,on){return '<div class="lglv" role="group" aria-label="'+esc(t('Level'))+'">'+l.map(function(x){return '<button type="button" data-lv="'+x[0]+'" aria-pressed="'+(on==x[0])+'"'+(on==x[0]?' class="on"':'')+'>'+t(x[1])+(x[2]==null?'':' <b>'+N(x[2])+'</b>')+'</button>'}).join('')+'</div>'}
// the servers as choices of a list; val gives what is sent for one
function logSrvs(sel,cur,val){api('GET','/api/servers').then(function(d){var s=$(sel);if(!s)return;(d.servers||[]).slice().sort(srvOrder).forEach(function(x){var v=val(x);if(v==null)return;var o=document.createElement('option');o.value=v;o.textContent=x.name;if(x.cc)o.dataset.cc=x.cc;if(v==cur)o.setAttribute('selected','');s.appendChild(o)})}).catch(function(e){console.warn(e)})}
function logsShow(){clearInterval(S.timer3);$$('#lg_t [data-lk]').forEach(function(b){var on=b.dataset.lk==EVP.k;b.classList.toggle('on',on);b.setAttribute('aria-selected',on)});
 if(EVP.k=='lines'){$('#lg').innerHTML=logCard();logWire();return}
 $('#lg').innerHTML='<div class="lgtl"><div class="lgtl-1"><k-select id="ev_s" aria-label="'+esc(t('Server'))+'"><option value="">'+t('Every server')+'</option></k-select></div><div class="lgtl-2"><span id="ev_v"></span>'+logBtn('ev_r','refresh','Refresh')+logBtn('ev_c','trash','Clear the list')+'</div></div><div id="ev_l" class="evbox">'+skel()+'</div>';
 var lv=function(){$('#ev_v').innerHTML=logLv([['1','All'],['2','Faults'],['3','Serious']],EVP.lv)};lv();
 $('#ev_v').onclick=function(e){var b=e.target.closest('[data-lv]');if(b){EVP.lv=b.dataset.lv;lv();evLoad()}};$('#ev_s').onchange=function(){EVP.sid=this.value;evLoad()};$('#ev_r').onclick=evLoad;
 $('#ev_c').onclick=function(){kAsk(t('Faults that still last stay in the list.'),t('Clear the list of events?'),t('Clear'),1).then(function(ok){if(ok)return api('DELETE','/api/events').then(function(){toast(t('Done'));return evLoad()})}).catch(fail)};
 logSrvs('#ev_s',EVP.sid,function(x){return x.agent?x.agent.id:x.key});evLoad()}
function evLoad(){return api('GET','/api/events?limit=200&level='+EVP.lv+(EVP.sid?'&sid='+encodeURIComponent(EVP.sid):'')).then(function(r){var el=$('#ev_l');if(!el)return;var l=r.events||[];
  el.innerHTML=l.length?evList(l):kEmpty('check',t('Nothing here: no fault and no change yet'))}).catch(function(e){var el=$('#ev_l');if(el)el.innerHTML=kEmpty('warn',t('Could not load'),esc(t(e.message||'')))})}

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
function logCard(){return '<div class="lgtl" id="lgc"><div class="lgtl-1"><div class="srch">'+ic('search',16)+'<label class="vh" for="lg_q">'+t('Search')+'</label><input id="lg_q" type="search" autocomplete="off" placeholder="'+esc(t('Search in the lines'))+'" value="'+esc(LG.q||'')+'"></div>'+
  '<k-select id="lg_srv" aria-label="'+esc(t('Server'))+'"><option value="">'+t('Panel server')+'</option></k-select>'+
  '<k-select id="lg_src" aria-label="'+esc(t('Service'))+'">'+LSRC.map(function(s){return '<option value="'+s[0]+'"'+(s[0]==LG.src?' selected':'')+'>'+t(s[1])+'</option>'}).join('')+'</k-select></div>'+
 '<div class="lgtl-2"><span id="lg_tabs"></span>'+logBtn('lg_pause',LG.paused?'play':'pause',LG.paused?'Resume':'Pause',' aria-pressed="'+LG.paused+'"')+logBtn('lg_rf','refresh','Refresh')+logBtn('lg_copy','copy','Copy')+logBtn('lg_del','trash','Clear the logs',' aria-haspopup="menu"')+'</div></div>'+
 '<div class="klog-wrap"><div class="lgb" id="lg_box" role="log" aria-live="off" tabindex="0"><span class="muted">'+t('Loading…')+'</span></div><button type="button" class="b2 sm klog-latest" id="lg_latest" hidden>'+ic('chev',14)+'<span>'+t('Return to latest')+'</span></button></div>'}
function logWire(){LG.srv=LG.srv||'';LG.away=false;
 // another server: the warnings and errors its agent sends once a minute, of all its services together
 var src=function(){$('#lg_src').disabled=!!LG.srv};src();logSrvs('#lg_srv',LG.srv,function(x){return x.local?null:x.key});
 $('#lg_src').onchange=function(){LG.src=this.value;lsSet('kk_lsrc',LG.src);logLoad()};$('#lg_srv').onchange=function(){LG.srv=this.value;src();logLoad()};
 $('#lg_pause').onclick=function(){LG.paused=!LG.paused;var l=t(LG.paused?'Resume':'Pause');this.innerHTML=ic(LG.paused?'play':'pause',16);this.title=l;this.setAttribute('aria-label',l);this.setAttribute('aria-pressed',LG.paused);this.classList.toggle('on',LG.paused)};
 $('#lg_rf').onclick=logLoad;$('#lg_del').onclick=logClear;$('#lg_copy').onclick=function(){copy(logRows().map(function(x){return logTime(x.ts)+' '+x.u+' '+x.m}).join('\n'))};
 $('#lg_q').oninput=function(){LG.q=this.value;logDraw()};$('#lg_tabs').onclick=function(e){var b=e.target.closest('[data-lv]');if(b){LG.lv=b.dataset.lv;logDraw()}};
 var bx=$('#lg_box');bx.onscroll=function(){LG.away=bx.scrollHeight-bx.scrollTop-bx.clientHeight>40;$('#lg_latest').hidden=!LG.away};
 $('#lg_latest').onclick=function(){LG.away=false;bx.scrollTop=bx.scrollHeight;this.hidden=true};
 logLoad();S.timer3=setInterval(function(){if($('#lgc')&&!LG.paused&&document.visibilityState=='visible')logLoad()},5000)}
function logLoad(){return api('GET','/api/logs?src='+encodeURIComponent(LG.src)+'&n=300'+(LG.srv?'&server='+encodeURIComponent(LG.srv):'')).then(function(r){LG.lines=r.lines||[];LG.err='';logDraw()}).catch(function(e){LG.err=e.message||'error';logDraw()})}
// empties the logs themselves, not only the list: of the server that is shown, or of every one
function logClear(){var sel=$('#lg_srv'),name=sel.options[sel.selectedIndex].textContent,id=LG.srv||'local';
 kMenu(this,t('Clear the logs'),[[t('Of this server')+': <bdi>'+esc(name)+'</bdi>',function(){logClearGo(id,name)},'danger','trash'],[t('Of every server'),function(){logClearGo('all','')},'danger','trash']])}
function logClearGo(id,name){kAsk(t('The files on the server are emptied too. New lines keep coming.'),id=='all'?t('Clear the logs of every server?'):t('Clear the logs of {n}?').replace('{n}',name),t('Clear'),1).then(function(ok){if(!ok)return;
 return api('POST','/api/logs/clear',{server:id}).then(function(r){LG.lines=[];logDraw();toast(t(r&&r.later&&id!='local'?'Done. The other servers do it within a minute.':'Done'));return logLoad()})}).catch(fail)}
function logRows(){var q=String(LG.q||'').trim().toLowerCase();return LG.lines.filter(function(x){return (LG.lv=='all'||lgLevel(x)==LG.lv)&&(!q||(String(x.m)+' '+String(x.u)).toLowerCase().indexOf(q)>=0)})}
function logTime(ts){return new Date((ts+TZ_TEHRAN)*1000).toISOString().slice(11,19)}
function logDraw(){var tb=$('#lg_tabs'),bx=$('#lg_box');if(!tb||!bx)return;
 var c={all:LG.lines.length,e:0,d:0};LG.lines.forEach(function(x){var l=lgLevel(x);if(l!='i')c[l]++});
 tb.innerHTML=logLv([['all','All',c.all],['e','Errors',c.e],['d','Debug',c.d]],LG.lv);
 if(LG.err){bx.innerHTML='<span class="ferr">'+t('Logs are not available')+' ('+esc(LG.err)+')</span>';return}
 var rows=logRows(),top=bx.scrollTop;
 bx.innerHTML=rows.length?rows.map(function(x){var l=lgLevel(x);return '<div class="lr '+l+'"><time>'+logTime(x.ts)+'</time><span class="lv" aria-label="'+esc(t(l=='e'?'Error':l=='d'?'Debug':'Info'))+'">'+(l=='e'?'ERR':l=='d'?'DBG':'INF')+'</span><span class="lu">'+esc(String(x.u||'').replace(/\.service$/,''))+'</span><span class="lm">'+esc(lgText(x))+'</span></div>'}).join(''):
  '<span class="muted">'+t(LG.lv=='e'?'No errors':LG.lv=='d'?'No debug lines':'No log lines yet')+'</span>';
 // follow the newest line, unless you have scrolled back to read
 if(LG.away)bx.scrollTop=top;else bx.scrollTop=bx.scrollHeight}
