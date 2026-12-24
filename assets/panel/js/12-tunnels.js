// ---------------------------------------------------------------- tunnels
var TN={d:null};
function tunLoad(){return api('GET','/api/tunnels').then(function(d){TN.d=d;return d})}
// servers in two groups, inside Iran and abroad (a server without a location counts as abroad)
var SRV_GROUPS=[['iran','Iran servers'],['abroad','Abroad servers']];
function srvLoc(s){return s.loc=='iran'?'iran':'abroad'}
function srvOptGroups(list,fn){return SRV_GROUPS.map(function(g){var l=list.filter(function(s){return srvLoc(s)==g[0]});return l.length?'<optgroup label="'+esc(t(g[1]))+'">'+l.map(fn).join('')+'</optgroup>':''}).join('')}
function tunSrv(id){var l=(TN.d&&TN.d.servers)||[];for(var i=0;i<l.length;i++)if(l[i].id==id)return l[i];return {id:id,name:id}}
function tunStateTxt(s){return {up:t('Connected'),partial:t('Connecting…'),down:t('Disconnected'),off:t('Off')}[s]||s}
function tunCol(s){return s=='up'?'#3ddc97':s=='partial'?'#f5b942':s=='off'?'#8a8f98':'#ff6b6b'}
// the transports of a kanki-tunnel link (the controller refuses any other)
var TN_TR=['tcp','wss','kcp','hq','h2','game','faketcp'];
function tunTr(x){return {tcp:'TCP',wss:'WSS (TLS)',kcp:'KCP',hq:'HQ (masked QUIC)',h2:'H2 (HTTP/2 + TLS)',game:'Game-FEC Pro',faketcp:'FakeTCP (UDP→TCP)',awg:'AmneziaWG',fwd:t('Direct (kernel)')}[x]||x}

// ---- the live map (canvas): entries on one side, exits on the other.
// Each connected tunnel is a glowing fibre: packets leave the entry plain, pass the lock in the middle
// and arrive encrypted (tunnel colour); smaller return packets flow back. More traffic = more packets,
// higher ping = slower packets. The animation keeps running between data refreshes.
// every Iran server has its own colour on the map (green, blue, violet, pink; a fifth starts again);
// red is kept for a tunnel that is down
var TMIR=['#3ddc97','#6fb6ff','#c084fc','#f472b6'];
function tmIran(sv){return sv.filter(function(s){return srvLoc(s)=='iran'}).sort(function(a,b){return String(a.name).localeCompare(String(b.name))})}
function tmIrCol(sv){var o={};tmIran(sv).forEach(function(s,i){o[s.id]=TMIR[i%TMIR.length]});return o}
var TM={reg:{},raf:0,t0:(window.performance?performance.now():Date.now())};
function tmStart(){if(TM.raf)return;
 var loop=function(){var cs=document.querySelectorAll('canvas.tmapcv');if(!cs.length){TM.raf=0;return}TM.raf=requestAnimationFrame(loop);
  if(document.visibilityState!='visible')return;var T=((window.performance?performance.now():Date.now())-TM.t0)/1000;
  if(TM.still)T=12.3;for(var i=0;i<cs.length;i++)tmDraw(cs[i],T)};
 TM.still=window.matchMedia&&matchMedia('(prefers-reduced-motion: reduce)').matches;TM.raf=requestAnimationFrame(loop)}
function tmRgb(hex){hex=String(hex||'').trim();if(hex.charAt(0)!='#')return [245,196,81];if(hex.length==4)hex='#'+hex[1]+hex[1]+hex[2]+hex[2]+hex[3]+hex[3];return [parseInt(hex.substr(1,2),16),parseInt(hex.substr(3,2),16),parseInt(hex.substr(5,2),16)]}
function tmA(c,a){return 'rgba('+c[0]+','+c[1]+','+c[2]+','+a+')'}
function tmMix(c1,c2,k){return [Math.round(c1[0]+(c2[0]-c1[0])*k),Math.round(c1[1]+(c2[1]-c1[1])*k),Math.round(c1[2]+(c2[2]-c1[2])*k)]}
function tmTheme(){var cs=getComputedStyle(document.body),g=function(v,d){return (cs.getPropertyValue(v)||d).trim()||d},light=document.body.classList.contains('light');
 return {a:tmRgb(g('--a','#F5C451')),al:tmRgb(g('--al','#FFE9A6')),ad:tmRgb(g('--ad','#B8862B')),t:g('--t','#F7F1E3'),s:g('--s','#A89C82'),light:light,disc:light?'#fbf6ec':'#120e08'}}
function tmRound(c,x,y,w,h,r){c.beginPath();c.moveTo(x+r,y);c.arcTo(x+w,y,x+w,y+h,r);c.arcTo(x+w,y+h,x,y+h,r);c.arcTo(x,y+h,x,y,r);c.arcTo(x,y,x+w,y,r);c.closePath()}
// what each tunnel is good for, from the lab and the field (the form and the tunnel list)
var TSUIT={game:['game','loss','best'],kcp:['game','loss'],faketcp:['game','udpcut'],hq:['speed','stealth'],h2:['stealth','steady'],
 tcp:['steady'],wss:['stealth','steady'],'k:awg':['game','light'],'k:fwd':['game','light']};
