// ==================================================================== WireGuard, AmneziaWG, Hysteria2, and the servers of Xray
// One page for each core, all with the same tabs: its servers (a row opens what it has there), the second configs through
// a tunnel, and its settings. What belongs to the whole server is on the Servers page, its addresses in Settings.
var PV={wg:'Plain WireGuard on every VPN server. Inside Iran it works only through a tunnel.',
 awg:'WireGuard with obfuscated packets: passes most filters directly.',
 hy2:'QUIC-based, fast on lossy internet, with Salamander obfuscation.'};
var PVT={},PVO=null;
// the settings of each core of its own; what all of them share (DNS, MTU, the connection limit) is on the Cores page
var CSUB={wg:'Written in every WireGuard config; a file must be downloaded again after a change.',
 awg:'Written in every AmneziaWG config; older ones keep working.',
 hy2:'Sent to every server that runs Hysteria2. It restarts there for a moment when one of these changes.'};
var CSET={wg:[['wg_keepalive','num','Keepalive (seconds)','Keeps the connection open behind mobile networks; 0 = never sent.','25'],
  ['wg_tunnel_on','sw1','Plain WireGuard through the Iran tunnels','Off: no plain WireGuard config goes through the tunnels; AmneziaWG through them stays.']],
 awg:[['awg_keepalive','num','Keepalive (seconds)','Keeps the connection open behind mobile networks; 0 = never sent.','25'],
  ['awg_jc','num','Junk packets before the handshake (Jc)','Empty = as the server gives it. More of them hide the start better and slow it a little.','4'],
  ['awg_jmin','num','Smallest junk packet (Jmin)','Counts only together with Jmax, and must be smaller.','40'],
  ['awg_jmax','num','Largest junk packet (Jmax)','','70'],
  ['awg_sign','sel','The connection starts like','Real packets of that kind go out before the handshake (I1, I2), so the filter sees something it lets through.',[['','Opening a site (automatic)'],['quic','Opening a site, for older servers too'],['dns','Asking for the address of a site (DNS)'],['stun','A call (STUN)'],['own','My own (I1 to I5)'],['none','Nothing special']]],
  ['awg_sign_name','text','The site','Its name is written in these packets. Choose one that opens without a VPN.','www.google.com',['awg_sign',',quic,dns']],
  ['awg_i1','text','I1','Tags: <b 0x01ff> bytes, <r 16> random, <rd 4> digits, <rc 4> letters, <t> time.','<b 0xc300><r 16>',['awg_sign','own']],
  ['awg_i2','text','I2','','',['awg_sign','own']],['awg_i3','text','I3','','',['awg_sign','own']],['awg_i4','text','I4','','',['awg_sign','own']],['awg_i5','text','I5','','',['awg_sign','own']],
  ['awg_compat','sw','Compatibility mode','For old AmneziaWG apps: only what every one of them knows, and what the server cannot do without.'],
  ['','more','Timings (AmneziaWG 3)'],
  ['awg_padding','text','Padding of the content (ContentPaddingAddition)','Bytes, a number or a range.','0-40'],
  ['awg_rekey_after','text','New keys after (RekeyAfterTime)','Seconds, a number or a range.','120'],
  ['awg_rekey_timeout','text','Next try of a handshake after (RekeyTimeout)','Seconds, a number or a range.','5'],
  ['awg_reject_after','text','Keys end after (RejectAfterTime)','Seconds, a number or a range.','180'],
  ['awg_idle_timeout','text','Answer of an idle side after (KeepaliveTimeout)','Seconds, a number or a range.','10'],
  ['awg_attempts','text','Tries of a handshake (MaxHandshakeAttempts)','A number or a range.','18']],
 hy2:[['hy2_obfs_type','sel','Disguise of the packets','A change goes into every Hysteria2 link: subscriptions follow by themselves, a link pasted by hand must be taken again.',[['','Salamander'],['gecko','Gecko (newest apps only)'],['none','None: it looks like an HTTP/3 site']]],
  ['hy2_masq','text','The site a stranger sees','Whoever opens the server in a browser sees this site; empty = page not found.','https://www.example.com/',['hy2_obfs_type','none']],
  ['hy2_hop','text','Ports to hop over','UDP, from-to, below 32768. Helps where one port is slowed down; only straight to the server, and only in apps that can. Empty = off.','20000-30000'],
  ['hy2_idle','num','Close a silent connection after (seconds)','4 to 120','30'],
  ['hy2_udp_idle','num','Close a silent UDP flow after (seconds)','2 to 600. Longer helps games and calls, shorter saves memory.','60'],
  ['hy2_down','num','Download limit of one user (Mbit/s)','Empty or 0 = no limit',''],
  ['hy2_up','num','Upload limit of one user (Mbit/s)','Empty or 0 = no limit',''],
  ['hy2_ignore_bw','sw','Ignore the speed a client asks for','Every connection gets BBR, so one user cannot push the others aside.'],
  ['hy2_udp','sw1','Relay UDP','Games, calls and QUIC need it.'],
  ['','more','Congestion control and more'],
  ['hy2_cc','sel','Congestion control','',[['','BBR'],['reno','Reno']]],
  ['hy2_bbr','sel','Manner of BBR','Aggressive takes more of a crowded line, conservative less.',[['','Standard'],['conservative','Conservative'],['aggressive','Aggressive']],['hy2_cc','']],
  ['hy2_sniff','sw','Find sites by their name','The server looks up the name in the traffic itself; helps when a phone got a wrong address.']]};

