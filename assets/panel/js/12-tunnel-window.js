// ==================================================================== the windows of the tunnels
// The form of a tunnel, the servers' tunnel agents with their install command, and the controller itself.

// ---------------------------------------------------------------- the form (one for every kind: what does not fit the kind is hidden)
// what each tunnel is good for, from the lab and the field
var TSUIT={game:['Good for games','Good on lossy lines','Recommended when packets are lost'],kcp:['Good for games','Good on lossy lines'],faketcp:['Good for games','When UDP is cut or slowed'],hq:['Fast downloads','Hard to block'],h2:['Hard to block','Steady'],
 tcp:['Steady'],wss:['Hard to block','Steady'],'k:awg':['Good for games','Lightest, no extra bytes'],'k:fwd':['Good for games','Lightest, no extra bytes']};
// the choice of the address the other side connects to: [value, name, the address, can be chosen]
function viaChips(name,cur,opts){return opts.map(function(o){return '<label class="chk'+(o[3]?'':' dis')+'"><input type="radio" name="'+name+'" value="'+o[0]+'"'+(cur==o[0]?' checked':'')+(o[3]?'':' disabled')+'><span><b>'+t(o[1])+'</b>'+(o[2]?'<small>'+kTech(o[2])+'</small>':'')+'</span></label>'}).join('')}
function viaHint(tr,cdn){return t(!cdn?'This server has no CDN address: write one in Servers to use it here.':tr!='wss'?'Only the WSS transport goes through a CDN.':'A CDN passes only the ports 443, 2053, 2083, 2087, 2096 and 8443.')}
function tunPorts(v){return unN(v).split(/[\s,،]+/).filter(Boolean)}
// pre: what a new one starts with (the exit and the port a core's page asks a tunnel for)
function tunEdit(id,pre){if(!TN.d)return tunLoad().then(function(){tunEdit(id,pre)}).catch(fail);
 if(!TN.d.configured)return tunApi();
 var x=id?tunOf(id):null;if(id&&!x)return toast(t('Nothing found'),1);
 var sv=TN.d.servers||[],ir=sv.filter(function(s){return srvLoc(s)=='iran'})[0],ab=sv.filter(function(s){return srvLoc(s)!='iran'})[0];
 x=x||Object.assign({kind:'link',mode:'reverse',transport:'tcp',conns:4,enabled:true,entry:ir?ir.id:'',exit:ab?ab.id:'',tcp:[],udp:[],awg:{profile:'classic',keepalive:25,nat_exit:true}},pre);
 var aw=x.awg||{},fw=x.fwd||{mode:'nat'},auto=t('automatic'),target=t('Target on the exit'),here=t('Empty = the exit itself'),
  srvs=function(){return SRV_GROUPS.map(function(g){return [t(g[1]),sv.filter(function(s){return srvLoc(s)==g[0]}).map(function(s){var a=s.agent;return [s.id,s.name,{cc:s.cc,sub:!a||!a.enrolled?t('No tunnel agent'):!a.online?t('Disconnected'):''}]})]}).filter(function(g){return g[1].length})};
 modal(mhead(id?t('Edit tunnel'):t('New tunnel'),x.name||'',id?kBadge(t((TN_ST[x.state]||['',x.state])[1]),(TN_ST[x.state]||['r'])[0]):'')+
  '<div class="setf in">'+inField('tf_nm',t('Name'),{wide:1,val:x.name})+selField('tf_en',t('Entry (users connect here)'),x.entry,srvs())+selField('tf_ex',t('Exit (traffic leaves here)'),x.exit,srvs())+
   selField('tf_kd',t('Kind'),x.kind,[['link',t('Kanki link'),{sub:TN_TR.map(function(z){return z[1]}).join(' · ')}],['awg','AmneziaWG'],['fwd',t('Direct (kernel)'),{sub:'NAT · GRE'}]],{wide:1})+
   '<div data-k="fwd" class="wide setf in">'+selField('tf_fm',t('Kernel mode'),fw.mode,[['nat','NAT (iptables)'],['gre','GRE']],{wide:1})+'</div>'+
   '<div data-k="awg" class="wide setf in">'+inField('tf_ap',t('AmneziaWG port (UDP)'),{num:1,val:aw.port||'',ph:auto})+selField('tf_apr',t('Profile'),aw.profile||'classic',[['classic','Classic'],['heavy','Heavy'],['mimic','Mimic (awg-tools 1.5+)']])+
    inField('tf_amt','MTU',{num:1,val:aw.mtu||'',ph:auto})+inField('tf_aka',t('Keepalive (seconds)'),{num:1,val:aw.keepalive==null?25:aw.keepalive})+
    inField('tf_aft',t('TCP ports it carries'),{val:(aw.fwd_tcp||[]).join(', '),ph:'443, 8443:443'})+inField('tf_afu',t('UDP ports it carries'),{val:(aw.fwd_udp||[]).join(', '),ph:'51820'})+
    inField('tf_atg',target,{wide:1,val:aw.fwd_target,hint:here})+inField('tf_art',t('Networks routed through the link'),{val:(aw.routes||[]).join(', '),ph:'0.0.0.0/0'})+inField('tf_asr',t('Source networks sent into the link'),{val:(aw.src_routes||[]).join(', '),ph:'10.8.0.0/24'})+
    swField('tf_anx',t('NAT on the exit'),aw.nat_exit)+swField('tf_awr',t('Carry AmneziaWG inside a Kanki link'),aw.wrap)+
    '<div id="tf_awx" class="wide setf in">'+inField('tf_awp',t('Local wrapper port on the entry'),{num:1,wide:1,val:aw.wrap_port||'',ph:auto})+swField('tf_alk',t('Only this machine may use the wrapper (lockdown)'),aw.lockdown)+'</div>'+
    (id?swField('tf_ark',t('Make new keys'),false):'')+'</div>'+
   '<div data-k="link" class="wide setf in">'+selField('tf_tr',t('Transport'),x.transport||'tcp',TN_TR.map(function(z){return [z[0],z[1],{sub:t(z[2])}]}),{wide:1})+
    inField('tf_pt',t('Tunnel port'),{num:1,val:x.port||'',ph:auto})+inField('tf_cn',t('Parallel links'),{num:1,val:x.conns==null?4:x.conns})+
    selField('tf_md',t('Mode'),x.mode||'reverse',[['reverse',t('The exit connects to the entry'),{sub:t('Reverse: the usual one for a server in Iran')}],['direct',t('The entry connects to the exit'),{sub:t('Direct')}]],{wide:1})+'</div>'+
   '<div id="tf_suit" class="wide ktags"></div>'+
   '<fieldset class="wide via"><legend class="f">'+t('The address the other server connects to')+'</legend><div id="tf_via" class="kchips"></div><div id="tf_dlw"><input id="tf_dl" class="ltr" autocomplete="off" spellcheck="false" aria-label="'+esc(t('Another address'))+'" value="'+esc(x.dial||'')+'" placeholder="'+esc(t('Empty = the address the server reports from'))+'"></div><small class="hint" id="tf_vh"></small></fieldset>'+
   '<div data-k="ports" class="wide setf in">'+inField('tf_tcp',t('TCP ports it carries'),{val:(x.tcp||[]).join(', '),ph:'443, 8443:443'})+inField('tf_udp',t('UDP ports it carries'),{val:(x.udp||[]).join(', '),ph:'51820'})+inField('tf_tg',target,{wide:1,val:x.target,hint:here})+'</div>'+
   swField('tf_on',t('Tunnel on'),x.enabled!==false)+
   '<div class="wide">'+kFold(t('Advanced'),'<div class="setf in">'+inField('tf_bd',t('Listen address on the entry'),{wide:1,val:x.bind,ph:'127.0.0.1',hint:t('Empty = every address')})+
    '<div data-k="link" class="wide setf in">'+inField('tf_sn','SNI',{val:x.sni,ph:'www.example.com'})+inField('tf_hs','Host',{val:x.host})+inField('tf_ph',t('Path'),{val:x.path,ph:'/'})+inField('tf_fc','FEC',{val:x.fec,ph:'auto · off · 8:3'})+
    swField('tf_fr',t('Split the first packet (fragment)'),x.frag)+swField('tf_dp',t('Send every packet twice'),x.dup)+'</div></div>')+'</div></div>'+
  mfoot('tf_go',t(id?'Save changes':'Create tunnel')),'wide');
 var show=function(){var k=$('#tf_kd').value,wr=$('#tf_awr').checked;
  $$('#mbox [data-k]').forEach(function(el){var d=el.dataset.k;el.hidden=!(d==k||(d=='link'&&k=='awg'&&wr)||(d=='ports'&&k!='awg'))});
  $('#tf_awx').hidden=!wr;$('#tf_suit').innerHTML=(TSUIT[k=='link'?$('#tf_tr').value:'k:'+k]||[]).map(function(z){return kuTag(t(z))}).join('')};
 // the listening server's main address, its CDN address (a CDN passes only WSS), or one typed by hand
 var via=id?(x.via||'own'):'main',viaDraw=function(){var k=$('#tf_kd').value,ls=tunSrv(k!='fwd'&&$('#tf_md').value=='direct'?$('#tf_ex').value:$('#tf_en').value),cdnOk=k=='link'&&$('#tf_tr').value=='wss'&&!!ls.cdn;
  if(via=='cdn'&&!cdnOk)via='main';
  $('#tf_via').innerHTML=viaChips('tf_v',via,[['main','Main address',ls.main||ls.host||'',true],['cdn','CDN address',ls.cdn||'',cdnOk],['own','Another address','',true]]);
  $('#tf_dlw').hidden=via!='own';
  $('#tf_vh').textContent=viaHint(k=='link'?$('#tf_tr').value:'',ls.cdn)};
 $('#tf_via').onchange=function(e){via=e.target.value;viaDraw()};
 ['tf_kd','tf_awr','tf_tr'].forEach(function(i){$('#'+i).onchange=function(){show();viaDraw()}});['tf_en','tf_ex','tf_md'].forEach(function(i){$('#'+i).onchange=viaDraw});show();viaDraw();
 $('#tf_go').onclick=function(){var v=function(i){return $('#'+i).value.trim()},n=function(i){return parseInt(v(i),10)||0},on=function(i){return $('#'+i).checked},k=v('tf_kd'),go=this;
  var b={name:v('tf_nm'),entry:v('tf_en'),exit:v('tf_ex'),kind:k,mode:v('tf_md'),transport:v('tf_tr'),port:n('tf_pt'),conns:n('tf_cn'),
   tcp:k=='awg'?[]:tunPorts(v('tf_tcp')),udp:k=='awg'?[]:tunPorts(v('tf_udp')),target:k=='awg'?'':v('tf_tg'),
   sni:v('tf_sn'),host:v('tf_hs'),path:v('tf_ph'),dial:v('tf_dl'),bind:v('tf_bd'),fec:v('tf_fc'),frag:on('tf_fr'),dup:on('tf_dp'),enabled:on('tf_on')};
  if(via!='own')b.via=via;
  if(!b.name)return toast(t('Type a name'),1);
  if(b.entry==b.exit)return toast(t('Entry and exit must be two different servers'),1);
  if(k=='fwd'){b.fwd={mode:v('tf_fm')};b.mode='reverse';b.transport='';b.port=0;b.conns=0}
  if(k=='awg'){b.awg={port:n('tf_ap'),profile:v('tf_apr'),mtu:n('tf_amt'),keepalive:n('tf_aka'),wrap:on('tf_awr'),wrap_port:n('tf_awp'),lockdown:on('tf_alk'),
    nat_exit:on('tf_anx'),routes:tunPorts(v('tf_art')),src_routes:tunPorts(v('tf_asr')),fwd_tcp:tunPorts(v('tf_aft')),fwd_udp:tunPorts(v('tf_afu')),fwd_target:v('tf_atg')};
   if($('#tf_ark')&&on('tf_ark'))b.awg.regen_keys=true;
   if(!b.awg.wrap){b.transport='';b.port=0;b.conns=0}}
  go.disabled=true;
  api(id?'PUT':'POST',id?'/api/tunnels/'+encodeURIComponent(id):'/api/tunnels',b).then(function(){closeModal();toast(t('Saved'));return S.page=='tunnels'?tunRefresh(true):loadNodes()}).catch(function(e){go.disabled=false;fail(e)})}}

