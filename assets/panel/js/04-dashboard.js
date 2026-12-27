// ==================================================================== dashboard
// What runs and what needs a look: the open problems, the panel's own server with its live traffic, every server with its
// load, and every log at the bottom. Nothing is changed from here; each row opens the thing itself.
var DB={last:null,cpu:0,disk:null};
function upt(s){s=Math.floor(+s||0);var d=Math.floor(s/86400),h=Math.floor(s%86400/3600),m=Math.floor(s%3600/60),u=function(n,k){return N(n)+' '+t(k)},and=' '+t('and')+' ';
 return d?u(d,'days')+(h?and+u(h,'hours'):''):h?u(h,'hours')+(m?and+u(m,'minutes'):''):u(m,'minutes')}
// a load bar: name, value, percent; its colour says when it is too much
function lvOf(p){return p>=90?'r':p>=75?'y':'g'}
function meter(label,p,val){var no=p==null;p=p||0;return '<div class="mtr '+lvOf(p)+'"><div class="mtr-h"><span class="ltr">'+label+'</span><b class="tech">'+(no?'—':N(Math.round(p))+'%')+'</b></div><i><s style="width:'+Math.round(p)+'%"></s></i><small class="tech">'+(val||'&nbsp;')+'</small></div>'}
function pDash(){DB.last=null;DB.cpu=0;
 $('#pg').innerHTML='<div class="ku">'+kuHead('dash',t('Dashboard'),'<span id="d_sub">&nbsp;</span>','<span class="live" id="d_live"><i></i><span>'+t('Live')+'</span></span>')+'<div id="d_att"></div>'+
  kPanel(t('Panel server'),'<div class="mtrs" id="d_m">'+['CPU','RAM','Disk','Swap'].map(function(x){return meter(x,null)}).join('')+'</div>'+netChart(),{act:'<small id="d_host">&nbsp;</small>'})+
  kPanel(t('Servers'),'<div class="srvl" id="d_srv">'+skel()+'</div>',{open:1,act:'<small id="d_srvn">&nbsp;</small><a class="b2 sm" href="#nodes">'+t('Manage')+'</a>'})+logsPanel()+'</div>';
 $('#d_srv').onclick=function(e){var b=e.target.closest('[data-k]');if(b){SV.tab='base';srvOpen(b.dataset.k)}};
 netWire();logsWire();if(S.sub=='logs')$('#dlogs').scrollIntoView();
 dashTick();dashSys();S.timer=setInterval(dashTick,NET.every);S.timer2=setInterval(dashSys,refreshMs())}
function dashTick(){if(S.page!='dash'||document.visibilityState!='visible')return;
 api('GET','/api/live').then(function(l){if(S.page!='dash'||!$('#d_m'))return;
  var p=DB.last,cpu=DB.cpu,d=DB.disk,load=(l.load&&l.load[0])||0,of=function(a,b){return N(bytes(a))+' / '+N(bytes(b))};
  if(!p)cpu=Math.min(100,100*load/(l.cores||1));
  // an average that follows the CPU over ~10 s: one busy moment (this very page) is not a busy server
  else if(l.cpu_total>p.cpu_total)cpu=DB.cpu*0.7+0.3*Math.max(0,Math.min(100,100*(1-(l.cpu_idle-p.cpu_idle)/(l.cpu_total-p.cpu_total))));
  DB.last=l;DB.cpu=cpu;netPush(l);netDraw();
  $('#d_live').className='live';$('#d_sub').textContent=t('Up for')+' '+upt(l.uptime);$('#d_host').innerHTML=kTech(l.host||'')+' '+kTech('v'+((S.me&&S.me.version)||''));
  $('#d_m').innerHTML=meter('CPU',cpu,N(load.toFixed(2))+' / '+N(l.cores||1))+meter('RAM',pc(l.mem_used,l.mem_total),of(l.mem_used,l.mem_total))+
   meter('Disk',d?pc(d[0],d[1]):null,d?of(d[0],d[1]):'')+meter('Swap',pc(l.swap_used,l.swap_total),of(l.swap_used||0,l.swap_total||0))})
 .catch(function(e){console.warn(e);var x=$('#d_live');if(x)x.className='live bad'})}
function dashSys(){if(S.page!='dash'||document.visibilityState!='visible')return;var soft=function(e){console.warn(e)};
 api('GET','/api/system').then(function(s){DB.disk=[s.disk_used,s.disk_total]}).catch(soft);
 api('GET','/api/events?limit=50').then(function(r){var el=$('#d_att');if(el)el.innerHTML=evOpen(r.events||[])}).catch(soft);
 if($('#ev_l'))evLoad();
 api('GET','/api/servers').then(function(d){var el=$('#d_srv');if(!el)return;SV.d=d;var l=(d.servers||[]).slice().sort(srvOrder);
  $('#d_srvn').innerHTML=kTech(N(l.filter(srvUp).length)+' / '+N(l.length))+' '+t('connected');el.innerHTML=l.map(function(s){return srvRow(s)}).join('')||kEmpty('nodes',t('No server yet'))})
  .catch(function(e){var el=$('#d_srv');if(el)el.innerHTML=kEmpty('warn',t('Could not load'),esc(t(e.message||'')))})}