function protoPage(p){var g='pv_'+p;KAcc.open[g]='';KAcc.draw[g]=function(){drawPv(p,true)};
 var k=corePage(p,'pv','shield2',protoName(p),t(PV[p]));if(!k)return;PVT[p]=k;
 var go=function(quiet){return Promise.all([srvLoad(true),api('GET','/api/overview').catch(function(e){console.warn(e);return null})]).then(function(r){PVO=r[1]||PVO;if(S.page==p)drawPv(p,!quiet)})};
 go(false);autoRefresh(function(){go(true)})}
['wg','awg','hy2'].forEach(function(p){window['p_'+p]=function(){protoPage(p)};
 window['tab_'+p]=function(sub){var k=ctabOf(sub);if(k!=sub){location.replace('#'+p+'/'+k);return}PVT[p]=k;coreTabsMark('pv',k);drawPv(p,true)}});
// after an action on a server its row here follows
window.svcReload=function(){if(S.page=='xray')return xrLoad(true);if(PV[S.page])drawPv(S.page,true)};
// the servers whose VPN is on; one that serves no user (only the panel, or only tunnels) has no row, and the numbers say so
function pvList(){return ((SV.d&&SV.d.servers)||[]).filter(function(s){return s.node&&s.node.enabled}).sort(srvOrder)}
function pvStats(p,list){var st=list.map(function(s){return cxState(s,p)}),on=st.filter(function(x){return x.on}).length,run=st.filter(function(x){return x.on&&x.c=='g'}).length,via=list.filter(function(s){var x=coreTun(p,s);return x&&x.on&&cxState(s,p).on}).length,
  no=(SV.d.servers||[]).filter(function(s){return s.node&&!s.node.enabled&&!isIr(s)}).map(function(s){return '<bdi>'+esc(s.name)+'</bdi>'}),ov=PVO||{},us=(ov.protocols||{})[p],tr=(ov.trial_protocols||{})[p]||0;
 return kuStats([[t('Active VPN servers'),kTech(N(run)+' / '+N(list.length)),run<on?'y':'',no.length?t('Without VPN')+': '+no.join('، '):on<list.length?N(list.length-on)+' '+t('off'):''],
  [t('Users with it'),us==null?'—':N(us+tr),'',us!=null&&tr?N(us)+' '+t('customers')+' + '+N(tr)+' '+t('trials'):''],[t('Through a tunnel'),kTech(N(via)+' / '+N(list.length))]])}