// ---------------------------------------------------------------- the agents: each server runs a kanki-tunnel agent enrolled on the controller
function tunAgentSt(a){return !a?['','Not installed']:!a.enrolled?['y','Waiting for the install command']:a.online?['g','Connected']:['r','Disconnected']}
// the agent of a server that was deleted, still named by tunnels: only the admin knows whether they may go
function tunStrays(d){return (d.strays||[]).map(function(x){return '<div class="warnbox row"><span>'+t('This server was deleted, but {n} tunnels still name it').replace('{n}',N(x.tunnels.length))+': <b><bdi>'+esc(x.name)+'</bdi></b> '+kTech(x.tunnels.join(', '))+'</span><button type="button" class="b2 sm bd" onclick="tunStrayDel(\''+jsa(x.id)+'\')">'+t('Delete them')+'</button></div>'}).join('')}
function tunStrayDel(id){kAsk(t('The agent and every tunnel that names it are deleted.'),t('Delete this agent and its tunnels?'),t('Delete'),1).then(function(ok){if(ok)return api('DELETE','/api/tunnels/agents/'+encodeURIComponent(id)).then(function(){toast(t('Done'));return tunRefresh(true)})}).catch(fail)}
function tunAgents(d){if(!d.configured)return '';var sv=(d.servers||[]).slice().sort(function(a,b){return (srvLoc(a)=='iran'?0:1)-(srvLoc(b)=='iran'?0:1)||String(a.name).localeCompare(String(b.name))});
 return kPanel(t('Tunnel agents'),sv.map(function(s){var a=s.agent,st=tunAgentSt(a),id=jsa(s.id);
  return '<div class="krow">'+flagOf(s.cc)+'<span class="krow-t"><b><bdi>'+esc(s.name)+'</bdi></b><small>'+[a&&a.version?kTech('v'+a.version):'',a&&a.seen_ip?kTech(a.seen_ip):'',a&&a.seen_at?agoS(a.seen_at):''].filter(Boolean).join(' · ')+'</small></span>'+kBadge(t(st[1]),st[0])+
   '<span class="krow-e"><button type="button" class="b2 sm" onclick="tunJoin(\''+id+'\')">'+ic('term',15)+'<span>'+t('Get the install command')+'</span></button>'+(a?'<button type="button" class="ib bd" aria-label="'+esc(t('Delete the tunnel agent')+' · '+s.name)+'" onclick="tunAgentDel(\''+id+'\')">'+ic('trash',16)+'</button>':'')+'</span></div>'}).join('')||kEmpty('nodes',t('No server yet')),
  {open:1,sub:t('The program on each server that keeps its tunnels up.')})}
