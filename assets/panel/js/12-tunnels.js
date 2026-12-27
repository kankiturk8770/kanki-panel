// ==================================================================== tunnels
// The map, the tunnels, then the servers' tunnel agents. Tunnels live on the kanki-tunnel controller; the panel shows its
// copy (refreshed every few seconds) and passes the admin's changes on. One filter (TNV) drives the map and the list.
var TN={d:null},TNV=lsGet('kk_tmview')||'';
function tunLoad(){return api('GET','/api/tunnels').then(function(d){TN.d=d;return d})}
// servers in two groups, inside Iran and abroad (a server without a location counts as abroad)
var SRV_GROUPS=[['iran','Iran servers'],['abroad','Abroad servers']];
function srvLoc(s){return s.loc=='iran'?'iran':'abroad'}
function tunSrv(id){return ((TN.d&&TN.d.servers)||[]).filter(function(s){return s.id==id})[0]||{id:id,name:id}}
function tunOf(id){return ((TN.d&&TN.d.tunnels)||[]).filter(function(x){return x.id==id})[0]||null}
var TN_ST={up:['g','Connected'],partial:['y','Connecting…'],down:['r','Disconnected'],off:['','Off']};
function tunCol(s){return {up:'#3ddc97',partial:'#f5b942',off:'#8a8f98'}[s]||'#ff6b6b'}
// the transports of a kanki-tunnel link (the controller refuses any other): the one name each has everywhere, and what it is
var TN_TR=[['tcp','TCP','Plain TCP'],['wss','WSS','TLS, looks like a website; passes a CDN'],['kcp','KCP','UDP with fast repeats'],['hq','HQ-QUIC','Masked QUIC over UDP'],['h2','H2','HTTP/2 with TLS'],['game','Game-FEC','UDP that repairs lost packets'],['faketcp','FakeTCP','UDP that looks like TCP']];
function tunTr(k){return (TN_TR.filter(function(x){return x[0]==k})[0]||[k,k])[1]}
function tunShort(x){if(x.kind=='fwd')return x.fwd&&x.fwd.mode=='gre'?'GRE':'NAT';if(x.kind=='awg')return 'AWG'+(x.awg&&x.awg.wrap?'+'+tunTr(x.transport):'');
 return x.transport=='game'&&x.fec=='auto'?'Game-FEC Pro':tunTr(x.transport)||'?'}

// ---------------------------------------------------------------- the page
function pTunnels(){KAcc.open.tn='';KAcc.draw.tn=function(){var l=$('#tn_list');if(l&&TN.d)l.innerHTML=tunList(TN.d)};
 $('#pg').innerHTML='<div class="ku">'+kuHead('tunnel',t('Tunnels'),t('Encrypted links between your servers: users connect to the entry, traffic leaves from the exit'),
  '<button type="button" class="btn" onclick="tunEdit()">'+ic('plus',16)+'<span>'+t('New tunnel')+'</span></button><button type="button" class="b2 ico" onclick="tunMore(this)" aria-haspopup="menu" aria-label="'+esc(t('More'))+'" title="'+esc(t('More'))+'">'+ic('dots',18)+'</button>')+
  '<div id="tn_cfg"></div><div id="tn_kpi"></div><k-tabs class="ftabs" id="tn_f" role="tablist" aria-label="'+esc(t('Server'))+'"></k-tabs><section class="pnl tmapc" id="tn_map">'+skel()+'</section><div id="tn_list"></div><div id="tn_ag"></div></div>';
 $('#tn_f').onclick=function(e){var b=e.target.closest('[data-f]');if(b)tunView(b.dataset.f)};
 tunRefresh();S.timer=setInterval(function(){if(!uiBusy()&&document.visibilityState=='visible')tunRefresh(true)},refreshMs())}
