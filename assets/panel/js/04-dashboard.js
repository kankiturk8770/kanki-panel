// ==================================================================== dashboard
// What runs and what needs a look: the open problems, the panel's own server, every server with its load, and the
// newest log lines at the bottom. Nothing is changed from here; each row opens the page where it is.
var DB={last:null,cpu:0,rx:[],tx:[],max:60};
function pc(u,tt){return tt>0?Math.max(0,Math.min(100,100*u/tt)):0}
function rate(b){b=+b||0;var u=['B/s','KB/s','MB/s','GB/s'],i=0;while(b>=1024&&i<3){b/=1024;i++}return (i==0||b>=100?Math.round(b):b.toFixed(b>=10?1:2))+' '+u[i]}
function upt(s){s=Math.floor(+s||0);var d=Math.floor(s/86400),h=Math.floor(s%86400/3600),m=Math.floor(s%3600/60);return (d?N(d)+' '+t('days')+' ':'')+N(p2(h))+':'+N(p2(m))}
// a load bar: name, value, percent; its colour says when it is too much
function lvOf(p){return p>=90?'r':p>=75?'y':'g'}
function meter(label,p,val){var no=p==null;p=p||0;return '<div class="mtr '+lvOf(p)+'"><div class="mtr-h"><span>'+t(label)+'</span><b class="ltr">'+(no?'—':N(Math.round(p))+'%')+'</b></div><i><s style="width:'+Math.round(p)+'%"></s></i>'+(val?'<small class="ltr">'+val+'</small>':'')+'</div>'}
function statsOf(s){var n=s.node,a=s.agent;return (n&&n.info&&n.info.stats)||(a&&a.stats)||null}

window.pDash=function(){DB.last=null;DB.cpu=0;DB.rx=[];DB.tx=[];
 $('#pg').innerHTML='<div class="ph"><div><h2>'+t('Dashboard')+'</h2><p id="d_sub">&nbsp;</p></div><span class="live" id="d_live"><i></i><span>'+t('Live')+'</span></span></div>'+
  '<div id="d_att"></div>'+
  '<section class="pnl"><div class="pnl-h"><h3>'+t('Panel server')+'</h3><small id="d_host">&nbsp;</small></div><div class="mtrs" id="d_m">'+['CPU','RAM','Storage','Swap'].map(function(x){return meter(x,null,'&nbsp;')}).join('')+'</div>'+
   '<div class="netl"><div class="netl-n"><span>'+t('Download')+'</span><b id="n_rx" class="ltr">—</b></div><div class="netl-n tx"><span>'+t('Upload')+'</span><b id="n_tx" class="ltr">—</b></div><div class="netl-c" id="ch_net" aria-hidden="true"></div></div></section>'+
  '<section class="pnl"><div class="pnl-h"><h3>'+t('Servers')+'</h3><small id="d_srvn">&nbsp;</small><a href="#nodes">'+t('Manage')+'</a></div><div class="srvl" id="d_srv">'+skel()+'</div></section>'+
  '<section class="pnl"><div class="pnl-h"><h3>'+t('Logs')+'</h3><a href="#logs">'+t('All logs')+'</a></div><div id="d_log">'+skel()+'</div></section>';
 $('#d_srv').onclick=function(e){var b=e.target.closest('[data-k]');if(b)goServer(b.dataset.k)};
 dashTick();dashSys();clearInterval(S.timer);clearInterval(S.timer2);S.timer=setInterval(dashTick,2000);S.timer2=setInterval(dashSys,refreshMs())};
// a server's window, from anywhere
window.goServer=function(k){S.openSrv=k;if(S.page=='nodes')route();else location.hash='#nodes'};