var TSUITL={game:['🎮','Good for games'],loss:['📉','Good on lossy lines'],best:['⭐','Recommended when packets are lost'],speed:['🚀','Fast downloads'],
 steady:['🔗','Steady'],stealth:['🕶','Hard to block'],udpcut:['🧱','When UDP is cut or slowed'],light:['🪶','Lightest, no extra bytes']};
function tunSuitKey(x){return x.kind=='awg'||x.kind=='fwd'?'k:'+x.kind:(x.transport||'')}
// full badges (the form) or only the icons (a tunnel row)
function tunSuit(k,short){var l=TSUIT[k]||[];if(!l.length)return '';
 return '<span class="tsuit'+(short?' sh':'')+'">'+l.map(function(z){var d=TSUITL[z];return '<i class="ts-'+z+'" title="'+esc(t(d[1]))+'">'+d[0]+(short?'':' '+t(d[1]))+'</i>'}).join('')+'</span>'}
// short tunnel names for the map: HQ-QUIC, KCP, WSS, AWG+WSS …
function tunShort(x){var S={tcp:'TCP',wss:'WSS',kcp:'KCP',hq:'HQ-QUIC',h2:'H2',game:'Game-FEC',faketcp:'FakeTCP'};
 if(x.kind=='fwd')return x.fwd&&x.fwd.mode=='gre'?'GRE':'NAT';if(x.kind=='awg')return 'AWG'+(x.awg&&x.awg.wrap?'+'+(S[x.transport]||x.transport):'');
 return x.transport=='game'&&x.fec=='auto'?'Game-FEC Pro':S[x.transport]||x.transport||'?'}

// ---- the page: the map, the tunnels, then the servers' tunnel agents. Tunnels live on the kanki-tunnel
// controller; the panel shows its copy (refreshed every few seconds) and passes the admin's changes on.
function pTunnels(){KAcc.open.tn='';KAcc.draw.tn=function(){var l=$('#tn_list');if(l&&TN.d)l.innerHTML=tunList(TN.d)};
 $('#pg').innerHTML='<div class="ku">'+kuHead('tunnel',t('Tunnels'),t('Encrypted tunnels between your servers: users connect to the entry, traffic leaves from the exit'),
  '<button class="btn" onclick="tunEdit()">'+ic('plus',15)+' '+t('Tunnel')+'</button><button class="b2" onclick="tunMore()" aria-label="'+esc(t('More'))+'">⋯ '+t('More')+'</button>')+
 '<div id="tn_cfg"></div><div class="card tmapc"><nav class="tmtabs" id="tn_mt" role="tablist"></nav><div id="tn_map"><span class="muted">'+t('Loading…')+'</span></div><div class="tkpi" id="tn_kpi"></div></div>'+
 '<div class="ku-tools tnf" id="tn_f"></div><div id="tn_list"></div><div id="tn_ag"></div></div>';
 tunRefresh();clearInterval(S.timer);S.timer=setInterval(function(){if(!$('#modal').classList.contains('on')&&document.visibilityState=='visible')tunRefresh(true)},refreshMs())}
function tunRefresh(quiet){return tunLoad().then(tunDraw).catch(function(e){if(!quiet)fail(e)})}
// the map shows every Iran server, or one of them (its tunnels side by side); remembered on this browser
var TNV={v:(function(){return lsGet('kk_tmview')||'all'})()};
// the map's Iran tab and the list's server filter are one choice: picking one sets the other
function tunView(v){TNV.v=v;TNF.f=v=='all'?'':v;KAcc.open.tn='';lsSet('kk_tmview',v);lsSet('kk_tnf',TNF.f);var m=$('#tn_map');if(m)m.dataset.sig='';if(TN.d)tunDraw(TN.d)}
function tunDraw(d){var m=$('#tn_map');if(!m)return;var sv=d.servers||[],tl=d.tunnels||[];
 var irs=tmIran(sv),col=tmIrCol(sv);if(TNV.v!='all'&&!col[TNV.v])TNV.v='all';
 var vt=TNV.v=='all'?tl:tl.filter(function(x){return x.entry==TNV.v||x.exit==TNV.v});
 var up=vt.filter(function(x){return x.state=='up'}).length,on=sv.filter(function(s){return s.online}).length,rx=0,tx=0;
 vt.forEach(function(x){var s=x.entry_status;if(s){rx+=s.rx_bytes||0;tx+=s.tx_bytes||0}});
 $('#tn_cfg').innerHTML=tunCfgNote(d)+tunStrays(d);
 var mt=$('#tn_mt');if(mt)mt.innerHTML=irs.length?[['all',t('All')]].concat(irs.map(function(s){return [s.id,esc(s.name)]})).map(function(x){
   return '<button type="button" role="tab" aria-selected="'+(TNV.v==x[0])+'" class="'+(TNV.v==x[0]?'on':'')+'" onclick="tunView(\''+jsa(x[0])+'\')">'+(col[x[0]]?'<i style="background:'+col[x[0]]+'"></i>':'')+x[1]+'</button>'}).join(''):'';
 var sig=TNV.v+JSON.stringify([sv.map(function(s){return [s.id,s.name,s.online,s.local,s.loc]}),tl.map(function(x){return [x.id,x.entry,x.exit,x.state,x.transport,Math.round(((x.entry_status||{}).rtt_ms||0)/10)]})]);
 var mh=tunMap(d,TNV.v);if(m.dataset.sig!==sig||!m.querySelector('canvas')){m.dataset.sig=sig;m.innerHTML=mh}
 $('#tn_kpi').innerHTML='<div><small>'+t('Tunnels connected')+'</small><b style="color:'+(up==vt.length&&vt.length?'var(--ok)':'inherit')+'">'+N(up)+' / '+N(vt.length)+'</b></div><div><small>'+t('Servers online')+'</small><b>'+N(on)+' / '+N(sv.length)+'</b></div><div><small>'+t('Through the tunnels')+'</small><b class="ltr">↑ '+bytes(tx)+' · ↓ '+bytes(rx)+'</b></div>';
 tunFilterBar(d);if(!accBusy('tn'))$('#tn_list').innerHTML=tunList(d);
 $('#tn_ag').innerHTML=tunAgents(d)}
