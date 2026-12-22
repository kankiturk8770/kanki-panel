// ==================================================================== VPN services tabs
// VPN services: one tab per service (Xray, WireGuard, AmneziaWG, Hysteria2). Each tab
// lists the servers that run it (abroad and Iran apart); a row's arrow opens that service's settings
// on that server (one row at a time, closed on leaving the page or after saving).
// the tabs every core has (CLAUDE.md, design rules); a core with more adds its own
// (4.1) no page of its own for four numbers and two buttons: they head the list of servers
var CTABS=[['servers','Servers'],['tunnel','Tunnel'],['settings','Settings']];
function ctabOf(sub,tabs){tabs=tabs||CTABS;return tabs.some(function(x){return x[0]==sub})?sub:tabs[0][0]}
// a core page: the head, its tabs and the body (#<id>); an unknown tab opens the first one
function corePage(page,id,icon,title,desc,tabs,acts){tabs=tabs||CTABS;var k=ctabOf(S.sub,tabs);if(S.sub&&k!=S.sub){location.replace('#'+page+'/'+k);return ''}
 $('#pg').innerHTML='<div class="ku">'+kuHead(icon,title,desc,acts)+'<nav class="ptabs ku-tabs" id="'+id+'_tabs">'+kuTabs(page,tabs,k)+'</nav><div id="'+id+'">'+skel()+'</div></div>';return k}
