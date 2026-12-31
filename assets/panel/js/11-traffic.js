// ==================================================================== traffic
// The totals, the live line of the panel server, what each server's network card moved, and who used how much.
var TR={srv:null,bad:'',q:'',all:false,view:'sum',key:'',at:null},TR_FIRST=30,TR_P=[['today','Today'],['d7','Last 7 days'],['d30','Last 30 days'],['total','Since the start']];
function pTraffic(){TR.q='';TR.all=false;TR.at=null;
 $('#pg').innerHTML='<div class="ku">'+kuHead('traffic',t('Traffic'),t('What the users used, and what every server moved'),'<button type="button" class="ib bd0" id="tr_rf" title="'+esc(t('Refresh'))+'" aria-label="'+esc(t('Refresh'))+'">'+ic('refresh',17)+'</button>')+'<div id="tr">'+skel()+'</div></div>';
 $('#tr_rf').onclick=trLoad;trLoad();
 S.timer=setInterval(function(){if(S.page=='traffic'&&document.visibilityState=='visible')trTick()},NET.every);
 S.timer2=setInterval(function(){if(S.page=='traffic'&&document.visibilityState=='visible'&&TR.at==null)trSrvLoad()},refreshMs())}
function trLoad(){return Promise.all([api('GET','/api/users'),api('GET','/api/nodes')]).then(function(r){S.users=r[0];S.nodes=r[1];trDraw();trTick();return trSrvLoad()})
 .catch(function(e){var el=$('#tr');if(el&&!$('#tr_ul'))el.innerHTML=kEmpty('warn',t('Could not load'),esc(t(e.message||'')));else fail(e)})}
function trTick(){api('GET','/api/live').then(function(l){netPush(l);netDraw()}).catch(function(e){console.warn(e)})}
function trDraw(){var el=$('#tr');if(!el)return;var us=S.users||[],tot=0,lim=0,lu=0,by={};
 us.forEach(function(u){var used=+u.traffic_used_gb||0,q=+u.traffic_limit_gb||0;tot+=used;if(q>0){lim+=q;lu+=Math.min(used,q)}(u.protocols||'').split(',').forEach(function(p){by[p]=(by[p]||0)+1})});
 var bar=function(name,n,col){return '<div class="kbr"><span class="kbr-l">'+name+'</span><span class="trk"><span class="fil" style="width:'+(us.length?Math.min(100,Math.round(n/us.length*100)):0)+'%'+(col?';background:'+col:'')+'"></span></span><b class="kbr-v tech">'+N(n)+'</b></div>'};
 el.innerHTML=kuStats([[t('Recorded usage'),kTech(gbtxt(tot)),'',t('of {n} users').replace('{n}',N(us.length))],[t('Quota of the users'),kTech(gbtxt(lim)),'',t('{p} of it is used').replace('{p}','\u2066'+(lim>0?Math.round(lu/lim*100):0)+'%\u2069')],
   [t('Download now'),'<span class="tech" id="n_rx">—</span>','',t('Panel server')],[t('Upload now'),'<span class="tech" id="n_tx">—</span>','',t('Panel server')]])+
  kPanel(t('Live network traffic'),netChart(1),{sub:t('Download and upload of the panel server, every 2 seconds')})+
  kPanel(t('Traffic of each server'),'<div class="trs-h"><div class="seg" id="tr_v" role="group" aria-label="'+esc(t('View'))+'">'+[['sum','Summary'],['days','Daily chart']].map(function(x){return '<button type="button" data-v="'+x[0]+'">'+t(x[1])+'</button>'}).join('')+'</div></div><div id="tr_srv">'+skel()+'</div>',{sub:t("Counted on each server's network card; the traffic of a tunnel is on both its servers.")})+
  '<div class="k2">'+kPanel(t('Users by protocol'),CORE4.map(function(p){return bar(esc(p[1]),by[p[0]]||0,PCOL[p[0]])}).join(''))+
   kPanel(t('Users by server'),(S.nodes||[]).map(function(n){return bar('<bdi>'+esc(n.name)+'</bdi>',n.users||0)}).join('')||kEmpty('nodes',t('No server yet')))+'</div>'+
  kPanel(t('Usage by user'),'<div class="srch">'+ic('search',16)+'<label class="vh" for="tr_q">'+t('Search')+'</label><input id="tr_q" type="search" autocomplete="off" placeholder="'+esc(t('Search a user'))+'"></div><div id="tr_ul" class="trul"></div>');
 $('#tr_q').value=TR.q;$('#tr_q').oninput=function(){TR.q=this.value;trUsers()};
 $('#tr_v').onclick=function(e){var b=e.target.closest('[data-v]');if(b){TR.view=b.dataset.v;trSrv()}};
 $('#tr_ul').onclick=function(e){var b=e.target.closest('[data-u]');if(b)return editUser(+b.dataset.u);if(e.target.closest('#tr_more')){TR.all=true;trUsers()}};
 netWire();trUsers();if(TR.srv)trSrv()}