function tunRefresh(quiet){return tunLoad().then(tunDraw).catch(function(e){if(quiet)return console.warn(e);var m=$('#tn_map');if(m&&!TN.d)m.innerHTML=kEmpty('warn',t('Could not load'),esc(t(e.message||'')));else fail(e)})}
function tunView(v){TNV=v;lsSet('kk_tmview',v);KAcc.open.tn='';if(TN.d)tunDraw(TN.d)}
function tunDraw(d){var m=$('#tn_map');if(!m)return;var sv=d.servers||[],tl=d.tunnels||[],bad=tl.filter(function(x){return x.state=='down'||x.state=='partial'}),
  on=function(id){return tl.filter(function(x){return x.entry==id||x.exit==id})},with_=sv.filter(function(s){return on(s.id).length}).sort(function(a,b){return (srvLoc(a)=='iran'?0:1)-(srvLoc(b)=='iran'?0:1)||String(a.name).localeCompare(String(b.name))});
 if(TNV&&(TNV=='!'?!bad.length:!with_.some(function(s){return s.id==TNV})))TNV='';
 var pick=TNV=='!'?bad:TNV?on(TNV):tl,rx=0,tx=0;tl.forEach(function(x){var s=x.entry_status||{};rx+=s.rx_bytes||0;tx+=s.tx_bytes||0});
 var live=tl.filter(function(x){return x.enabled}),up=live.filter(function(x){return x.state=='up'}).length,ag=sv.filter(function(s){return s.agent}),ao=ag.filter(function(s){return s.agent.online}).length;
 $('#tn_cfg').innerHTML=tunCfgNote(d)+tunStrays(d);
 $('#tn_kpi').innerHTML=tl.length?kuStats([[t('Connected tunnels'),kTech(N(up)+' / '+N(live.length)),live.length&&up==live.length?'g':'r'],[t('Connected agents'),kTech(N(ao)+' / '+N(ag.length)),ao==ag.length?'':'y'],[t('Through the tunnels'),'<span class="tech">↑ '+bytes(tx)+' · ↓ '+bytes(rx)+'</span>']]):'';
 var f=$('#tn_f'),tab=function(k,name,n){return '<button type="button" role="tab" data-f="'+esc(k)+'" class="'+(TNV==k?'on':'')+'" aria-selected="'+(TNV==k)+'">'+name+'<em>'+N(n)+'</em></button>'};
 f.hidden=with_.length<2;f.innerHTML=tab('',t('All tunnels'),tl.length)+(bad.length?tab('!',t('Need a look'),bad.length):'')+with_.map(function(s){return tab(s.id,flagOf(s.cc)+'<bdi>'+esc(s.name)+'</bdi>',on(s.id).length)}).join('');
 // the canvas is drawn again only when what it shows changed
 var sig=TNV+JSON.stringify([sv.map(function(s){return [s.id,s.name,s.online,s.local,s.loc]}),pick.map(function(x){return [x.id,x.entry,x.exit,x.state,x.transport,Math.round(((x.entry_status||{}).rtt_ms||0)/10)]})]);
 m.hidden=!tl.length;var html=tl.length?tunMap({servers:sv,tunnels:pick},TNV=='!'?'':TNV):'';if(m.dataset.sig!==sig||!m.querySelector('canvas')){m.dataset.sig=sig;m.innerHTML=html}
 if(!accBusy('tn'))$('#tn_list').innerHTML=tunList(d);$('#tn_ag').innerHTML=tunAgents(d)}
// the controller is not set, or the panel cannot reach it: say so above everything
function tunCfgNote(d){
 if(!d.configured)return '<div class="warnbox row"><span>'+t('Tunnels run on the kanki-tunnel controller. Set its address and key first.')+'</span><button type="button" class="b2 sm" onclick="tunApi()">'+t('Tunnel controller')+'</button></div>';
 if(d.error)return '<div class="warnbox">'+t('The tunnel controller does not answer')+': '+kTech(d.error)+(d.at?' · '+t('Last contact')+': '+ago(d.at):'')+'</div>';
 return ''}
function tunMore(b){kMenu(b,t('Tunnels'),[[t('Tunnel controller'),tunApi,'','settings'],[t('Update the panel and every agent'),function(){updateAll()},'','refresh']])}

// ---------------------------------------------------------------- the list
function tunList(d){var tl=d.tunnels||[],l=tl.filter(function(x){return !TNV||(TNV=='!'?x.state=='down'||x.state=='partial':x.entry==TNV||x.exit==TNV)});
 if(!tl.length)return d.configured?kPanel(t('Tunnels'),kEmpty('tunnel',t('No tunnel yet'),t('Add the entry server (for example in Iran), then make a tunnel to the panel server or another server.'),'<button type="button" class="btn" onclick="tunEdit()">'+t('Make the first tunnel')+'</button>'),{open:1}):'';
 var ir=tmIrCol(d.servers||[]),key=function(x){return (ir[x.entry]?'0':'1')+tunSrv(x.entry).name+'|'+tunSrv(x.exit).name+'|'+x.name};
 return '<div class="kxl">'+l.sort(function(a,b){return key(a).localeCompare(key(b))}).map(function(x){return tunRow(x,ir)}).join('')+'</div>'}