// the controller is not set, or the panel cannot reach it: say so above the map
function tunCfgNote(d){
 if(!d.configured)return '<div class="warnbox">'+t('Tunnels run on the kanki-tunnel controller. Set its address and key first.')+' <button class="b2 sm" onclick="tunApi()">⚙ '+t('Tunnel controller')+'</button></div>';
 if(d.error)return '<div class="warnbox ltr">'+t('The tunnel controller does not answer')+': '+esc(d.error)+(d.at?' · '+t('Last contact')+': '+ago(d.at):'')+'</div>';
 return ''}
// a server's flag on this page, only when its country is known
function tnFlag(s){return s&&s.cc?flagOf(s.cc)+' ':''}
function tunMore(){kuMenu(t('Tunnels'),'',[['⚙ '+t('Tunnel controller'),'tunApi()'],['⇪ '+t('Update all'),'updateAll()']])}
var TNF={f:(function(){return lsGet('kk_tnf')||''})()};
function tunFilter(v){TNF.f=v;lsSet('kk_tnf',v);KAcc.open.tn='';
 // an Iran server picked in the list also turns the map to it (another server: the whole map)
 var sv=TN.d?(TN.d.servers||[]).filter(function(s){return s.id==v})[0]:null;TNV.v=sv&&srvLoc(sv)=='iran'?v:'all';lsSet('kk_tmview',TNV.v);
 var m=$('#tn_map');if(m)m.dataset.sig='';if(TN.d){tunDraw(TN.d);if($('#tn_list')){tunFilterBar(TN.d);$('#tn_list').innerHTML=tunList(TN.d)}}}
function tunFilterBar(d){var el=$('#tn_f');if(!el)return;var tl=d.tunnels||[],sv=(d.servers||[]).filter(function(s){return tl.some(function(x){return x.entry==s.id||x.exit==s.id})});
 if(TNF.f&&!sv.some(function(s){return s.id==TNF.f}))TNF.f='';
 var b=function(id,label,n){return '<button type="button" class="'+(TNF.f==id?'on':'')+'" onclick="tunFilter(\''+jsa(id)+'\')">'+label+(n!=null?'<em>'+N(n)+'</em>':'')+'</button>'};
 var cnt=function(id){return tl.filter(function(x){return x.entry==id||x.exit==id}).length};
 var ir=sv.filter(function(s){return srvLoc(s)=='iran'}),ab=sv.filter(function(s){return srvLoc(s)!='iran'});
 el.innerHTML=sv.length<2?'':'<div class="tnf-l">'+b('',t('All servers'),tl.length)+ab.concat(ir).map(function(s){return b(s.id,tnFlag(s)+esc(s.name),cnt(s.id))}).join('')+'</div>'}
function tunList(d){var tl=(d.tunnels||[]).filter(function(x){return !TNF.f||x.entry==TNF.f||x.exit==TNF.f});
 if(!(d.tunnels||[]).length)return kuGroup(t('Tunnels'),0,'','<p class="muted ku-empty">'+t('No tunnels yet')+' · <a href="javascript:tunEdit()">'+t('Make the first tunnel')+'</a></p>');
 if(!tl.length)return kuGroup(t('Tunnels'),0,'','<p class="muted ku-empty">'+t('Nothing found')+'</p>');
 var sv=d.servers||[],col=tmIrCol(sv),groups=[],by={};
 tl.forEach(function(x){var k=col[x.entry]?x.entry:col[x.exit]?x.exit:'';if(!by[k]){by[k]=[];groups.push(k)}by[k].push(x)});
 groups.sort(function(a,b){return (a?0:1)-(b?0:1)||String(tunSrv(a).name).localeCompare(String(tunSrv(b).name))});
 return groups.map(function(k){var l=by[k].sort(function(a,b){return String(tunSrv(a.exit).name).localeCompare(String(tunSrv(b.exit).name))||String(a.name).localeCompare(String(b.name))}),up=l.filter(function(x){return x.state=='up'}).length;
   var title=k?'<i class="tn-dot" style="background:'+col[k]+'"></i>'+esc(tunSrv(k).name):t('Other tunnels');
   return kuGroup(title,null,'<span class="ku-n">'+N(up)+' / '+N(l.length)+' '+t('connected')+'</span>','<div class="kxl">'+l.map(tunRow).join('')+'</div>')}).join('')}