// ---------------------------------------------------------------- the servers
// what every server's network card moved: VPN users, tunnels in and out, everything
function trSrvLoad(){return api('GET','/api/servers/traffic').then(function(d){TR.srv=d;TR.bad='';trSrv()}).catch(function(e){console.warn(e);TR.bad=e.message||'Could not load';if(!TR.srv)trSrv()})}
function trSum(v){return v?v[0]+v[1]:0}
function trCells(r,since){return '<div class="trs-g">'+TR_P.map(function(p){var v=r[p[0]]||[0,0];
  return '<div><small>'+t(p[1])+'</small><b class="tech">'+N(bytes(trSum(v)))+'</b><span class="tech"><i>↓ '+N(bytes(v[0]))+'</i><i>↑ '+N(bytes(v[1]))+'</i></span>'+(p[0]=='total'&&since?'<small>'+t('from')+' '+kTech(jdate(since))+'</small>':'')+'</div>'}).join('')+'</div>'}
function trSrv(){var el=$('#tr_srv');if(!el)return;$$('#tr_v [data-v]').forEach(function(b){var on=b.dataset.v==TR.view;b.classList.toggle('on',on);b.setAttribute('aria-pressed',on)});
 if(!TR.srv){el.innerHTML=TR.bad?kEmpty('warn',t('Could not load the traffic of the servers'),esc(t(TR.bad))):skel();return}
 var l=(TR.srv.servers||[]).slice().sort(function(a,b){return (b.none?-1:trSum(b.d30))-(a.none?-1:trSum(a.d30))}),ok=l.filter(function(r){return !r.none});
 if(!l.length){el.innerHTML=kEmpty('nodes',t('No server yet'));return}
 if(TR.view=='days')return trDays(el,ok);
 var all={};TR_P.forEach(function(p){all[p[0]]=ok.reduce(function(a,r){var v=r[p[0]]||[0,0];return [a[0]+v[0],a[1]+v[1]]},[0,0])});
 var head=function(r){var v=r.live||[0,0];return '<div class="trs-n"><span class="dot '+(r.online?'g':'r')+'"></span>'+flagOf(r.cc)+'<b><bdi>'+esc(r.name)+'</bdi></b><span class="sp"></span>'+(r.none?'':'<span class="trs-l tech" title="'+esc(t('Now'))+'"><i>↓ '+rate(v[0])+'</i><i>↑ '+rate(v[1])+'</i></span>')+'</div>'};
 el.innerHTML=(ok.length>1?'<div class="trs all"><div class="trs-n">'+ic('nodes',17)+'<b>'+t('All servers')+'</b></div>'+trCells(all)+'</div>':'')+
  l.map(function(r){return '<div class="trs">'+head(r)+(r.none?'<p class="hint">'+t('This server has to be updated once to count its traffic.')+'</p>':trCells(r,r.since))+'</div>'}).join('')}