// the ports a tunnel carries as small chips: TCP and UDP apart, «443→8443» when the exit port differs;
// past six a «+N» (the opened card lists them all)
function tnPortList(x){var aw=x.kind=='awg'?(x.awg||{}):null,o={tcp:[],udp:[]},add=function(k,l){(l||[]).forEach(function(v){String(v).split(',').forEach(function(z){z=z.trim();if(z)o[k].push(z)})})};
 add('tcp',x.tcp);add('udp',x.udp);if(aw){add('tcp',aw.fwd_tcp);add('udp',aw.fwd_udp)}return o}
function tnPortChip(z){var p=String(z).split(':'),a=p[0].replace('-','–');return '<i>'+esc(a)+(p[1]&&p[1]!=p[0]?'<u>→</u>'+esc(p[1].replace('-','–')):'')+'</i>'}
function tnPorts(x,all){var o=tnPortList(x),h='';['tcp','udp'].forEach(function(k){var l=o[k];if(!l.length)return;var cut=all?l.length:Math.min(l.length,l.length>6?5:6);
  h+='<span class="tnpc tech"><em class="'+k+'">'+k.toUpperCase()+'</em>'+l.slice(0,cut).map(tnPortChip).join('')+(l.length>cut?'<i class="more">+'+N(l.length-cut)+'</i>':'')+'</span>'});
 return h?'<span class="tnps">'+h+'</span>':''}
// where it goes in and where it comes out, always in this order; the arrow follows the direction of the page
function tnRoute(x,ir){var end=function(word,id){var s=tunSrv(id);return '<span class="tn-e"><small>'+t(word)+'</small>'+flagOf(s.cc)+'<b'+(ir&&ir[id]?' style="--ec:'+ir[id]+'" class="ec"':'')+'><bdi>'+esc(s.name)+'</bdi></b></span>'};
 return '<div class="tn-flow">'+end('Entry',x.entry)+'<span class="tn-ar">'+ic('arrow',17)+'</span>'+end('Exit',x.exit)+'</div>'}
// one tunnel: its name and state, its switch and menu, the route, then transport, ping and ports
function tunRow(x,ir){var st=TN_ST[x.state]||['r',x.state],ms=(x.entry_status||{}).rtt_ms,pc=ms>=250?'r':ms>=120?'y':'g',name=x.name||tunSrv(x.entry).name+' → '+tunSrv(x.exit).name,id=jsa(x.id);
 return accRow('tn',x.id,'<span class="dot '+st[0]+'"></span><b class="ku-nm"><bdi>'+esc(name)+'</bdi></b>',function(){return tunBody(x)},'tnc'+(x.enabled?'':' off'),{
  acts:'<label class="sw"><input type="checkbox"'+(x.enabled?' checked':'')+' aria-label="'+esc(t('Tunnel on')+' · '+name)+'" onchange="tunOn(\''+id+'\',this)"><span></span></label><button type="button" class="ib" aria-haspopup="menu" aria-label="'+esc(t('More')+' · '+name)+'" onclick="tunMenu(\''+id+'\',this)">'+ic('dots',18)+'</button>',
  sub:tnRoute(x,ir)+'<div class="tn-tags">'+kBadge(t(st[1]),st[0])+'<span class="tn-p tech">'+esc(tunShort(x))+'</span>'+(x.state=='up'&&ms?'<span class="tn-ms '+pc+' tech" title="'+esc(t('Ping'))+'">'+N(ms)+' ms</span>':'')+tnPorts(x)+'</div>'})}