// the ports a tunnel carries as small chips: TCP and UDP apart, «443→8443» when the exit port differs;
// past six a «+N» (the tunnel's window lists them all)
function tnPortList(x){var aw=x.kind=='awg'?(x.awg||{}):null,o={tcp:[],udp:[]},add=function(k,l){(l||[]).forEach(function(v){String(v).split(',').forEach(function(z){z=z.trim();if(z)o[k].push(z)})})};
 add('tcp',x.tcp);add('udp',x.udp);if(aw){add('tcp',aw.fwd_tcp);add('udp',aw.fwd_udp)}return o}
function tnPortChip(z){var p=String(z).split(':'),a=p[0].replace('-','–');return '<i dir="ltr">'+esc(a)+(p[1]&&p[1]!=p[0]?'<u>→</u>'+esc(p[1].replace('-','–')):'')+'</i>'}
function tnPorts(x,all){var o=tnPortList(x),h='';['tcp','udp'].forEach(function(k){var l=o[k];if(!l.length)return;var cut=all?l.length:Math.min(l.length,l.length>6?5:6);
  h+='<span class="tnpc"><em class="fwp '+k+'">'+k.toUpperCase()+'</em>'+l.slice(0,cut).map(tnPortChip).join('')+(l.length>cut?'<i class="more">+'+N(l.length-cut)+'</i>':'')+'</span>'});
 return h?'<span class="tnps">'+h+'</span>':''}
// one tunnel: state, route and name on the first line; transport, ping and ports under it
function tunRow(x){var e=tunSrv(x.entry),xs=tunSrv(x.exit),es=x.entry_status||{},st=x.state=='up'?'g':x.state=='partial'?'y':x.state=='off'?'':'r';
 var head='<span class="dot '+st+'"></span><b>'+esc(x.name||(e.name+' → '+xs.name))+'</b>'+tunSuit(tunSuitKey(x),1)+'<span class="sp"></span>'+
  '<span class="kxr-st '+st+'">'+(x.state=='up'&&es.rtt_ms?'<bdi class="ltr">'+N(es.rtt_ms)+' ms</bdi>':tunStateTxt(x.state))+'</span>'+
  '<span class="tn-l2"><span class="tn-flow"><span class="tn-e"><bdi>'+esc(e.name)+'</bdi></span><i class="tn-ar" aria-hidden="true">➔</i><span class="kxr-st tn-p">'+esc(tunShort(x))+'</span>'+
   '<i class="tn-ar" aria-hidden="true">➔</i><span class="tn-x">'+tnFlag(xs)+'<bdi>'+esc(xs.name)+'</bdi></span></span>'+tnPorts(x)+'</span>';
 return accRow('tn',x.id,head,function(){return tunBody(x)},x.enabled?'':'off')}
function tunBody(x){var e=tunSrv(x.entry),xs=tunSrv(x.exit),es=x.entry_status||{},xx=x.exit_status||{},aw=x.kind=='awg'?(x.awg||{}):null,fw=x.kind=='fwd'?(x.fwd||{}):null;
 var err=es.error?e.name+': '+es.error:xx.error?xs.name+': '+xx.error:'';
 var tr=fw?t('Direct (kernel)')+' · '+(fw.mode=='gre'?'GRE':'NAT'):aw?'AWG'+(aw.wrap?' ⟶ '+tunTr(x.transport):''):x.transport=='game'&&x.fec=='auto'?'Game-FEC Pro':tunTr(x.transport);
 var info=[[t('Transport'),esc(tr)],[t('Ping'),es.rtt_ms?'<span class="ltr">'+N(es.rtt_ms)+' ms</span>':'—']];
 if(!fw)info.push([t('Links'),'<span class="ltr">'+N(es.links||0)+' / '+N(es.want||x.conns||1)+'</span>']);
 info.push([t('Traffic'),'<span class="ltr">↑'+bytes(es.tx_bytes||0)+' ↓'+bytes(es.rx_bytes||0)+'</span>']);
 if(!fw)info.push([t('Mode'),x.mode=='direct'?t('direct'):t('reverse')],[t('Port'),'<span class="ltr">'+esc(String(aw&&!aw.wrap?aw.port:x.port))+' · '+esc(x.dial||t('automatic'))+'</span>']);
 // loss and jitter of the last minute, measured through the tunnel by the controller
 var w=(x.judged||{}).window;if(w&&w.n)info.splice(2,0,[t('Loss'),'<span class="ltr '+(w.loss>=3?'c-r':w.loss>0?'c-y':'c-g')+'">'+(Math.round(w.loss*10)/10)+'%</span>'],[t('Jitter'),'<span class="ltr">'+(Math.round(w.jit*10)/10)+' ms</span>']);
 if(aw&&((aw.routes||[]).length||(aw.src_routes||[]).length))info.push(['AWG','<span class="ltr">'+esc(((aw.routes||[]).length?'→ '+aw.routes.join(' '):'')+((aw.src_routes||[]).length?' ⇠ '+aw.src_routes.join(' '):''))+'</span>']);
 var ap=tnPorts(x,1);
 return '<div class="tn-info">'+info.map(function(r){return '<div><small>'+r[0]+'</small><b>'+r[1]+'</b></div>'}).join('')+'</div>'+
  (ap?'<div class="tn-allp"><small>'+t('Ports it carries')+'</small>'+ap+'</div>':'')+
  (err&&x.state!='up'?'<div class="warnbox ltr" style="margin:8px 0 0">'+esc(err)+'</div>':'')+
  kuSwitch(t('Tunnel on'),x.enabled,"tunOn('"+jsa(x.id)+"',this.checked)")+
  '<div class="kxacts"><button class="btn sm" onclick="tunEdit(\''+jsa(x.id)+'\')">'+ic('edit',13)+' '+t('Edit')+'</button></div>'+
  '<div class="ku-danger"><button class="b2 sm bd" onclick="tunDel(\''+jsa(x.id)+'\')">'+ic('trash',13)+' '+t('Delete')+'</button></div>'}
