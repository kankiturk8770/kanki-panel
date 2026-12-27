// ==================================================================== cores: the overview, and what every core's page shares
// «All cores» is the matrix: what runs on which server, its port, and a switch to turn it on or off there (a core that is
// not on a server yet is installed by its switch, alone). The details of a core on a server are on the core's own page.
var CORE4=[['wg','WireGuard','WG'],['awg','AmneziaWG','AWG'],['hy2','Hysteria2','Hy2'],['xray','Xray','Xray']];
function protoName(p){return (CORE4.filter(function(x){return x[0]==p})[0]||[p,p])[1]}
window.p_vpn=function(){
 $('#pg').innerHTML='<div class="ku">'+kuHead('cores',t('Cores'),t('What runs on each server. A switch installs a core that is not there yet, and stops one that is.'))+
  '<section class="pnl"><div id="cx">'+skel()+'</div></section>'+
  setForm('cs','Settings every core shares','',[['dns','text','DNS','Written in every config, comma separated.','1.1.1.1, 8.8.8.8'],
   ['mtu_budget','num','Largest packet on mobile data','Bytes; 1380 is safe on Iran\'s mobile networks.','1380'],
   ['mtu_auto','sw1','Automatic MTU','Each config gets the largest MTU that fits.'],
   ['mtu','num','MTU of every config','','1380',['mtu_auto','0']],
   ['conn_limit_on','sw1','Enforce the connection limit','No more devices than the user\'s limit.']],mtuLoad)+
  kFold(t('MTU of every config'),'<div id="mtu_rep">'+skel()+'</div>',{id:'mtu_d'})+'</div>';
 $('#mtu_d').ontoggle=function(){if(this.open)mtuLoad()};
 setFill(['cs']);cxLoad();autoRefresh(cxLoad)};
function cxLoad(){return api('GET','/api/servers').then(function(d){SV.d=d;cxDraw()}).catch(function(e){if(!SV.d)fail(e)})}
// a core on a server: {off, why: it cannot run there | on, c: colour, t: its state in a word, port, tail: the end of a failed install}
function cxState(s,c){var sw=((s.switches||{}).cores||{})[c]||{},n=s.node,i=(n&&n.info)||{},key={wg:'wireguard',awg:'amneziawg',hy2:'hysteria2'}[c],
  svc=(i.services||[]).filter(function(x){return x.key==key})[0],su=sw.setup||{},port=(s.ports||{})[c]||i[c+'_port']||'';
 if(!sw.can&&!sw.on)return {off:1,why:sw.why,c:'',t:t('Not available')};
 if(sw.on&&(su.state=='running'||(s.switches||{}).installing&&c!='xray'))return {on:1,c:'y',t:t('Installing…')};
 if(sw.on&&su.state=='failed')return {on:1,c:'r',t:t('Not installed'),tail:su.tail};
 if(!sw.on)return {on:0,c:'',t:t(c!='xray'&&sw.installed===false?'Not installed':'Off'),port:port};
 if(!srvUp(s))return {on:1,c:'r',t:t('No contact'),port:port};
 if(c=='xray')return {on:1,c:'g',t:t('Running'),n:(s.jobs||{}).xray||0};
 return {on:1,c:svc&&!svc.active?'r':'g',t:t(svc&&!svc.active?'Stopped':'Running'),port:port}}