function tunMenu(id,b){kMenu(b,(tunOf(id)||{}).name||t('Tunnel'),[[t('Edit'),function(){tunEdit(id)},'','edit'],[t('Delete the tunnel'),function(){tunDel(id)},'danger','trash']])}
function tunBody(x){var es=x.entry_status||{},xx=x.exit_status||{},aw=x.kind=='awg'?(x.awg||{}):null,fw=x.kind=='fwd',w=(x.judged||{}).window,err=es.error?tunSrv(x.entry).name+': '+es.error:xx.error?tunSrv(x.exit).name+': '+xx.error:'',
  cell=function(k,v,c){return '<div><small>'+t(k)+'</small><b class="'+(c||'')+'">'+v+'</b></div>'},info=[cell('Transport',kTech(tunShort(x))),cell('Ping',es.rtt_ms?kTech(N(es.rtt_ms)+' ms'):'—')];
 // loss and jitter of the last minute, measured through the tunnel by the controller
 if(w&&w.n)info.push(cell('Loss',kTech(Math.round(w.loss*10)/10+'%'),w.loss>=3?'c-r':w.loss>0?'c-y':'c-g'),cell('Jitter',kTech(Math.round(w.jit*10)/10+' ms')));
 if(!fw)info.push(cell('Links',kTech(N(es.links||0)+' / '+N(es.want||x.conns||1))));
 info.push(cell('Traffic',kTech('↑ '+bytes(es.tx_bytes||0))+' '+kTech('↓ '+bytes(es.rx_bytes||0))));
 if(!fw)info.push(cell('Mode',t(x.mode=='direct'?'The entry connects to the exit':'The exit connects to the entry')),cell('Tunnel port',kTech(String(aw&&!aw.wrap?aw.port:x.port))),cell('Address',x.dial?kTech(x.dial):t('automatic')));
 var nets=aw?(aw.routes||[]).map(function(z){return '→ '+z}).concat((aw.src_routes||[]).map(function(z){return '← '+z})):[];if(nets.length)info.push(cell('Networks',kTech(nets.join('  '))));
 var ap=tnPorts(x,1);
 return (err&&x.state!='up'?'<div class="warnbox">'+kTech(err)+'</div>':'')+'<div class="us-info">'+info.join('')+'</div>'+(ap?'<div class="tn-allp"><small>'+t('Ports it carries')+'</small>'+ap+'</div>':'')+
  '<div class="kbtns"><button type="button" class="b2" onclick="tunEdit(\''+jsa(x.id)+'\')">'+ic('edit',15)+'<span>'+t('Edit')+'</span></button></div>'}
// a tunnel as the controller takes it back (its known fields only; keys and numbers stay on the controller)
var TN_AWG=['port','profile','mtu','keepalive','wrap','wrap_port','lockdown','nat_exit','routes','src_routes','fwd_tcp','fwd_udp','fwd_target'];
function tunInput(x){var b={};['name','entry','exit','kind','mode','transport','port','conns','tcp','udp','target','sni','host','path','dial','bind','frag','fec','dup','enabled'].forEach(function(k){if(x[k]!==undefined&&x[k]!==null)b[k]=x[k]});
 if(x.kind=='awg'&&x.awg){b.awg={};TN_AWG.forEach(function(k){if(x.awg[k]!==undefined)b.awg[k]=x.awg[k]})}
 if(x.kind=='fwd'&&x.fwd)b.fwd={mode:x.fwd.mode};return b}
function tunOn(id,box){var x=tunOf(id),on=box.checked;if(!x)return;
 var go=function(){var b=tunInput(x);b.enabled=on;box.disabled=true;return api('PUT','/api/tunnels/'+encodeURIComponent(id),b).then(function(){toast(t(on?'The tunnel is on':'The tunnel is off'))}).catch(function(e){box.checked=!on;fail(e)}).then(function(){box.disabled=false;return tunRefresh(true)})};
 if(on)go();else kAsk(t('The users connected through it are cut off until it is on again.'),t('Turn off the tunnel {n}?').replace('{n}',x.name||id),t('Turn off'),0,{warn:1}).then(function(ok){if(ok)go();else box.checked=true})}
function tunDel(id){var x=tunOf(id)||{};kAsk(t('It stops on both servers and its ports are closed in their firewalls. The users connected through it are cut off.'),t('Delete the tunnel {n}?').replace('{n}',x.name||id),t('Delete the tunnel'),1).then(function(ok){
 if(ok)return api('DELETE','/api/tunnels/'+encodeURIComponent(id)).then(function(){toast(t('Done'));return tunRefresh(true)})}).catch(fail)}