function tunOf(id){return ((TN.d&&TN.d.tunnels)||[]).filter(function(x){return x.id==id})[0]||null}
// a tunnel as the controller takes it back (its known fields only; keys and numbers stay on the controller)
var TN_AWG=['port','profile','mtu','keepalive','wrap','wrap_port','lockdown','nat_exit','routes','src_routes','fwd_tcp','fwd_udp','fwd_target'];
function tunInput(x){var b={};['name','entry','exit','kind','mode','transport','port','conns','tcp','udp','target','sni','host','path','dial','bind','frag','fec','dup','enabled'].forEach(function(k){if(x[k]!==undefined&&x[k]!==null)b[k]=x[k]});
 if(x.kind=='awg'&&x.awg){b.awg={};TN_AWG.forEach(function(k){if(x.awg[k]!==undefined)b.awg[k]=x.awg[k]})}
 if(x.kind=='fwd'&&x.fwd)b.fwd={mode:x.fwd.mode};return b}
function tunOn(id,on){var x=tunOf(id);if(!x)return;var b=tunInput(x);b.enabled=!!on;
 api('PUT','/api/tunnels/'+encodeURIComponent(id),b).then(function(){toast(t('Done'));tunRefresh()}).catch(function(e){fail(e);tunRefresh()})}
function tunDel(id){if(!confirm(t('Delete this tunnel? It stops on both servers and its ports are closed in their firewalls.')))return;api('DELETE','/api/tunnels/'+encodeURIComponent(id)).then(function(){toast(t('Done'));tunRefresh()}).catch(fail)}