// the same in the smallest space: while all is well, its port (Xray: how many inbounds)
function cxShort(x){return x.c!='g'?x.t:x.n!=null?N(x.n)+' '+t('inbounds'):x.port?kTech(x.port):x.t}
function cxDraw(){var el=$('#cx');if(!el||!SV.d)return;var l=(SV.d.servers||[]).slice().sort(srvOrder);
 if(!l.length){el.innerHTML=kEmpty('nodes',t('No server yet'));return}
 el.innerHTML='<table class="cx"><thead><tr><th scope="col">'+t('Server')+'</th>'+CORE4.map(function(c){return '<th scope="col"><a href="#'+c[0]+(c[0]=='xray'?'/status':'')+'" class="ltr" aria-label="'+c[1]+'"><span class="w">'+c[1]+'</span><span class="n">'+c[2]+'</span></a></th>'}).join('')+'</tr></thead><tbody>'+l.map(function(s){
  var cell=CORE4.map(function(c){var x=cxState(s,c[0]);
   if(x.off)return '<td class="no"><span title="'+esc(t(x.why||''))+'">—</span></td>';
   return '<td><label class="cxs"><span class="sw"><input type="checkbox" data-cx="'+c[0]+'" data-key="'+esc(s.key)+'"'+(x.on?' checked':'')+' aria-label="'+esc(c[1]+' · '+s.name)+'"><span></span></span><small class="c-'+x.c+'"'+(x.tail?' title="'+esc(x.tail)+'"':'')+'>'+cxShort(x)+'</small></label></td>'}).join('');
  return '<tr><th scope="row"><button type="button" class="cx-n" onclick="goServer(\''+jsa(s.key)+'\')">'+flagOf(s.cc)+'<b dir="auto">'+esc(s.name)+'</b></button></th>'+(isIr(s)?'<td colspan="4" class="cx-ir">'+t('Tunnels only')+'</td>':cell)+'</tr>'}).join('')+'</tbody></table>';
 el.onchange=function(e){var i=e.target.closest('[data-cx]');if(i)coreSwitch(i.dataset.key,i.dataset.cx,i.checked,i)}}
// one core of one server on or off; the server follows within seconds (an install takes a few minutes)
function coreSwitch(key,c,on,box){var s=srvFind(key)||{},st=((s.switches||{}).cores||{})[c]||{},inst=on&&(st.installed===false||!s.node&&c!='xray'),say=function(x){return t(x).replace('{c}',protoName(c)).replace('{s}',s.name||'')};
 kAsk(t(inst?'Only this core is installed; it takes a few minutes.':on?'It starts within a few seconds.':'Its users there lose the connection and its port closes; its settings stay.'),say(inst?'Install {c} on {s}?':on?'Turn {c} on for {s}?':'Turn {c} off on {s}?'),t(inst?'Install':on?'Turn on':'Turn off'),0,{warn:!on}).then(function(ok){if(!ok){box.checked=!on;return}
  var b={};b[c]=on;box.disabled=true;return api('POST','/api/servers/'+encodeURIComponent(key)+'/cores',b).then(function(){toast(t('Saved'));return loadNodes()}).then(function(){if(S.page=='vpn')cxDraw()}).catch(function(e){box.checked=!on;box.disabled=false;fail(e)})})}

// ---------------------------------------------------------------- the MTU each config gets
function mtuLoad(){if(!$('#mtu_rep')||!$('#mtu_d').open)return;return api('GET','/api/mtu').then(function(r){var box=$('#mtu_rep');if(!box)return;
 var row=function(name,core,way,x,mtu,bad){return '<tr><th scope="row"><bdi>'+esc(name)+'</bdi></th><td class="ltr">'+esc(core)+'</td><td>'+way+(x.limit?'<small>'+esc(x.limit)+'</small>':'')+'</td><td><b class="tech '+(x.fits?'':'c-r')+'">'+N(mtu)+'</b><small class="'+(x.fits?'':'c-r')+'">'+(x.fits?kTech(N(x.wire)+' / '+N(x.cap)):t(bad))+'</small></td></tr>'},
  l=(r.rows||[]).map(function(x){return row(x.node,protoName(x.core),t(x.via=='tunnel'?'Through a tunnel':'Direct'),x,r.auto?x.mtu:r.manual,'Tunnel too small')}).concat((r.xray_kcp||[]).map(function(x){return row(x.id,'Xray mKCP','—',x,x.mtu,'Bigger than the limit')}));
 box.innerHTML=(r.auto?'':'<div class="warnbox">'+t('Automatic MTU is off: every config gets the MTU written above.')+'</div>')+(l.length?'<table class="mtut"><thead><tr><th scope="col">'+t('Server')+'</th><th scope="col">'+t('Core')+'</th><th scope="col">'+t('Way')+'</th><th scope="col">'+t('Final MTU')+'</th></tr></thead><tbody>'+l.join('')+'</tbody></table>':kEmpty('cores',t('No server runs WireGuard or AmneziaWG yet.')))}).catch(fail)}