function tunJoin(sid){var s=tunSrv(sid),go=function(){return api('POST','/api/tunnels/agents/'+encodeURIComponent(sid)+'/join').then(function(r){
  modal(mhead(t('Install command'),s.name)+'<p class="sub">'+t('Run this on the server, as root (Ubuntu / Debian)')+'</p><pre class="cmd ltr">'+esc(r.command||'')+'</pre><p class="hint">'+t('The command works once, until it expires.')+(r.expires?' · '+kTech(jdate(r.expires,true)):'')+'</p>'+mfoot('tn_cp',ic('copy',16)+' '+t('Copy the command'),{no:'Close'}));
  $('#tn_cp').onclick=function(){copy(r.command||'')};return tunRefresh(true)}).catch(fail)};
 if(!s.agent||!s.agent.enrolled)return go();
 kAsk(t('The agent of this server is installed already. A new command takes the place of the old one, which stops working.'),t('Make a new install command?'),t('Make the command'),0,{warn:1}).then(function(ok){if(ok)go()})}
function tunAgentDel(sid){var s=tunSrv(sid),n=((TN.d&&TN.d.tunnels)||[]).filter(function(x){return x.enabled&&(x.entry==sid||x.exit==sid)}).length;
 kAsk(n?t('{n} active tunnels of this server are cut at once and stay down until the agent is installed again.').replace('{n}',N(n)):t('The tunnels of this server work again only when the agent is installed again.'),t('Delete the tunnel agent of {s}?').replace('{s}',s.name),t('Delete the agent'),1,{tick:n?t('I know that these tunnels are cut'):''}).then(function(ok){
  if(ok)return api('DELETE','/api/tunnels/agents/'+encodeURIComponent(sid)).then(function(){toast(t('Done'));return tunRefresh(true)})}).catch(fail)}