function dashTick(){if(S.page!='dash'||document.visibilityState!='visible')return;
 api('GET','/api/live').then(function(l){if(S.page!='dash'||!$('#d_m'))return;var p=DB.last,cpu=DB.cpu,ld=100*((l.load&&l.load[0])||0)/(l.cores||1),rx=0,tx=0;
  if(!p)cpu=Math.min(100,ld);
  else if(l.cpu_total>p.cpu_total){var now=Math.max(0,Math.min(100,100*(1-(l.cpu_idle-p.cpu_idle)/(l.cpu_total-p.cpu_total))));
   // an average that follows the CPU over ~10 s: one busy moment (this very page) is not a busy server
   cpu=DB.cpu*0.7+now*0.3}
  if(p&&l.ts>p.ts){var sec=(l.ts-p.ts)/1000;rx=Math.max(0,(l.net_rx-p.net_rx)/sec);tx=Math.max(0,(l.net_tx-p.net_tx)/sec);
   DB.rx.push(rx);DB.tx.push(tx);if(DB.rx.length>DB.max){DB.rx.shift();DB.tx.shift()}}
  DB.last=l;DB.cpu=cpu;
  $('#d_live').className='live';$('#d_sub').textContent=t('Uptime')+' '+upt(l.uptime);
  $('#d_host').innerHTML='<bdi class="ltr">'+esc(l.host||'')+'</bdi> <bdi class="ltr">v'+esc((S.me&&S.me.version)||'')+'</bdi>';
  var d=DB.disk;
  $('#d_m').innerHTML=meter('CPU',cpu,N(((l.load||[0])[0]||0).toFixed(2))+' / '+N(l.cores||1))+meter('RAM',pc(l.mem_used,l.mem_total),N(bytes(l.mem_used))+' / '+N(bytes(l.mem_total)))+
   meter('Storage',d?pc(d[0],d[1]):null,d?N(bytes(d[0]))+' / '+N(bytes(d[1])):'&nbsp;')+meter('Swap',pc(l.swap_used,l.swap_total),l.swap_total>0?N(bytes(l.swap_used))+' / '+N(bytes(l.swap_total)):t('No swap'));
  $('#n_rx').textContent=N(rate(rx));$('#n_tx').textContent=N(rate(tx));
  $('#ch_net').innerHTML=areaChart([{v:DB.rx,c:'a'},{v:DB.tx,c:'b'}],{h:64,cap:DB.max})}).catch(function(){var x=$('#d_live');if(x)x.className='live bad'})}
function dashSys(){if(S.page!='dash'||document.visibilityState!='visible')return;
 api('GET','/api/system').then(function(s){DB.disk=[s.disk_used,s.disk_total]}).catch(function(){});
 api('GET','/api/events?limit=12').then(function(r){if(!$('#d_log'))return;var l=r.events||[];
  $('#d_att').innerHTML=evOpen(l);var rest=l.filter(function(x){return !x.open});$('#d_log').innerHTML=rest.length?evList(rest.slice(0,8)):'<p class="muted pnl-e">'+t('Nothing has happened yet')+'</p>'}).catch(function(e){var x=$('#d_log');if(x)x.innerHTML='<p class="muted pnl-e">'+esc(t(e.message||'Could not load'))+'</p>'});
 api('GET','/api/servers').then(function(d){var el=$('#d_srv');if(!el)return;SV.d=d;var l=(d.servers||[]).slice().sort(srvOrder),up=l.filter(srvUp).length;
  $('#d_srvn').textContent=N(up)+' / '+N(l.length)+' '+t('connected');el.innerHTML=l.map(dashRow).join('')}).catch(function(e){var el=$('#d_srv');if(el)el.innerHTML='<p class="muted pnl-e">'+esc(t(e.message||'Could not load'))+'</p>'})}
function srvOrder(x,y){return (y.local?1:0)-(x.local?1:0)||(x.loc=='iran')-(y.loc=='iran')||String(x.name).localeCompare(String(y.name))}
function srvUp(s){return !!(s.local||(s.agent&&s.agent.online)||(s.node&&s.node.online))}
function dashRow(s){var st=statsOf(s),on=srvUp(s),n=s.node,bar=function(l,p){return '<span class="mini '+lvOf(p)+'"><small>'+t(l)+'</small><i><s style="width:'+Math.round(p)+'%"></s></i><b class="ltr">'+N(Math.round(p))+'%</b></span>'};
 return '<button type="button" class="srvl-r'+(on?'':' off')+'" data-k="'+esc(s.key)+'"><span class="dot '+(on?'g':'r')+'"></span><span class="srvl-n">'+(s.cc?flagOf(s.cc):'')+'<b dir="auto">'+esc(s.name)+'</b>'+(s.local?'<em>'+t('Panel')+'</em>':'')+'</span>'+
  (on&&st?bar('CPU',+st.cpu||0)+bar('RAM',pc(st.mem_used,st.mem_total))+bar('Disk',pc(st.disk_used,st.disk_total)):'<span class="srvl-w">'+t(on?'No numbers yet':'Not connected')+'</span>')+
  '<span class="srvl-u">'+(n&&n.enabled&&!s.local?N(n.users||0)+' '+t('users'):t(s.loc=='iran'?'Tunnels':s.local?'Panel':'Agent only'))+'</span></button>'}