// ---- the tunnel form (one form for every kind: the parts that do not fit the kind are hidden)
function tunPorts(v){return String(v||'').split(/[\s,]+/).map(function(z){return z.trim()}).filter(Boolean)}
function tunSel(id,v,opts){return '<select id="'+id+'">'+opts.map(function(o){return '<option value="'+esc(o[0])+'"'+(o[0]==v?' selected':'')+'>'+esc(o[1])+'</option>'}).join('')+'</select>'}
function tunIn(id,label,v,ph,cls){return '<label class="f">'+label+'</label><input id="'+id+'" class="'+(cls||'ltr')+'" value="'+esc(v==null?'':String(v))+'"'+(ph?' placeholder="'+esc(ph)+'"':'')+'>'}
function tunChk(id,label,on){return '<label style="display:flex;gap:8px;align-items:center;margin-top:10px;cursor:pointer"><input type="checkbox" id="'+id+'" style="width:auto"'+(on?' checked':'')+'><span>'+label+'</span></label>'}
function tunEdit(id){if(!TN.d)return tunLoad().then(function(){tunEdit(id)}).catch(fail);
 if(!TN.d.configured){tunApi();return}
 var x=id?tunOf(id):null;if(id&&!x){toast(t('Nothing found'),1);return}
 var sv=TN.d.servers||[],ir=sv.filter(function(s){return srvLoc(s)=='iran'})[0],ab=sv.filter(function(s){return srvLoc(s)!='iran'})[0];
 x=x||{kind:'link',mode:'reverse',transport:'tcp',conns:4,enabled:true,entry:ir?ir.id:'',exit:ab?ab.id:'',tcp:[],udp:[],awg:{profile:'classic',keepalive:25,nat_exit:true}};
 var aw=x.awg||{},fw=x.fwd||{mode:'nat'};
 var srvOpt=function(v){return function(s){var a=s.agent,tag=!a||!a.enrolled?' · '+t('no agent'):!a.online?' · '+t('offline'):'';return '<option value="'+esc(s.id)+'"'+(s.id==v?' selected':'')+'>'+esc(s.name+tag)+'</option>'}};
 modal(mhead(id?t('Edit tunnel'):t('New tunnel'),id||'')+
  tunIn('tf_nm',t('Name'),x.name||'','','')+
  '<div class="g2"><div><label class="f">'+t('Entry (users connect here)')+'</label><select id="tf_en">'+srvOptGroups(sv,srvOpt(x.entry))+'</select></div>'+
  '<div><label class="f">'+t('Exit (traffic leaves here)')+'</label><select id="tf_ex">'+srvOptGroups(sv,srvOpt(x.exit))+'</select></div></div>'+
  '<label class="f">'+t('Kind')+'</label>'+tunSel('tf_kd',x.kind,[['link',t('Kanki link (TCP, WSS, KCP, HQ, H2, Game, FakeTCP)')],['awg','AmneziaWG'],['fwd',t('Direct (kernel)')+' · NAT / GRE']])+
  '<div data-k="fwd"><label class="f">'+t('Kernel mode')+'</label>'+tunSel('tf_fm',fw.mode,[['nat','NAT (iptables)'],['gre','GRE']])+'</div>'+
  '<div data-k="awg">'+tunIn('tf_ap',t('AmneziaWG port (UDP)'),aw.port||'',t('automatic'))+
   '<label class="f">'+t('Profile')+'</label>'+tunSel('tf_apr',aw.profile||'classic',[['classic','Classic'],['heavy','Heavy'],['mimic','Mimic (awg-tools 1.5+)']])+
   '<div class="g2"><div>'+tunIn('tf_amt','MTU',aw.mtu||'',t('automatic'))+'</div><div>'+tunIn('tf_aka',t('Keepalive (s)'),aw.keepalive==null?25:aw.keepalive)+'</div></div>'+
   tunIn('tf_aft',t('TCP ports it carries'),(aw.fwd_tcp||[]).join(', '),'443, 8443:443')+tunIn('tf_afu',t('UDP ports it carries'),(aw.fwd_udp||[]).join(', '),'51820')+
   tunIn('tf_atg',t('Target on the exit (empty = the exit itself)'),aw.fwd_target||'')+
   tunIn('tf_art',t('Networks routed through the link'),(aw.routes||[]).join(', '),'0.0.0.0/0')+tunIn('tf_asr',t('Source networks sent into the link'),(aw.src_routes||[]).join(', '),'10.8.0.0/24')+
   tunChk('tf_anx',t('NAT on the exit'),aw.nat_exit)+tunChk('tf_awr',t('Carry AmneziaWG inside a Kanki link'),aw.wrap)+
   '<div id="tf_awx">'+tunIn('tf_awp',t('Local wrapper port on the entry'),aw.wrap_port||'',t('automatic'))+tunChk('tf_alk',t('Only this machine may use the wrapper (lockdown)'),aw.lockdown)+'</div>'+
   (id?tunChk('tf_ark',t('Make new keys'),false):'')+'</div>'+
  '<div data-k="link"><label class="f">'+t('Transport')+'</label>'+tunSel('tf_tr',x.transport||'tcp',TN_TR.map(function(k){return [k,tunTr(k)]}))+'<div id="tf_suit"></div>'+
   '<div class="g2"><div>'+tunIn('tf_pt',t('Tunnel port'),x.port||'',t('automatic'))+'</div><div>'+tunIn('tf_cn',t('Parallel links'),x.conns==null?4:x.conns)+'</div></div>'+
   '<label class="f">'+t('Mode')+'</label>'+tunSel('tf_md',x.mode||'reverse',[['reverse',t('reverse')+' · '+t('the exit dials the entry')],['direct',t('direct')+' · '+t('the entry dials the exit')]])+'</div>'+
  '<fieldset class="via"><legend>'+t('Address the other server dials')+'</legend><div id="tf_via"></div>'+tunIn('tf_dl','',x.dial||'',t('empty = the address the server reports from'))+'<small class="hint" id="tf_vh"></small></fieldset>'+
  '<div data-k="ports">'+tunIn('tf_tcp',t('TCP ports it carries'),(x.tcp||[]).join(', '),'443, 8443:443')+tunIn('tf_udp',t('UDP ports it carries'),(x.udp||[]).join(', '),'51820')+
   tunIn('tf_tg',t('Target on the exit (empty = the exit itself)'),x.target||'')+'</div>'+
  '<details style="margin-top:12px"><summary>'+t('Advanced')+'</summary>'+
   tunIn('tf_bd',t('Listen address on the entry (empty = every address)'),x.bind||'','127.0.0.1')+
   '<div data-k="link">'+tunIn('tf_sn','SNI',x.sni||'','www.example.com')+tunIn('tf_hs','Host',x.host||'')+tunIn('tf_ph',t('Path'),x.path||'','/')+
   tunIn('tf_fc','FEC',x.fec||'','auto · off · 8:3')+tunChk('tf_fr',t('Split the first packet (fragment)'),x.frag)+tunChk('tf_dp',t('Send every packet twice'),x.dup)+'</div></details>'+
  tunChk('tf_on',t('Tunnel on'),x.enabled!==false)+
  '<div class="g2" style="margin-top:12px"><button class="b2" onclick="closeModal()">'+t('Cancel')+'</button><button class="btn" id="tf_go">'+t('Save')+'</button></div>','wide');
 var show=function(){var k=$('#tf_kd').value,wr=$('#tf_awr').checked;
  $$('#mbox [data-k]').forEach(function(el){var d=el.dataset.k;el.style.display=(d==k||(d=='link'&&k=='awg'&&wr)||(d=='ports'&&k!='awg'))?'':'none'});
  $('#tf_awx').style.display=wr?'':'none';$('#tf_suit').innerHTML=tunSuit(k=='link'?$('#tf_tr').value:'k:'+k)};
 // the listening server's main address, its CDN address (a CDN passes only WSS), or one typed by hand
 var via=id?(x.via||'own'):'main',viaDraw=function(){var k=$('#tf_kd').value,ls=tunSrv(k!='fwd'&&$('#tf_md').value=='direct'?$('#tf_ex').value:$('#tf_en').value),cdnOk=k=='link'&&$('#tf_tr').value=='wss'&&!!ls.cdn;
  if(via=='cdn'&&!cdnOk)via='main';
  $('#tf_via').innerHTML=[['main',t('Main address'),ls.main||ls.host||'',true],['cdn',t('CDN address'),ls.cdn||'',cdnOk],['own',t('Another address'),'',true]].map(function(o){return '<label class="chk'+(o[3]?'':' dis')+'"><input type="radio" name="tf_v" value="'+o[0]+'"'+(via==o[0]?' checked':'')+(o[3]?'':' disabled')+'><span>'+o[1]+(o[2]?' <bdi class="ltr muted">'+esc(o[2])+'</bdi>':'')+'</span></label>'}).join('');
  $('#tf_dl').style.display=via=='own'?'':'none';
  $('#tf_vh').textContent=cdnOk?t('A CDN passes only the ports 443, 2053, 2083, 2087, 2096 and 8443.'):!ls.cdn?t('This server has no CDN address: write one in Servers to use it here.'):t('Only the WSS transport goes through a CDN.')};
 $('#tf_via').onchange=function(e){via=e.target.value;viaDraw()};
 ['tf_kd','tf_awr','tf_tr'].forEach(function(i){$('#'+i).onchange=function(){show();viaDraw()}});['tf_en','tf_ex','tf_md'].forEach(function(i){$('#'+i).addEventListener('change',viaDraw)});show();viaDraw();
 $('#tf_go').onclick=function(){var v=function(i){return $('#'+i).value.trim()},n=function(i){return parseInt(v(i),10)||0},k=v('tf_kd');
  var b={name:v('tf_nm'),entry:v('tf_en'),exit:v('tf_ex'),kind:k,mode:v('tf_md'),transport:v('tf_tr'),port:n('tf_pt'),conns:n('tf_cn'),
   tcp:k=='awg'?[]:tunPorts(v('tf_tcp')),udp:k=='awg'?[]:tunPorts(v('tf_udp')),target:k=='awg'?'':v('tf_tg'),
   sni:v('tf_sn'),host:v('tf_hs'),path:v('tf_ph'),dial:v('tf_dl'),bind:v('tf_bd'),fec:v('tf_fc'),frag:$('#tf_fr').checked,dup:$('#tf_dp').checked,enabled:$('#tf_on').checked};
  if(via!='own')b.via=via;
  if(!b.name){toast(t('Type a name'),1);return}
  if(b.entry==b.exit){toast(t('Entry and exit must be two different servers'),1);return}
  if(k=='fwd'){b.fwd={mode:v('tf_fm')};b.mode='reverse';b.transport='';b.port=0;b.conns=0}
  if(k=='awg'){b.awg={port:n('tf_ap'),profile:v('tf_apr'),mtu:n('tf_amt'),keepalive:n('tf_aka'),wrap:$('#tf_awr').checked,wrap_port:n('tf_awp'),lockdown:$('#tf_alk').checked,
    nat_exit:$('#tf_anx').checked,routes:tunPorts(v('tf_art')),src_routes:tunPorts(v('tf_asr')),fwd_tcp:tunPorts(v('tf_aft')),fwd_udp:tunPorts(v('tf_afu')),fwd_target:v('tf_atg')};
   if($('#tf_ark')&&$('#tf_ark').checked)b.awg.regen_keys=true;
   if(!b.awg.wrap){b.transport='';b.port=0;b.conns=0}}
  var go=$('#tf_go');go.disabled=true;
  api(id?'PUT':'POST',id?'/api/tunnels/'+encodeURIComponent(id):'/api/tunnels',b).then(function(){closeModal();toast(t('Saved'));tunRefresh()}).catch(function(e){go.disabled=false;fail(e)})}}