// ---------------------------------------------------------------- the controller's address, admin key and certificate pin (the key is never shown back)
function tunApi(){api('GET','/api/tunnel-api').then(function(c){
 modal(mhead(t('Tunnel controller'),'',c.url?kBadge(t(c.connected?'Connected':'Disconnected'),c.connected?'g':'r'):kBadge(t('Not set')))+
  '<p class="sub">'+t('The program that makes and runs the tunnels. An empty address turns tunnels off here.')+'</p>'+(c.url&&!c.connected&&c.error?'<div class="warnbox">'+kTech(c.error)+'</div>':'')+
  '<div class="setf in">'+inField('ta_url',t('Controller address'),{wide:1,val:c.url,ph:'https://tunnel.example.com:7443'})+pwField('ta_key',t('Admin key'),{wide:1,ph:c.key_set?t('Saved: empty keeps it'):''})+inField('ta_pin',t('Certificate pin'),{wide:1,val:c.pin,ph:'sha256 (kanki-tunnel pin)'})+'</div>'+
  mfoot('ta_go',t('Save changes')));
 $('#ta_go').onclick=function(){var b=this;b.disabled=true;
  api('PUT','/api/tunnel-api',{url:$('#ta_url').value.trim(),key:$('#ta_key').value.trim(),pin:$('#ta_pin').value.trim()}).then(function(){closeModal();toast(t('Saved'));return tunRefresh(true)}).catch(function(e){b.disabled=false;fail(e)})}}).catch(fail)}