function drawPv(p,force){var g='pv_'+p,el=$('#pv'),tab=PVT[p]||'servers';if(!el||!SV.d)return;var list=pvList();
 if(tab=='settings'){if(!force)return;el.innerHTML=setForm('cs_'+p,protoName(p),CSUB[p],CSET[p]);return setFill(['cs_'+p])}
 if(tab=='tunnel'){el.innerHTML=(p=='wg'?'<div class="warnbox">'+t('Inside Iran, WireGuard reaches the users only through a tunnel.')+'</div>':'')+coreTunTab(p,list);return}
 if(!force&&accBusy(g)){$('#pv_st').innerHTML=pvStats(p,list);return}
 el.innerHTML='<div id="pv_st">'+pvStats(p,list)+'</div>'+kPanel(t('Servers'),list.length?'<div class="kxl">'+list.map(function(s){return pvRow(p,s)}).join('')+'</div>':kEmpty('nodes',t('No VPN server yet'),'','<a class="btn" href="#nodes">'+t('Add server')+'</a>'),{open:1})+coreAll(p);
 pvWire(p)}
function pvRow(p,s){var st=cxState(s,p),tn=coreTun(p,s),n=(s.node.users_by||{})[p];
 return accRow('pv_'+p,s.key,coreHead(s,[st.port?kTech('UDP '+st.port):'',st.on&&n!=null?N(n)+' '+t('users'):'',st.on&&tn&&tn.on?t('Through a tunnel'):''],kBadge(st.t,st.c)),function(){return pvBody(p,s,st,tn)})}
function pvBody(p,s,st,tn){var n=s.node,i=n.info||{},main=(s.tunnel||{}).main_via=='tunnel',cell=function(k,v){return '<div><small>'+t(k)+'</small><b>'+v+'</b></div>'};
 return kuSwitch(protoName(p)+' '+t('on this server'),st.on,"coreSwitch('"+jsa(s.key)+"','"+p+"',this.checked,this)",t('Off: stopped on this server, its port closed, no links for it'))+
  '<div class="us-info">'+cell('Users connect to',kCopy(n.effective_endpoint))+cell('Second config',tn&&tn.on?kCopy(tn.host+':'+tn.via):t(main?'The main configs go through Iran':'No tunnel carries this port'))+
   (p=='hy2'?cell('Certificate',i.hy2_insecure?t('self-signed'):kTech(i.hy2_sni||t('domain'))):'')+'</div>'+
  (p=='hy2'&&i.hy2_obfs?'<div class="setf in"><div class="wide"><label class="f" for="pv_ob">'+t('Obfuscation password')+'</label><span class="pwf"><input id="pv_ob" type="password" class="ltr" readonly value="'+esc(i.hy2_obfs)+'"><button type="button" class="ib" data-eye aria-label="'+esc(t('Show'))+'">'+ic('eye',16)+'</button></span><small class="hint">'+t('Made by the server; it is in every link already.')+'</small></div></div>':'')+
  (st.port?'<div class="setf in">'+inField('pv_p',t('UDP port'),{num:1,wide:1,val:st.port,hint:p=='hy2'?t('The links and subscriptions follow by themselves.'):t('After a port change the files must be downloaded again; links and the app follow by themselves.')})+'</div><p class="ferr" id="pv_pw" role="alert"></p>':'')+
  (p=='awg'&&(i.awg||[]).length?awgBox(s,i):'')+
  '<div class="kbtns end"><button type="button" class="b2" onclick="goServer(\''+jsa(s.key)+'\')">'+ic('nodes',16)+'<span>'+t('Settings of the server')+'</span></button>'+(s.local?'':'<button type="button" class="b2 bd" onclick="nAssign(\''+jsa(n.id)+'\',0)">'+ic('minus',16)+'<span>'+t('Remove this server from all users')+'</span></button>')+'</div>'}