// ---- the servers' tunnel agents: each server runs a kanki-tunnel agent enrolled on the controller
function tunAgentTxt(a){return !a?t('Not installed'):!a.enrolled?t('Waiting for the install command'):a.online?t('Connected'):t('Disconnected')}
// the agent of a server that was deleted, still named by tunnels: only the admin knows whether they may go
function tunStrays(d){return (d.strays||[]).map(function(x){return '<p class="redline"><span>'+t('This server was deleted, but {n} tunnels still name it').replace('{n}',N(x.tunnels.length))+': <b>'+esc(x.name)+'</b> <bdi class="ltr">'+esc(x.tunnels.join(', '))+'</bdi></span><button class="b2 sm bd" onclick="tunStrayDel(\''+jsa(x.id)+'\')">'+t('Delete them')+'</button></p>'}).join('')}
function tunStrayDel(id){kAsk(t('Delete this agent and its tunnels?'),t('Tunnels'),t('Delete'),1).then(function(ok){if(ok)api('DELETE','/api/tunnels/agents/'+encodeURIComponent(id)).then(function(){toast(t('Done'));tunRefresh()}).catch(fail)})}
function tunAgents(d){if(!d.configured)return '';var sv=d.servers||[];
 return kuGroup(t('Tunnel agents'),sv.length,'',sv.length?'<div class="list">'+sv.map(function(s){var a=s.agent,c=!a?'':a.online?'g':a.enrolled?'r':'y';
   return '<div class="li"><span><b>'+tnFlag(s)+esc(s.name)+'</b> <span class="badge '+c+'">'+tunAgentTxt(a)+'</span>'+
    '<small class="muted ltr" style="display:block">'+esc([a&&a.version?'v'+a.version:'',a&&a.seen_ip?a.seen_ip:'',a&&a.seen_at?ago(a.seen_at):''].filter(Boolean).join(' · '))+'</small></span>'+
    '<span class="row" style="gap:6px"><button class="b2 sm" onclick="tunJoin(\''+jsa(s.id)+'\')">'+ic('link',13)+' '+t(a&&a.enrolled?'New command':'Install command')+'</button>'+
    (a?'<button class="b2 sm bd" onclick="tunAgentDel(\''+jsa(s.id)+'\')">'+ic('trash',13)+'</button>':'')+'</span></div>'}).join('')+'</div>':'<p class="muted ku-empty">'+t('No servers yet')+'</p>')}