// ---------------------------------------------------------------- the parts of a core's page
// the head of a server's row: its flag and name, a line of facts, its state
function coreHead(s,sub,state){return flagOf(s.cc)+'<span class="krow-t"><b><bdi>'+esc(s.name)+'</bdi></b><small>'+[s.local?t('Panel server'):''].concat(sub).filter(Boolean).join(' · ')+'</small></span>'+state}
// a core for every user at once: apart from the settings, and never without a question
function coreAll(p){return kPanel(t('For every user'),kRow(t('Turn on for every user'),t('Every account gets it in its subscription.'),'<button type="button" class="b2 sm" onclick="coreAllSet(\''+p+'\',1)">'+t('Turn on')+'</button>')+
  kRow(t('Turn off for every user'),t('It leaves every subscription, and who is connected with it is cut off.'),'<button type="button" class="b2 sm bd" onclick="coreAllSet(\''+p+'\',0)">'+t('Turn off')+'</button>'),{open:1,sub:t('These two work at once; they are not part of the settings.')})}
function coreAllSet(p,on){kAsk(t(on?'Every account gets it in its subscription.':'It leaves every subscription, and who is connected with it is cut off.'),t(on?'Turn {c} on for every user?':'Turn {c} off for every user?').replace('{c}',protoName(p)),t(on?'Turn on':'Turn off'),!on).then(function(ok){if(!ok)return;toast(t('Checking…'),'i');
 return api('POST','/api/protocols/'+p+'/'+(on?'assign-all':'unassign-all')).then(function(r){toast(t('Done')+' · '+N(r.changed||0)+' '+t('users changed'));if(window.svcReload)svcReload()})}).catch(fail)}
// the way of a core on a server through a tunnel, as the panel found it: {on, host, via, port, net}; null = the core has no port there
function coreTun(core,s){var x=((s.tunnel||{}).ports||[]).filter(function(z){return z.core==core})[0];return x?{on:x.carried!==false,host:x.host,via:x.via,port:x.port,net:x.tcp?'TCP':'UDP'}:null}
// the id a server has as an end of a tunnel
function srvTunId(s){return s.local?'local':s.agent?s.agent.id:''}
// the Tunnel tab of a core: the address of each server, and the Iran address of its second config; nothing to type: the
// panel finds the tunnel that carries the port. Where there is none, one tap opens the form of a new one, filled in
function coreTunRows(core,list){if(!list.length)return kEmpty('nodes',t('No server yet'));
 return '<div class="ctn">'+list.map(function(s){var x=coreTun(core,s),on=x&&x.on,off=!cxState(s,core).on,n=s.node||{};
  return '<div class="ctn-r"><span class="ctn-n">'+flagOf(s.cc)+'<b><bdi>'+esc(s.name)+'</bdi></b></span><span class="ctn-a"><small>'+t('Direct address')+'</small>'+kTech(n.effective_endpoint||n.endpoint||srvIp(s))+'</span>'+
   '<span class="ctn-a"><small>'+t('Tunnel address in Iran')+'</small>'+(on?kTech(x.host+':'+x.via):'<span class="muted">'+(x?t('No tunnel carries')+' '+kTech(x.net+' '+x.port):t('No tunnel'))+'</span>')+'</span>'+
   '<span class="ctn-e">'+(on?kBadge(t('Through a tunnel'),'g'):off?kBadge(t('Off on this server')):'<button type="button" class="b2 sm" onclick="tunFor(\''+jsa(core)+'\',\''+jsa(s.key)+'\')">'+ic('plus',15)+'<span>'+t('Make a tunnel')+'</span></button>')+'</span></div>'}).join('')+'</div>'}
function tunFor(core,key){var s=srvFind(key);if(!s)return;var x=coreTun(core,s),pre={exit:srvTunId(s)};if(x)pre[x.net=='TCP'?'tcp':'udp']=[String(x.port)];tunEdit('',pre)}
function coreTunTab(core,list){return kPanel(t('Second config through the tunnel'),coreTunRows(core,list),{open:1,sub:t('Found by itself: the panel takes the Iran server of the tunnel that carries the port. There is nothing to choose here.'),act:'<a class="b2 sm" href="#tunnels">'+t('Tunnels')+' '+ic('ext',14)+'</a>'})}