// the port of the open row is saved with the bar every page saves with
function pvWire(p){var g='pv_'+p,s=srvFind(KAcc.open[g]),e=$('#pv_p');if(!s||!e)return saveOff();
 var again=function(){var b=accEl(g);if(b)delete b.dataset.dirty;drawPv(p,true)};
 e.oninput=function(){$('#pv_pw').textContent=srvPortClash(s.key,p,e.value)};
 saveBar({note:'The service restarts on the new port.',read:function(){return +unN(e.value)||0},undo:again,save:function(){var bad=srvPortClash(s.key,p,e.value),b={};if(bad){toast(bad,1);return false}
  b[p]=+unN(e.value);return api('POST','/api/servers/'+encodeURIComponent(s.key)+'/ports',b).then(function(){toast(t('Saved: the service restarts on the new port'));return srvLoad(true)}).then(again)}})}

// ---------------------------------------------------------------- the values the server and its users share
// A new set, or by hand. Every file made before a change is useless after it.
var AWGV={1:'AmneziaWG 1: the oldest apps too',2:'AmneziaWG 2: S3, S4 and ranges',3:'AmneziaWG 3.1: the strongest (AmneziaVPN 5 and newer)'},AWGN=3;
// Older AmneziaWG on the server: it updates itself (once a day at most), or now
function awgOld(s,i){var r=i.awg_renew,st=r&&r.state;if(!i.version||(+i.awg_level||0)>=AWGN||r===undefined)return '';
 return '<div class="warnbox"><p>'+t(st=='running'?'The AmneziaWG of this server is being updated…':'The AmneziaWG of this server is older than 3.1.')+'</p>'+(st=='failed'&&r.tail?'<p>'+kTech(String(r.tail).split('\n').pop())+'</p>':'')+'</div>'+
  (st=='running'?'':'<div class="kbtns"><button type="button" class="b2 on" onclick="awgRenew(\''+jsa(s.key)+'\')">'+ic('refresh',16)+'<span>'+t('Update AmneziaWG')+'</span></button></div>')}
function awgRenew(key){var s=srvFind(key)||{};
 kAsk(t('The AmneziaWG of this server stops for a moment; its users connect again by themselves.'),t('Update the AmneziaWG of {s}?').replace('{s}',s.name||''),t('Update')).then(function(ok){if(!ok)return;
  return api('POST','/api/servers/'+encodeURIComponent(key)+'/awg',{renew:true}).then(function(){toast(t('The update runs on the server; it takes a few minutes'));return srvLoad(true)}).then(function(){drawPv('awg',true)})}).catch(fail)}
function awgBox(s,i){var lv=+i.awg_level||0,opts=[];for(var g=1;g<=lv;g++)opts.push([g,t(AWGV[g])]);
 return '<div class="kgrp"><h4>'+t('Obfuscation')+'</h4>'+awgOld(s,i)+'<dl class="ktg">'+i.awg.map(function(x){return '<div><dt>'+esc(x[0])+'</dt><dd>'+esc(x[1])+'</dd></div>'}).join('')+'</dl>'+
  (lv?'<div class="setf in">'+selField('aw_g',t('Version of the new values'),lv,opts,{wide:1,hint:t('A server and its users share these: after a change every AmneziaWG file of this server must be downloaded again. Subscriptions and the app follow by themselves.')})+'</div>'+
   '<div class="kbtns"><button type="button" class="b2 wn" onclick="awgNew(\''+jsa(s.key)+'\')">'+ic('dice',16)+'<span>'+t('Make new values')+'</span></button><button type="button" class="b2" onclick="awgHand(\''+jsa(s.key)+'\')">'+ic('edit',15)+'<span>'+t('Write them by hand')+'</span></button></div>':'')+'</div>'}
function awgSend(key,b){var s=srvFind(key)||{};
 return kAsk(t('Every AmneziaWG file made for this server until now stops working and must be downloaded again.'),t('Change AmneziaWG on {s}?').replace('{s}',s.name||''),t('Change the values'),0,{warn:1}).then(function(ok){if(!ok)return false;
  toast(t('The server tries the new values…'),'i');return api('POST','/api/servers/'+encodeURIComponent(key)+'/awg',b).then(function(){toast(t('Saved'));return srvLoad(true)}).then(function(){var x=accEl('pv_awg');if(x)delete x.dataset.dirty;drawPv('awg',true);return true})})}