function tunJoin(sid){var s=tunSrv(sid);if(s.agent&&s.agent.enrolled&&!confirm(t('A new command makes the old one stop working. Continue?')))return;
 api('POST','/api/tunnels/agents/'+encodeURIComponent(sid)+'/join').then(function(r){
  modal(mhead(t('Command for')+' '+s.name)+'<label class="f">'+t('Run this on the server, as root (Ubuntu / Debian)')+'</label><pre class="cmd" id="tn_cmd">'+esc(r.command||'')+'</pre>'+
   '<button class="btn" style="width:100%" id="tn_cp">'+ic('link',16)+' '+t('Copy command')+'</button>'+
   '<p class="muted" style="margin:10px 0 0">'+t('The command works once, until it expires.')+(r.expires?' · '+esc(jdate(r.expires,true)):'')+'</p>');
  $('#tn_cp').onclick=function(){copy($('#tn_cmd').textContent)};tunRefresh(true)}).catch(fail)}
function tunAgentDel(sid){var s=tunSrv(sid);if(!confirm(t('Remove the tunnel agent of this server from the controller? Its tunnels stop until it is installed again.')))return;
 api('DELETE','/api/tunnels/agents/'+encodeURIComponent(sid)).then(function(){toast(t('Done'));tunRefresh()}).catch(fail)}
// the controller's address, admin key and certificate pin (the key is never shown back)
function tunApi(){api('GET','/api/tunnel-api').then(function(c){
 modal(mhead(t('Tunnel controller'))+
  '<p class="muted" style="margin:0 0 8px">'+t('The program that makes and runs the tunnels. An empty address turns tunnels off here.')+'</p>'+
  (c.url?'<div class="'+(c.connected?'muted':'warnbox')+' ltr">'+(c.connected?t('Connected'):t('The tunnel controller does not answer')+(c.error?': '+esc(c.error):''))+'</div>':'')+
  tunIn('ta_url',t('Controller address'),c.url||'','https://tunnel.example.com:7443')+
  '<label class="f">'+t('Admin key')+'</label><input id="ta_key" type="password" class="ltr" autocomplete="off" placeholder="'+esc(c.key_set?t('Saved: empty keeps it'):'')+'">'+
  tunIn('ta_pin',t('Certificate pin'),c.pin||'','sha256 (kanki-tunnel pin)')+
  '<div class="g2" style="margin-top:12px"><button class="b2" onclick="closeModal()">'+t('Cancel')+'</button><button class="btn" id="ta_go">'+t('Save')+'</button></div>');
 $('#ta_go').onclick=function(){var b=this;b.disabled=true;
  api('PUT','/api/tunnel-api',{url:$('#ta_url').value.trim(),key:$('#ta_key').value.trim(),pin:$('#ta_pin').value.trim()}).then(function(){closeModal();toast(t('Saved'));tunRefresh()}).catch(function(e){b.disabled=false;fail(e)})}}).catch(fail)}

// ---- servers