// thirty days as columns: every server together or one of them; the days as a list under it
function trDays(el,ok){if(!ok.length){el.innerHTML=kEmpty('traffic',t('No traffic counted yet'));return}
 if(!ok.some(function(r){return r.key==TR.key}))TR.key='';var pick=ok.filter(function(r){return !TR.key||r.key==TR.key}),since=Math.min.apply(null,pick.map(function(r){return r.since})),d0=Math.floor((since+TZ_TEHRAN)/86400),
  ds=pick[0].days.map(function(x,i){return pick.reduce(function(a,r){return [x[0],a[1]+r.days[i][1],a[2]+r.days[i][2]]},[x[0],0,0])}),sum=function(x){return x[1]+x[2]},top=Math.max.apply(null,ds.map(sum).concat([1])),day=function(d){return jdate(d*86400-TZ_TEHRAN+43200)};
 el.innerHTML='<k-select id="tr_k" aria-label="'+esc(t('Server'))+'"><option value="">'+t('All servers')+'</option>'+ok.map(function(r){return '<option value="'+esc(r.key)+'" data-cc="'+esc(r.cc||'')+'"'+(r.key==TR.key?' selected':'')+'>'+esc(r.name)+'</option>'}).join('')+'</k-select>'+
  '<div class="trd"><div class="nch-y tech" aria-hidden="true"><span>'+N(bytes(top))+'</span><span>'+N(bytes(top/2))+'</span><span>0</span></div><div class="trd-p" id="trd_p" role="img" aria-label="'+esc(t('Traffic of the last 30 days'))+'">'+
   ds.map(function(x){return '<i'+(x[0]<d0?' class="no"':'')+'><s style="height:'+(sum(x)?Math.max(1,sum(x)/top*100):0).toFixed(1)+'%"></s></i>'}).join('')+'<div class="nch-t" hidden></div></div></div>'+
  '<div class="nch-x tech" aria-hidden="true"><span>'+day(ds[0][0])+'</span><span>'+day(ds[ds.length-1][0])+'</span></div><p class="hint">'+t('Counted since')+' '+kTech(jdate(since))+'</p>'+
  kFold(t('Every day in numbers'),ds.filter(function(x){return x[0]>=d0}).reverse().map(function(x){return '<div class="trd-r"><span class="tech">'+day(x[0])+'</span><b class="tech">'+N(bytes(sum(x)))+'</b><span class="tech"><i>↓ '+N(bytes(x[1]))+'</i><i>↑ '+N(bytes(x[2]))+'</i></span></div>'}).join(''));
 $('#tr_k').onchange=function(){TR.key=this.value;trSrv()};
 // the day under the finger or the pointer
 var p=$('#trd_p'),tip=$('.nch-t',p),cols=$$('i',p).filter(function(x){return x.parentNode===p}),off=function(){TR.at=null;tip.hidden=true;cols.forEach(function(c){c.classList.remove('on')})},
  at=function(e){var r=p.getBoundingClientRect(),i=Math.max(0,Math.min(ds.length-1,Math.floor((e.clientX-r.left)/r.width*ds.length))),x=ds[i];TR.at=i;cols.forEach(function(c,k){c.classList.toggle('on',k==i)});
   tip.hidden=false;tip.style.left=(i+.5)/ds.length*100+'%';tip.classList.toggle('l',i>ds.length*.55);tip.innerHTML='<b class="tech">'+N(bytes(sum(x)))+'</b><span class="tech">↓ '+N(bytes(x[1]))+'</span><span class="tech">↑ '+N(bytes(x[2]))+'</span><small class="tech">'+day(x[0])+'</small>'};
 p.onpointermove=at;p.onpointerdown=at;p.onpointerleave=off;p.onpointercancel=off;TR.at=null}

// ---------------------------------------------------------------- the users
function trUsers(){var el=$('#tr_ul');if(!el)return;var q=TR.q.trim().toLowerCase(),l=(S.users||[]).filter(function(u){return !q||u.username.toLowerCase().indexOf(q)>=0}).sort(function(a,b){return b.traffic_used_gb-a.traffic_used_gb}),max=TR.all?l.length:TR_FIRST;
 el.innerHTML=l.slice(0,max).map(function(u){var p=usage(u),st=ustate(u);
  return '<button type="button" class="urow" data-u="'+u.id+'"><span class="dot '+(st=='disabled'?'r':st=='finished'?'y':isOn(u)?'g':'')+'"></span><b class="nm"><bdi>'+esc(u.username)+'</bdi></b><span class="uu"><span class="tech">'+N(gbtxt(u.traffic_used_gb))+'</span> '+t('of')+' '+(u.traffic_limit_gb>0?kTech(limTxt(u)):limTxt(u))+'</span>'+
   '<span class="trk"><span class="fil'+(p>85?' hot':'')+'" style="width:'+(p<0?0:Math.max(1,p))+'%"></span></span><span class="up tech">'+(p<0?'—':N(p)+'%')+'</span></button>'}).join('')+
  (l.length>max?'<button type="button" class="b2" id="tr_more">'+t('Show all')+' ('+N(l.length)+')</button>':'')+(l.length?'':kEmpty('users',t(q?'No user with this name':'No user yet')))}