function awgNew(key){awgSend(key,{gen:+$('#aw_g').value}).catch(fail)}
function awgHand(key){var s=srvFind(key),i=s&&s.node&&s.node.info;if(!i)return;
 modal(mhead(t('Obfuscation'),s.name)+'<label class="f" for="aw_t">'+t('One value per line, Name = value')+'</label><textarea id="aw_t" class="ltr" rows="11" spellcheck="false">'+esc((i.awg||[]).map(function(x){return x[0]+' = '+x[1]}).join('\n'))+'</textarea>'+mfoot('aw_go',t('Save changes')));
 $('#aw_go').onclick=function(){var p={},go=this;$('#aw_t').value.split('\n').forEach(function(l){var i=l.indexOf('=');if(i>0)p[l.slice(0,i).trim()]=l.slice(i+1).trim()});go.disabled=true;
  awgSend(key,{params:p}).then(function(ok){if(ok)closeModal();else go.disabled=false}).catch(function(e){go.disabled=false;fail(e)})}}

// ---------------------------------------------------------------- Xray on each server: its health, version, SSL and address; its inbounds are on their own tab
function xrSrvList(d){return d.servers.map(function(x){return {x:x,s:xrSv(x.server)||{key:x.server,name:x.name||x.server,local:x.server=='local'}}}).sort(function(a,b){return srvOrder(a.s,b.s)})}
function xrServers(d){if(!d.servers.length)return kEmpty('nodes',t('No Xray server yet: add one in Servers'),'','<a class="btn" href="#vpn">'+t('Add Xray to a server')+'</a>');
 return '<div class="kxl">'+xrSrvList(d).map(function(r){var x=r.x,st=x.status||{},n=xrIbsOf(d,x.server).length;
  return accRow('xr',x.server,coreHead(r.s,[st.core?kTech(st.core):'',N(n)+' '+t('inbounds')],xrSrvBadge(x)),function(){return xrSrvBody(d,x)})}).join('')+'</div>'}
function xrIbsOf(d,sid){return d.inbounds.filter(function(i){return i.server==sid})}
function xrSrvBadge(x){return !x.status_at?kBadge(t('Waiting for the server…'),'y'):(x.status||{}).active?kBadge(t('Running'),'g'):kBadge(t('Not running'),'r')}
function xrSrvBody(d,x){var st=x.status||{},id=jsa(x.server),errs=[st.deploy_error,st.error,xrCertErr(x)].filter(Boolean),ibs=xrIbsOf(d,x.server),on=ibs.filter(function(i){return i.enabled}).length,cell=function(k,v){return '<div><small>'+t(k)+'</small><b>'+v+'</b></div>'},
  bt=function(js,icon,label,c){return '<button type="button" class="b2 '+(c||'')+'" onclick="'+js+'(\''+id+'\')">'+ic(icon,16)+'<span>'+t(label)+'</span></button>'};
 return (errs.length?'<div class="warnbox">'+errs.map(function(e){return '<p>'+kTech(e)+'</p>'}).join('')+'</div>':'')+
  '<div class="us-info">'+cell('Address',kCopy(x.effective||x.address))+cell('CDN address',x.cdn?kCopy(x.cdn):t('Not set'))+cell('Version',st.core?kTech('Xray '+st.core):'—')+cell('SSL',xrCertBadge(x))+cell('Inbounds',kTech(N(on)+' / '+N(ibs.length)))+cell('Online now',N((st.online||[]).length))+'</div>'+
  '<div class="kbtns">'+bt('xrIbGo','list','Manage the inbounds','on')+bt('xrSrvEdit','lock','Address and SSL')+bt('xrHealth','health','Health')+bt('xrPreview','braces','Config')+'</div>'+
  '<div class="kbtns end">'+bt('xrSrvDel','trash','Remove Xray from this server','bd')+'</div>'}
// the inbounds of one server, on their own tab
function xrIbGo(sid){XR.srv=sid;XR.q='';location.hash='#xray/inbounds'}
KAcc.draw.xr=function(){var c=$('#xr_srv');if(c&&XR.d)c.innerHTML=xrServers(XR.d)};