function coreTabsMark(page,id,k,tabs){var el=$('#'+id+'_tabs');if(el)el.innerHTML=kuTabs(page,tabs||CTABS,k)}
// (3.58.1) a server that serves no user (an Iran relay, or the panel without VPN) is left off every core page
function srvRelay(s){return !!(s&&s.node&&!s.node.enabled)}
(function(){
'use strict';
var ACC=KAcc;

// ---------------------------------------------------------------- the tabs of VPN services
var P=PAGES;
[['wg','WireGuard','shield2'],['awg','AmneziaWG','shield2'],['hy2','Hysteria2','shield2']].forEach(function(x){if(!P.some(function(y){return y[0]==x[0]}))P.push(x)});

// leaving a page closes its open row

function fl(cc){return flagOf(cc)}
function isIr(s){return s.loc=='iran'||String(s.cc||'').toUpperCase()=='IR'}
function q(id){return encodeURIComponent(id)}
function boxes(g,list,row){var ab=list.filter(function(x){return !isIr(x)}),ir=list.filter(isIr);
 var box=function(kind,title,icon,rows){return rows.length?'<section class="kxbox '+kind+'"><div class="kxbox-h"><span class="kxbox-i">'+icon+'</span><b>'+t(title)+'</b><small>'+N(rows.length)+'</small></div><div class="kxl">'+rows.map(row).join('')+'</div></section>':''};
 return box('abroad','Abroad servers','🌍',ab)+box('iran','Iran servers',fl('IR'),ir)}
function srvByNode(nid){return ((SV.d&&SV.d.servers)||[]).filter(function(s){return s.node&&s.node.id==nid})[0]||null}
function agentOf(s){return s.local?'local':(s.agent?s.agent.id:'')}

// the servers a UDP port of a server comes in through (Iran → Turkey), from the tunnels the panel has
function routeVia(sid,port){var tl=((TN.d&&TN.d.tunnels)||[]).filter(function(x){return x.enabled!==false&&x.kind!='awg'}),names=[],cur=sid,p=+port,seen=[sid];
 if(!sid||!p)return null;
 for(var k=0;k<8;k++){var hit=null;tl.forEach(function(x){if(hit||x.exit!=cur||seen.indexOf(x.entry)>=0)return;
   (Array.isArray(x.udp)?x.udp:String(x.udp||'').split(',')).join(',').split(',').forEach(function(it){it=String(it).trim();if(!it||hit)return;var a=it,b=it;if(it.indexOf(':')>0){a=it.split(':')[0];b=it.split(':')[1]}
    if(+b==p&&/^\d+$/.test(a))hit={e:x.entry,p:+a}})});
  if(!hit)break;seen.push(hit.e);names.unshift(tunSrv(hit.e).name);cur=hit.e;p=hit.p}
 return names.length?{via:names,port:p}:null}
function viaLine(r,me){return r?'<span class="kxr-st g">'+t('Through a tunnel')+'</span> <span>'+r.via.map(esc).join(' → ')+' → '+esc(me)+'</span>'+(r.port?' · <span class="ltr">UDP '+N(r.port)+'</span>':''):''}

window.svcReload=function(){var f=ACC.draw['pv_'+S.page];if(f)f(true)};

// ---------------------------------------------------------------- WireGuard, AmneziaWG, Hysteria2
var PV={wg:{name:'WireGuard',svc:'wireguard',desc:'Plain WireGuard on every VPN server. Inside Iran it works only through a tunnel.'},
 awg:{name:'AmneziaWG',svc:'amneziawg',desc:'WireGuard with obfuscated packets: passes most filters directly.'},
 hy2:{name:'Hysteria2',svc:'hysteria2',desc:'QUIC-based, fast on lossy internet, with Salamander obfuscation.'}};
var PD={dir:null,ov:null};
// (4.0) the settings of each core of its own; what all of them share (DNS, MTU, the connection limit) is on the Cores page
var CSUB={wg:'Written in every WireGuard config; a file must be downloaded again after a change.',
 awg:'Written in every AmneziaWG config; older ones keep working.',
 hy2:'Sent to every server that runs Hysteria2. It restarts there for a moment when one of these changes.'};
var CSET={wg:[['wg_keepalive','num','Keepalive (seconds)','Keeps the connection open behind mobile networks; 0 = never sent.','25'],
  ['wg_tunnel_on','sw1','Plain WireGuard through the Iran tunnels','Off: no plain WireGuard config goes through the tunnels; AmneziaWG through them stays.']],
 awg:[['awg_keepalive','num','Keepalive (seconds)','Keeps the connection open behind mobile networks; 0 = never sent.','25'],
  ['awg_jc','num','Junk packets before the handshake (Jc)','Empty = as the server gives it. More of them hide the start better and slow it a little.','4'],
  ['awg_jmin','num','Smallest junk packet (Jmin)','Counts only together with Jmax, and must be smaller.','40'],
  ['awg_jmax','num','Largest junk packet (Jmax)','','70'],
  ['awg_sign','sel','The first packet looks like','Sent before the handshake. Needs an app that knows AmneziaWG 2.',[['','Nothing special'],['quic','A site over HTTP/3 (QUIC)'],['dns','A DNS question'],['stun','A call (STUN)'],['own','My own (I1 to I5)']]],
  ['awg_sign_name','text','Name in the DNS question','','www.google.com'],
  ['awg_compat','sw','Compatibility mode','For old AmneziaWG apps: only what every one of them knows, and what the server cannot do without.'],
  ['','more','Signature packets and timings (AmneziaWG 2 and 3)'],
  ['awg_i1','text','I1','Tags: <b 0x01ff> bytes, <r 16> random, <rd 4> digits, <rc 4> letters, <t> time.','<b 0xc300><r 16>'],
  ['awg_i2','text','I2','',''],['awg_i3','text','I3','',''],['awg_i4','text','I4','',''],['awg_i5','text','I5','',''],
  ['awg_padding','text','Padding of the content (ContentPaddingAddition)','Bytes, a number or a range. AmneziaWG 3.','0-40'],
  ['awg_rekey_after','text','New keys after (RekeyAfterTime)','Seconds, a number or a range. AmneziaWG 3.','120'],
  ['awg_rekey_timeout','text','Next try of a handshake after (RekeyTimeout)','Seconds, a number or a range. AmneziaWG 3.','5'],
  ['awg_reject_after','text','Keys end after (RejectAfterTime)','Seconds, a number or a range. AmneziaWG 3.','180'],
  ['awg_idle_timeout','text','Answer of an idle side after (KeepaliveTimeout)','Seconds, a number or a range. AmneziaWG 3.','10'],
  ['awg_attempts','text','Tries of a handshake (MaxHandshakeAttempts)','A number or a range. AmneziaWG 3.','18']],
 hy2:[['hy2_obfs_type','sel','Disguise of the packets','A change goes into every Hysteria2 link: subscriptions follow by themselves, a link pasted by hand must be taken again.',[['','Salamander'],['gecko','Gecko (newest apps only)'],['none','None: it looks like an HTTP/3 site']]],
  ['hy2_masq','text','The site a stranger sees','Without a disguise, whoever opens the server in a browser sees this site; empty = page not found.','https://www.example.com/'],
  ['hy2_hop','text','Ports to hop over','UDP, from-to, below 32768. Helps where one port is slowed down; only straight to the server, and only in apps that can. Empty = off.','20000-30000'],
  ['hy2_idle','num','Close a silent connection after (seconds)','4 to 120','30'],
  ['hy2_udp_idle','num','Close a silent UDP flow after (seconds)','2 to 600. Longer helps games and calls, shorter saves memory.','60'],
  ['hy2_down','num','Download limit of one user (Mbit/s)','Empty or 0 = no limit',''],
  ['hy2_up','num','Upload limit of one user (Mbit/s)','Empty or 0 = no limit',''],
  ['hy2_ignore_bw','sw','Ignore the speed a client asks for','Every connection gets BBR, so one user cannot push the others aside.'],
  ['hy2_udp','sw1','Relay UDP','Games, calls and QUIC need it.'],
  ['','more','Congestion control and more'],
  ['hy2_cc','sel','Congestion control','',[['','BBR'],['reno','Reno']]],
  ['hy2_bbr','sel','Manner of BBR','Aggressive takes more of a crowded line, conservative less.',[['','Standard'],['conservative','Conservative'],['aggressive','Aggressive']]],
  ['hy2_sniff','sw','Find sites by their name','The server looks up the name in the traffic itself; helps when a phone got a wrong address.']]};
// a core switched off on one server (Servers tab): stopped there, its port closed, no links
function pvOff(p,s){var n=s&&s.node,o=(SV.d&&SV.d.core_off)||{};return !!(n&&(o[n.id]||[]).indexOf(p)>=0)}
function pvState(p,s){var n=s.node,i=(n&&n.info)||{},sv=(i.services||[]).filter(function(x){return x.key==PV[p].svc})[0],port=(s.ports||{})[p]||i[p+'_port'];
 if(pvOff(p,s))return ['n',t('Off on this server'),port];if(!port&&!sv)return ['n',t('not installed'),port];if(!n.enabled)return ['n',t(s.local?'off':'relay'),port];
 if(!srvUp(s))return ['r',t('No contact'),port];if(sv&&!sv.active)return ['r',t('stopped'),port];return ['g',t('running'),port]}
var PVT={};
function protoPage(p){var g='pv_'+p;ACC.open[g]='';ACC.open['tn_'+p]='';
 var k=corePage(p,'pv','shield2',PV[p].name,t(PV[p].desc),null,'<button class="b2 sm" onclick="srvProtoAll(\''+p+'\',1)">'+t('On for all users')+'</button><button class="b2 sm" onclick="srvProtoAll(\''+p+'\',0)">'+t('Off for all users')+'</button>');if(!k)return;PVT[p]=k;
 var go=function(quiet){return Promise.all([srvLoad(true),api('GET','/api/overview').catch(function(){return null}),p=='awg'?api('GET','/api/servers/direct').catch(function(){return null}):null]).then(function(r){PD.ov=r[1]||PD.ov;if(r[2])PD.dir=r[2];if(S.page==p)drawPv(p,!quiet)})};
 ACC.draw[g]=function(){drawPv(p,true)};ACC.draw['tn_'+p]=function(){var c=$('#pv_tun');if(c)c.innerHTML=pvTunRows(p)};
 go(false);autoRefresh(function(){go(true)})}
['wg','awg','hy2'].forEach(function(p){window['tab_'+p]=function(sub){var k=ctabOf(sub);if(k!=sub){location.replace('#'+p+'/'+k);return}PVT[p]=k;coreTabsMark(p,'pv',k);drawPv(p,true)}});
function pvList(){return ((SV.d&&SV.d.servers)||[]).filter(function(s){return !!s.node&&!srvRelay(s)})}
function pvTunRows(p){return coreTunRows(p,'tn_'+p,pvList())}
function drawPv(p,force){var g='pv_'+p,el=$('#pv'),tab=PVT[p]||'servers';if(!el||!SV.d)return;
 var list=pvList(),run=list.filter(function(s){return pvState(p,s)[0]=='g'}).length,
  viaT=list.filter(function(s){return routeVia(agentOf(s),pvState(p,s)[2])||((s.tunnel||{}).ports||[]).some(function(z){return z.core==p})}).length,ov=PD.ov||{},users=((ov.protocols||{})[p]);
 var stats=kuStats([[t('Running servers'),N(run)+' / '+N(list.length),run<list.length?'y':''],[t('Users with it'),users==null?'—':N(users)],[t('Through a tunnel'),N(viaT)]]);
 if(tab=='tunnel'){if(!force&&accBusy('tn_'+p))return;
  el.innerHTML=(p=='wg'?'<div class="warnbox">'+t('WireGuard reaches users only through a tunnel: choose its Iran server below.')+'</div>':'')+
   kuGroup(t('Second config through the tunnel'),list.length,'','<p class="muted ku-note">'+t('Only for this core. Empty = the tunnel domain of the server (Servers page).')+'</p><div id="pv_tun">'+pvTunRows(p)+'</div>');return}
 if(tab=='settings'){if(!force)return;
  el.innerHTML=setForm('cs_'+p,PV[p].name,CSUB[p],CSET[p])+(p=='awg'?'<div id="pv_dir">'+skel()+'</div>':'');setFill(['cs_'+p]);
  if(p=='awg')dirDraw();return}
 if(!force&&accBusy(g)){if($('#pv_st'))$('#pv_st').innerHTML=stats;return}
 el.innerHTML='<div id="pv_st">'+stats+'</div>'+kuGroup(t('Servers'),list.length,'',list.length?boxes(g,list,function(s){return pvRow(p,s)}):'<p class="muted ku-empty">'+t('No VPN server yet')+' · <a href="#nodes">'+t('Add server')+'</a></p>')}

window.srvByNode=function(nid){return srvByNode(nid)};
function pvRow(p,s){var st=pvState(p,s),port=st[2];
 var head='<span class="dot '+(st[0]=='n'?'':st[0])+'"></span>'+fl(s.cc)+'<b>'+esc(s.name)+'</b>'+(s.local?'<span class="kxc-tag main">'+t('Panel server')+'</span>':'')+'<span class="sp"></span>'+
  '<span class="kxr-st '+st[0]+'">'+esc(st[1])+'</span>'+tunTag(p,s)+(port?'<small class="ltr">UDP '+N(port)+'</small>':'');
 return accRow('pv_'+p,s.key,head,function(){return pvBody(p,s)})}
// the row's tunnel badge: its configs point at an Iran entry, or it also has a copy through its tunnel domain
function tunTag(p,s){var tn=s.tunnel||{},has=(tn.ports||[]).some(function(z){return z.core==p});
 return tn.main_via=='tunnel'?'<span class="kxr-st g">'+t('tunnel')+'</span>':has?'<span class="kxr-st g">+ '+t('tunnel')+'</span>':''}
function pvBody(p,s){var n=s.node,i=n.info||{},st=pvState(p,s),port=st[2],k=s.key,ni=n.id,r=routeVia(agentOf(s),port);
 var h=kuSwitch(PV[p].name+' '+t('on this server'),!pvOff(p,s),"coreSwitch('"+jsa(k)+"','"+jsa(p)+"',this.checked,this)",t('Off: stopped on this server, its port closed, no links for it'))+
  '<div class="kxr-line"><span><b>'+esc(st[1])+'</b></span>'+(n.enabled?'<span>·</span><span>'+N(n.users||0)+' '+t('users')+'</span>':'')+
  '<span>·</span><span>'+t('Users connect to')+': <b class="ltr">'+esc(n.effective_endpoint||'—')+'</b> <a href="#nodes" style="font-size:12px">'+t('change in Servers')+'</a></span></div>'+
  '<div class="kxr-line">'+(r?viaLine(r,s.name):'<span>'+t('No tunnel carries this port: users connect to the server directly')+'</span>')+'</div>';
 if(port||st[0]!='n')h+='<div class="kxr-sec">'+t('UDP port')+'</div><div class="kxm-row"><div><input id="pv_p" class="ltr" inputmode="numeric" value="'+esc(String(port||''))+'"></div><button class="btn sm" id="pv_ps">'+t('Save port')+'</button></div><div class="kxm-warn" id="pv_pw"></div>'+
  (p!='hy2'?'<p class="muted" style="font-size:12px;margin:2px">'+t("After a port change the files must be downloaded again; links and the app follow by themselves.")+'</p>':'');
 if(p=='awg'&&(i.awg||[]).length)h+=awgBox(s,i);
 if(p=='awg'){var d=((PD.dir&&PD.dir.servers)||[]).filter(function(x){return x.node==n.id})[0];
  if(d)h+='<div class="kxr-sec">'+t('Direct name')+'</div><div class="kxr-line"><b class="ltr">'+esc(d.host||'—')+'</b><span>·</span><span>'+t('Point it at')+' <b class="ltr">'+esc(d.ip||'—')+'</b></span><span>·</span><span>'+dirSt(d)+'</span></div>'}
 if(p=='hy2')h+='<div class="kxr-sec">'+t('Obfuscation')+'</div><div class="kxr-line"><span>'+t('Obfuscation password')+': <b class="ltr" id="pv_ob" data-v="'+esc(i.hy2_obfs||'')+'">'+(i.hy2_obfs?'••••••••':'—')+'</b>'+(i.hy2_obfs?' <a href="javascript:void 0" onclick="var e=$(\'#pv_ob\');e.textContent=e.dataset.v">👁</a>':'')+'</span>'+
  '<span>·</span><span>'+t('Certificate')+': <b class="ltr">'+(i.hy2_insecure?t('self-signed'):esc(i.hy2_sni||t('domain')))+'</b></span></div>';
 h+='<div class="kxacts"><button class="b2 sm" onclick="nAct(\''+jsa(ni)+'\',\'repair\')">↻ '+t('Restart VPN services')+'</button><button class="b2 sm" onclick="nAct(\''+jsa(ni)+'\',\'sync\')">⇄ '+t('Sync')+'</button><button class="b2 sm" onclick="nHealth(\''+jsa(ni)+'\')">♡ '+t('Health')+'</button>'+
  '<button class="b2 sm okb" onclick="nAssign(\''+jsa(ni)+'\',1)">'+t('Add this server to all users')+'</button>'+(s.local?'':'<button class="b2 sm" onclick="nAssign(\''+jsa(ni)+'\',0)">'+t('Remove this server from all users')+'</button>')+'</div>';
 setTimeout(function(){var el=$('#pv_p'),w=$('#pv_pw'),b=$('#pv_ps');if(!el)return;var f=function(){var m=srvPortClash(s.key,p,el.value);w.textContent=m;b.disabled=!!m};el.oninput=f;f();
  b.onclick=function(){srvSavePort(s.key,p,el.value,function(){accClose('pv_'+p)})}},0);
 return h}
// the values the server and its users share: a new set, or by hand. Every file made before a change is useless after it
var AWGV={1:'AmneziaWG 1: every app',2:'AmneziaWG 2: S3, S4 and ranges',3:'AmneziaWG 3: hidden headers too'};
function awgBox(s,i){var lv=+i.awg_level||0,opts='';for(var g=1;g<=lv;g++)opts+='<option value="'+g+'"'+(g==Math.min(lv,2)?' selected':'')+'>'+esc(t(AWGV[g]))+'</option>';
 return '<div class="kxr-sec">'+t('Obfuscation')+'</div><div class="kxp-ports">'+i.awg.map(function(x){return '<span class="ltr">'+esc(x[0])+' '+esc(x[1])+'</span>'}).join('')+'</div>'+
  (lv?'<div class="kxm-row"><div><select id="aw_g" aria-label="'+esc(t('Obfuscation'))+'">'+opts+'</select></div><button type="button" class="btn sm" onclick="awgNew(\''+jsa(s.key)+'\')">'+t('New values')+'</button><button type="button" class="b2 sm" onclick="var e=$(\'#aw_h\');e.hidden=!e.hidden">'+t('By hand')+'</button></div>'+
   '<div id="aw_h" hidden><textarea id="aw_t" class="ltr" rows="8" spellcheck="false" aria-label="'+esc(t('By hand'))+'">'+esc(i.awg.map(function(x){return x[0]+' = '+x[1]}).join('\n'))+'</textarea><div class="setf-a"><button type="button" class="btn sm" onclick="awgHand(\''+jsa(s.key)+'\')">'+t('Save these values')+'</button></div></div>'+
   '<p class="muted" style="font-size:12px;margin:2px">'+t('A server and its users share these: after a change every AmneziaWG file of this server must be downloaded again. Subscriptions and the app follow by themselves.')+'</p>':'')}
function awgSend(key,b){var s=((SV.d&&SV.d.servers)||[]).filter(function(x){return x.key==key})[0]||{};
 return kAsk(t('Change AmneziaWG on {s}? Every AmneziaWG file made for this server until now stops working.').replace('{s}',s.name||''),'AmneziaWG').then(function(ok){if(!ok)return;
  toast(t('The server tries the new values…'));return api('POST','/api/servers/'+encodeURIComponent(key)+'/awg',b).then(function(){toast(t('Saved'));return srvLoad(true)}).then(function(){drawPv('awg',true)}).catch(fail)})}
window.awgNew=function(key){awgSend(key,{gen:+$('#aw_g').value})};
window.awgHand=function(key){var p={};$('#aw_t').value.split('\n').forEach(function(l){var i=l.indexOf('=');if(i>0)p[l.slice(0,i).trim()]=l.slice(i+1).trim()});awgSend(key,{params:p})};
function dirSt(r){return !r.host?'<span class="muted">'+t('Country not known yet')+'</span>':r.ok?'✅ '+t('Points at this server'):((r.points_to||[]).length?'⚠️ '+t('Points elsewhere')+' <span class="ltr muted">'+esc(r.points_to.join(', '))+'</span>':'⚪ '+t('Not set yet'))}
function dirDraw(){var el=$('#pv_dir'),d=PD.dir;if(!el||!d)return;
 el.innerHTML=kuGroup(t('Direct domains'),(d.servers||[]).length,'<button class="b2 sm" onclick="svcDirBase()">'+t('Change the base domain')+'</button>',
  '<p class="muted ku-note">'+t("Point each name at its server's IP (A record, no proxy). Until then the app gets the IP.")+' *.<span class="ltr">'+esc(d.base||'—')+'</span></p>'+
  (d.servers||[]).map(function(r){return kuItem({dot:r.ok?'g':r.host?'y':'',flag:fl(r.cc),name:esc(r.name),tags:'<span class="ku-tag">'+dirSt(r)+'</span>'+kuTag(t(r.via=='direct'?'Direct':'Tunnel')),
   addr:'<b>'+esc(r.host||'—')+'</b> → '+esc(r.ip||'—')})}).join(''))}
window.svcDirBase=function(){var v=prompt(t('Base domain for the direct names (like example.com); empty = the panel domain without its first part'),(PD.dir&&PD.dir.base)||'');if(v===null)return;
 api('PUT','/api/servers/direct',{base:v.trim()}).then(function(d){PD.dir=d;dirDraw();drawPv('awg',true)}).catch(fail)};
window.p_wg=function(){protoPage('wg')};window.p_awg=function(){protoPage('awg')};window.p_hy2=function(){protoPage('hy2')};

// ---------------------------------------------------------------- Xray: a row per server with its inbounds
 window.xrServers=function(d){if(!d.servers.length)return '<p class="muted">'+t('No Xray server yet: add one in Servers')+'</p>';
  var list=d.servers.map(function(x){var s=((SV.d&&SV.d.servers)||[]).filter(function(z){return agentOf(z)==x.server})[0]||{};return {x:x,key:x.server,name:x.name||x.server,cc:s.cc,loc:s.loc}});
  return boxes('xr',list,function(r){return xrRow(d,r)})};
 function xrRow(d,r){var x=r.x,st=x.status||{},on=st.active,n=d.inbounds.filter(function(i){return i.server==x.server}).length;
  var head='<span class="dot '+(on?'g':'r')+'"></span>'+fl(r.cc)+'<b>'+esc(r.name)+'</b>'+(x.server=='local'?'<span class="kxc-tag main">'+t('Panel server')+'</span>':'')+'<span class="sp"></span>'+
   '<span class="kxr-st '+(on?'g':'r')+'">'+(x.status_at?(on?t('Running'):t('Not running')):t('Waiting for the server…'))+'</span><small>'+N(n)+' '+t('inbounds')+'</small>';
  return accRow('xr',x.server,head,function(){return xrBody(d,r)})}
 function xrBody(d,r){var x=r.x,st=x.status||{},sid=x.server,errs=[st.deploy_error,st.error].filter(Boolean),ibs=d.inbounds.filter(function(i){return i.server==x.server});
  return '<div class="kxr-line"><span class="ltr">'+esc(x.effective||'?')+'</span>'+(st.core?'<span>·</span><span>Xray '+esc(st.core)+'</span>':'')+'<span>'+xrCertChip(x)+'</span>'+(x.cdn?'<span class="chipx g ltr">☁️ '+esc(x.cdn)+'</span>':'')+'</div>'+
   (errs.length?'<div class="warnbox ltr" style="margin:6px 0 0">'+errs.map(esc).join('<br>')+'</div>':'')+
   (xrCertErr(x)?'<div class="warnbox ltr" style="margin:6px 0 0">'+esc(xrCertErr(x))+'</div>':'')+
   '<div class="kxr-sec">'+t('Inbounds')+'</div>'+(ibs.length?ibs.map(function(ib){return '<div style="cursor:pointer" onclick="xrInbound(\''+jsa(ib.id)+'\')">'+xrMiniRow(ib)+'</div>'}).join(''):'<p class="muted" style="margin:4px">'+t('No inbound on this server yet')+'</p>')+
   '<div class="kxacts"><button class="b2 sm" onclick="xrSrvEdit(\''+jsa(sid)+'\')">'+ic('edit',13)+' '+t('Address and SSL')+'</button>'+
   '<button class="b2 sm" onclick="xrPreview(\''+jsa(sid)+'\')">{ } '+t('Config')+'</button><button class="b2 sm" onclick="srvRepair(\'xray\',\''+jsa(sid)+'\')">↻ '+t('Repair')+'</button><button class="b2 sm" onclick="srvHealth(\'xray\',\''+jsa(sid)+'\')">♡ '+t('Health')+'</button>'+
   '</div><div class="ku-danger"><button class="b2 sm bd" onclick="xrSrvDel(\''+jsa(sid)+'\')">'+ic('trash',13)+' '+t('Remove Xray from this server')+'</button></div>'}
 ACC.draw.xr=function(){var c=$('#xr_srv');if(c&&XR.d)c.innerHTML=xrServers(XR.d)};
 })();

