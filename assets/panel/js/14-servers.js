// ==================================================================== Servers
// Servers: two boxes (abroad, Iran) of compact rows; a row's arrow opens all of that server's settings
// (one at a time). The panel runs on one server; every other server is added with ONE command that
// installs everything (VPN, tunnels, Xray), and what it runs is switched on here.
(function(){
'use strict';

var SV={d:null,wait:null,tab:{},reg:(function(){return lsGet('kk_reg')||'all'})(),fwOpen:false};
window.SV=SV;

// ---------------------------------------------------------------- look

function fl(cc){return flagOf(cc)}
function isIr(s){return s.loc=='iran'||String(s.cc||'').toUpperCase()=='IR'}
function q(id){return encodeURIComponent(id)}

// ---------------------------------------------------------------- one row open at a time (Servers, VPN services)
// A list of rows: the arrow of a row opens it and closes the one open before it. Leaving the page, or
// saving what is in it, closes it. Only the open row's body is drawn; a refresh leaves a row alone
// while something is being typed in it.
var ACC={open:{},draw:{},anim:''};
window.KAcc=ACC;
window.accRow=function(g,key,head,body,cls){var op=ACC.open[g]==key,an=op&&ACC.anim==g+'|'+key;
 return '<div class="kxr'+(op?' open':'')+(cls?' '+cls:'')+'" data-acc="'+esc(g)+'" data-key="'+esc(key)+'">'+
  '<button type="button" class="kxr-h" onclick="accToggle(\''+jsa(g)+'\',\''+jsa(key)+'\')" aria-expanded="'+op+'"><span class="kxr-arr">'+ic('chev',16)+'</span>'+head+'</button>'+
  (op?'<div class="kxr-b'+(an?' anim':'')+'"><div class="kxr-in">'+body()+'</div></div>':'')+'</div>'};
function accEl(g){return document.querySelector('.kxr.open[data-acc="'+g+'"] .kxr-b')}
window.accToggle=function(g,key){var cur=ACC.open[g]||'',next=cur==key?'':key,old=accEl(g);
 var go=function(){ACC.open[g]=next;ACC.anim=next?g+'|'+next:'';if(ACC.draw[g])ACC.draw[g](true);ACC.anim='';
  var b=accEl(g);if(!b||!b.classList.contains('anim'))return;var h=b.scrollHeight;b.style.height='0px';b.classList.add('shut');b.offsetHeight;
  b.style.height=h+'px';b.classList.remove('shut');setTimeout(function(){b.style.height='';b.classList.remove('anim')},220);
  var r=b.parentNode.getBoundingClientRect();if(r.bottom>window.innerHeight-70)try{b.parentNode.scrollIntoView({block:'nearest',behavior:'smooth'})}catch(e){}};
 if(old){old.style.height=old.scrollHeight+'px';old.offsetHeight;old.classList.add('shut');old.style.height='0px';setTimeout(go,180)}else go()};
window.accClose=function(g){if(ACC.open[g])accToggle(g,ACC.open[g])};
// something typed (or focused) in the open row of group g: a refresh does not redraw it
window.accBusy=function(g){var b=accEl(g);if(!b)return false;return !!(b.dataset.dirty||(document.activeElement&&b.contains(document.activeElement)&&/INPUT|TEXTAREA|SELECT/.test(document.activeElement.tagName)))};
document.addEventListener('input',function(e){var b=e.target&&e.target.closest&&e.target.closest('.kxr-b,#srvm');if(b)b.dataset.dirty='1'});
document.addEventListener('keydown',function(e){if(e.key!='Escape'||($('#modal')&&$('#modal').classList.contains('on')))return;Object.keys(ACC.open).forEach(function(g){if(ACC.open[g])accClose(g)})});

// ---------------------------------------------------------------- data
function load(quiet){
 return Promise.all([api('GET','/api/servers'),api('GET','/api/nodes').catch(function(){return null}),api('GET','/api/tunnels').catch(function(){return null})]).then(function(r){
  SV.d=r[0];if(r[1])S.nodes=r[1];if(r[2])TN.d=r[2];
  if(S.page=='nodes')draw(!quiet);waitTick();return SV.d}).catch(function(e){if(!quiet)fail(e)})}

window.srvLoad=load;

// ---------------------------------------------------------------- page
window.pNodes=function(){ACC.open.srv='';
 $('#pg').innerHTML='<div class="ku">'+kuHead('nodes',t('Servers'),t('Each server is added with one command and gets only the cores you choose.'),
  '<button class="btn" onclick="srvAdd()">'+ic('plus',15)+' '+t('Add server')+'</button>')+
  '<div id="svp_sum">'+kuStats([[t('Online'),'—'],[t('Needs a look'),'—'],[t('Not connected'),'—'],[t('Update ready'),'—']])+'</div>'+
  '<div id="svp_clash"></div><div id="svp_g">'+skel()+'</div></div>';
 load().then(function(){var k=S.openSrv;S.openSrv='';if(k&&find(k))srvOpen(k)});autoRefresh(function(){load(true)})};
ACC.draw.srv=function(){draw(true)};

function draw(force){var g=$('#svp_g');if(!g||!SV.d)return;
 var cl=SV.d.clashes||[];
 $('#svp_clash').innerHTML=cl.length?'<div class="kxp-clash"><div><b>⚠ '+t('Port clash')+'</b><br>'+cl.map(function(c){return 'UDP <b class="ltr">'+N(c.port)+'</b> '+t('is used by')+' '+c.users.map(function(u){return esc(u.name)+' ('+protoName(u.proto)+')'}).join('، ')}).join('<br>')+
  '<p class="muted" style="margin:6px 0 0">'+t('One tunnel entry cannot carry the same port to two servers. Fix moves the later server to a free port; tunnels that carry the old port follow.')+'</p></div><button class="btn" onclick="srvFixPorts()">'+t('Fix ports')+'</button></div>':'';
 var list=(SV.d.servers||[]).slice(),by=function(x,y){return (y.local?1:0)-(x.local?1:0)||String(x.name).localeCompare(String(y.name))};
 var ab=list.filter(function(x){return !isIr(x)}).sort(by),ir=list.filter(isIr).sort(by);
 g.innerHTML=srvBox('abroad','Abroad servers','🌍',ab)+srvBox('iran','Iran servers',fl('IR'),ir);
 // the numbers on top: every server once
 var cnt={all:list.length,ok:0,warn:0,off:0,upd:0};list.forEach(function(x){var n=x.node,on=online(x),h=n?nHealthOf(n):null;
  if(!on)cnt.off++;else if(h&&h.c!='g')cnt.warn++;else cnt.ok++;if(x.agent&&x.agent.can_update)cnt.upd++});
 var sm=$('#svp_sum');if(sm)sm.innerHTML=kuStats([[t('Online'),N(cnt.all-cnt.off)+' / '+N(cnt.all),cnt.off?'':'g'],[t('Needs a look'),N(cnt.warn),cnt.warn?'y':''],[t('Not connected'),N(cnt.off),cnt.off?'r':''],[t('Update ready'),N(cnt.upd),cnt.upd?'y':'']]);
 // the server open in its window follows the new data (unless something is being typed there)
 var m=$('#srvm');if(m&&$('#modal').classList.contains('on')&&!m.dataset.dirty&&!(document.activeElement&&m.contains(document.activeElement)&&/INPUT|TEXTAREA|SELECT/.test(document.activeElement.tagName))){var cur=find(m.dataset.key);if(cur)srvOpen(cur.key,1)}}
window.srvDraw=draw;
window.srvTab=function(key,p){SV.tab[key]=p;var b=$('#srvm');if(!b||b.dataset.key!=key)return;
 $$('.sxt button',b).forEach(function(x){var on=x.dataset.t==p;x.classList.toggle('on',on);x.setAttribute('aria-selected',on)});
 $$('.sxp',b).forEach(function(x){x.hidden=x.dataset.p!=p})};
// the agent of a server without a VPN part: what it said last, and the panel's asks (sync, restart)
window.agHealth=function(id){toast(t('Checking…'));api('GET','/api/tunnels/servers/'+q(id)+'/health').then(function(r){var s=find(id)||{};
 var row=function(l,v){return '<div class="li"><span>'+l+'</span><span class="ltr">'+v+'</span></div>'};
 var h='<div class="list">'+row(t('Agent'),r.online?'✅ '+t('Connected'):'❌ '+t('Not connected'))+(r.seen?row(t('Last report'),N(r.age)+' s')+row(t('Version'),'v'+esc(r.version||'?')):'')+
  (r.stats&&r.stats.cpu!=null?row('CPU',N(Math.round(r.stats.cpu))+'%')+row('RAM',N(Math.round(pc(r.stats.mem_used,r.stats.mem_total)))+'%'):'')+'</div>';
 if((r.tunnels||[]).length)h+='<label class="f">'+t('Tunnels')+'</label><div class="list">'+r.tunnels.map(function(x){return '<div class="li"><span><b>'+esc(x.name)+'</b><small>'+t(x.role=='entry'?'Entry':'Exit')+' · '+esc(tunTr(x.transport||'fwd'))+'</small></span><span>'+(!x.enabled?t('Off'):x.up?'✅'+(x.ping?' <span class="ltr">'+N(x.ping)+' ms</span>':''):'❌')+'</span></div>'}).join('')+'</div>';
 h+=(r.issues||[]).length?'<div class="warnbox">'+r.issues.map(esc).join('<br>')+'</div>':'<p>'+t('Everything looks fine')+'</p>';
 modal(mhead(t('Health'),s.name||id)+h)}).catch(fail)};
function srvBox(kind,title,icon,rows){
 return '<section class="pnl"><div class="pnl-h"><h3>'+icon+' '+t(title)+'</h3><small>'+N(rows.length)+'</small></div>'+(rows.length?'<div class="srvl">'+rows.map(srvRow).join('')+'</div>':'<p class="muted pnl-e">'+t('No server yet')+'</p>')+'</section>'}

function protoName(p){return ({wg:'WireGuard',awg:'AmneziaWG',hy2:'Hysteria2'})[p]||p}
function online(s){var a=s.agent,n=s.node;return !!(s.local||(a&&a.online)||(n&&n.online))}
function srvIp(s){var a=s.agent||{},n=s.node||{};return a.addr||a.ip||(n.effective_endpoint&&n.effective_endpoint!=n.endpoint?'':n.endpoint)||''}

// (3.62) a server is a tile: its flag, its name, a dot for its state and its cores in short; a tap opens everything
function stOf(s){var n=s.node,on=online(s),h=n?nHealthOf(n):null,col=!on?'r':h&&h.c=='r'?'y':h?h.c:'g';
 return {col:col,txt:!on?t('Not connected'):col=='y'?t('Needs a look'):t('Online')}}
function verOf(s){var n=s.node,a=s.agent;return (a&&a.version)||(n&&n.info&&n.info.version)||''}
function srvRow(s){var st=stOf(s),n=s.node,x=statsOf(s),on=online(s),os=(x&&x.os)||{},bar=function(l,p){return '<span class="mini '+lvOf(p)+'"><small>'+t(l)+'</small><i><s style="width:'+Math.round(p)+'%"></s></i><b class="ltr">'+N(Math.round(p))+'%</b></span>'};
 var tags=coresOf(s).filter(function(c){return c[2]}).map(function(c){return '<i class="'+c[2]+'">'+c[1]+'</i>'}).join('');
 var todo=!on?t('Not connected'):s.agent&&s.agent.can_update?t('Update ready'):os.reboot?t('Needs a restart'):os.security?N(os.security)+' '+t('security updates'):'';
 return '<button type="button" class="srvl-r'+(on?'':' off')+'" onclick="srvOpen(\''+jsa(s.key)+'\')"><span class="dot '+st.col+'" title="'+esc(st.txt)+'"></span><span class="srvl-n">'+(s.cc?fl(s.cc):'')+'<b dir="auto">'+esc(s.name)+'</b>'+(s.local?'<em>'+t('Panel')+'</em>':'')+'</span>'+
  (on&&x?bar('CPU',+x.cpu||0)+bar('RAM',pc(x.mem_used,x.mem_total))+bar('Disk',pc(x.disk_used,x.disk_total)):'<span class="srvl-w">'+t(on?'No numbers yet':'Not connected')+'</span>')+
  '<span class="srvl-u">'+(todo&&on?'<em class="y">'+esc(todo)+'</em>':n&&n.enabled&&!s.local?N(n.users||0)+' '+t('users'):t(isIr(s)?'Tunnels':s.local?'Panel':'Agent only'))+'</span>'+(tags?'<span class="srvl-c">'+tags+'</span>':'')+'</button>'}
// the head of a server's window: flag, name, its state and a second line
function srvHead(s,name,sub){var st=s&&s.key?stOf(s):null;
 return '<div class="mh svh"><div><b style="font-size:17px">'+(s&&s.cc?fl(s.cc)+' ':'')+esc(name||(s&&s.name)||'')+'</b><small>'+(st?'<span class="dot '+st.col+'"></span>'+esc(st.txt):'')+(sub?(st?' · ':'')+sub:'')+'</small></div><button class="ib" onclick="closeModal()" aria-label="'+esc(t('Close'))+'">✕</button></div>'}
window.srvOpen=function(key,quiet){var s=find(key);if(!s)return;var m=$('#srvm'),top=quiet&&m?$('#mbox').scrollTop:0;
 var ip=srvIp(s),ver=verOf(s);
 modal(srvHead(s,s.name,(ver?'v'+esc(ver):'')+(ip?' · <span class="ltr">'+esc(ip)+'</span>':''))+'<div id="srvm" data-key="'+esc(s.key)+'">'+srvBody(s)+'</div>','wide');
 if(quiet)$('#mbox').scrollTop=top;};
window.srvClose=function(){closeModal()};
// the first entries (and their addresses) of the tunnels that bring this server's ports: where its
// users can connect instead of its own address (Iran → Turkey → here: Iran)
function entriesOf(s){var sid=s.agent?s.agent.id:(s.local?'local':''),tl=((TN.d&&TN.d.tunnels)||[]).filter(function(x){return x.enabled!==false&&x.kind!='awg'}),out=[];
 if(!sid)return out;
 var back=function(id,seen){var prev=tl.filter(function(x){return x.exit==id&&seen.indexOf(x.entry)<0});if(!prev.length)return [id];
  var r=[];prev.forEach(function(x){back(x.entry,seen.concat([x.entry])).forEach(function(e){if(r.indexOf(e)<0)r.push(e)})});return r};
 back(sid,[sid]).forEach(function(e){if(e==sid)return;var sv=((TN.d&&TN.d.servers)||[]).filter(function(z){return z.id==e})[0];if(sv&&(sv.host||sv.addr))out.push({id:e,name:sv.name,host:sv.addr||sv.host})});
 return out}
// every Iran server a second config can go through, for one-tap chips: the first servers of the
// tunnels that end at server s first (marked), then the other Iran servers by their domain or address
function irHosts(s){var out=[],seen={},add=function(name,host,mine){host=String(host||'').trim();if(!host||seen[host])return;seen[host]=1;out.push({name:name,host:host,mine:!!mine})};
 if(s)entriesOf(s).forEach(function(e){add(e.name,e.host,1)});
 ((SV.d&&SV.d.servers)||[]).forEach(function(x){if(!isIr(x)||(s&&x.key==s.key))return;var a=x.agent||{};add(x.name,x.domain||a.addr||a.ip||(x.node&&x.node.endpoint))});
 return out}
window.srvIrHosts=irHosts;

function coresOf(s){var n=s.node,i=(n&&n.info)||{},j=s.jobs||{},pt=s.ports||{},out=[];
 var svc=function(k){return ((i.services||[]).filter(function(x){return x.key==k})[0])};
 var off=((SV.d&&SV.d.core_off)||{})[n?n.id:'']||[];
 var vpn=function(p,name,key,port){if(!n)return;var sv=svc(key);if(!port&&!sv)return;out.push([p,name,!n.enabled||off.indexOf(p)>=0?'':sv&&!sv.active?'r':'g',port])};
 vpn('wg','WireGuard','wireguard',pt.wg||i.wg_port);vpn('awg','AmneziaWG','amneziawg',i.awg_port);vpn('hy2','Hysteria2','hysteria2',pt.hy2||i.hy2_port);
 if(j.xray_on)out.push(['xray','Xray','g',j.xray?N(j.xray)+' '+t('inbounds'):'']);
 return out}
// (3.64) one switch per core: tick exactly what this server runs. A core that cannot run here (no VPN part, no
// agent, or not allowed by the server's role) is shown off with the reason; a core switched off keeps its settings.
var SW_CORES=[['wg','WireGuard'],['awg','AmneziaWG'],['xray','Xray'],['hy2','Hysteria2']];
function srvCores(s){if(isIr(s))return '<p class="muted">'+t('Tunnels only: no core runs on a server inside Iran')+'</p>';var sw=(s.switches&&s.switches.cores)||{},live={};coresOf(s).forEach(function(c){live[c[0]]=c});
 var role=(s.switches&&s.switches.role)||'hybrid',roles=s.node?(s.node.id=='local'?['hybrid','panel','gaming','antifilter']:['hybrid','gaming','antifilter','iran']):[];
 return '<div class="kxr-sec">'+t('Cores on this server')+(role!='hybrid'?'<small>'+t('Role')+': '+esc(t(role))+'</small>':'')+'</div>'+
  // (3.70) the server's role: panel and iran run no VPN core and carry no user; gaming = AmneziaWG / WireGuard; antifilter = Xray / Hysteria2
  (roles.length?'<label class="f" for="srole_'+esc(s.key)+'">'+t('Role')+'</label><select id="srole_'+esc(s.key)+'" data-srole="'+esc(s.key)+'">'+roles.map(function(r){return '<option value="'+r+'"'+(r==role?' selected':'')+'>'+esc(t(r))+'</option>'}).join('')+'</select>':'')+
  // (3.78) which tiers' accounts this server takes (a dedicated VIP server, one server per protocol, …)
  (s.node&&role!='panel'&&role!='iran'?'<label class="f">'+t('Tiers on this server')+'</label><div class="srv-tiers" role="group" data-stiers="'+esc(s.key)+'">'+TIER_KEYS.map(function(k){var on=nodeTiers(s.node).indexOf(k)>=0;
   return '<label class="stc tb-'+k+(on?' on':'')+'"><input type="checkbox" value="'+k+'"'+(on?' checked':'')+'><b dir="auto">'+TIER_NAMES[k]+'</b></label>'}).join('')+'</div>':'')+
  '<div class="core-sw" role="group" aria-label="'+esc(t('Cores on this server'))+'">'+SW_CORES.map(function(c){var x=sw[c[0]]||{can:false,on:false,why:''},l=live[c[0]];
   var cs=cxState(s,c[0]);
   return '<label class="csw'+(x.on?' on':'')+(x.can?'':' dis')+'" style="--pc:'+(PCOL[c[0]]||'var(--a)')+'"'+(x.why?' title="'+esc(t(x.why))+'"':'')+'>'+
    '<span class="nm"><b>'+c[1]+'</b><small>'+(x.can?'<span class="c-'+cs.c+'">'+cs.t+'</span>':esc(t(x.why||'Not available')))+'</small></span>'+
    '<span class="sw"><input type="checkbox" data-csw="'+c[0]+'" data-key="'+esc(s.key)+'"'+(x.on?' checked':'')+(x.can||x.on?'':' disabled')+' aria-label="'+esc(c[1])+'"><span></span></span></label>'}).join('')+'</div>'+
  '<p class="muted" style="font-size:12px;margin:4px 2px 0">'+t('A switch installs a core that is not here yet, only that one. Off: it stops, its port closes and its settings stay.')+'</p>'}
// (3.78) a tier tag was flipped: at least one stays; users without their own server list follow on the next sync
document.addEventListener('change',function(e){var x=e.target,g=x&&x.closest&&x.closest('[data-stiers]');if(!g)return;
 var on=$$('input',g).filter(function(c){return c.checked}).map(function(c){return c.value});
 if(!on.length){x.checked=true;return toast(t('At least one tier'),1)}
 $$('input',g).forEach(function(c){c.disabled=true});
 api('POST','/api/servers/'+encodeURIComponent(g.dataset.stiers)+'/tiers',{tiers:on}).then(function(){toast(t('Saved'));load(true)}).catch(function(err){$$('input',g).forEach(function(c){c.disabled=false});x.checked=!x.checked;fail(err)})});
// (3.70) a role was picked: the panel saves it, the server follows on its next sync
document.addEventListener('change',function(e){var x=e.target;if(!x||!x.dataset||!x.dataset.srole)return;x.disabled=true;
 api('POST','/api/servers/'+encodeURIComponent(x.dataset.srole)+'/role',{role:x.value}).then(function(){toast(t('Saved'));load(true)}).catch(function(err){x.disabled=false;fail(err)})});
// a core switch was flipped
document.addEventListener('change',function(e){var x=e.target;if(x&&x.dataset&&x.dataset.csw)coreSwitch(x.dataset.key,x.dataset.csw,x.checked,x)});
function srvBody(s){var k=s.key,a=s.agent,n=s.node,ni=n?n.id:'';
 var st=[];
 if(!s.local)st.push(t('agent')+': <b>'+(a?(a.online?t('Connected'):t('Not connected')):'—')+'</b>');
 if(n)st.push('VPN: <b>'+(n.enabled?(s.local||n.online?t('On'):t('Not connected')):t('Off'))+'</b>');
 if(n&&n.enabled)st.push(N(n.users||0)+' '+t('users'));
 var mst=a&&a.stats;if(!n&&mst&&mst.uptime)st.push(t('Up')+' '+N(Math.floor(mst.uptime/86400))+' '+t('days'));
 if(!n&&mst&&mst.tcp!=null)st.push('TCP '+N(mst.tcp)+' · UDP '+N(mst.udp||0));
 if(!s.local&&a&&a.last_seen&&!a.online)st.push(t('Last contact')+' '+ago(a.last_seen));
 var miss='',su=s.setup||null;
 if(a&&s.pending&&!a.last_seen)miss='<div class="kxc-miss"><span>'+t('Waiting for this server: run its command')+'</span><button class="b2 sm" onclick="srvCmd(\''+jsa(k)+'\')">'+t('Show command')+'</button></div>';
 else if(su&&su.state=='running')miss='<div class="kxc-miss"><span class="spin"></span><span>'+t('Installing…')+'</span></div>';
 else if(su&&su.state=='failed')miss='<div class="kxc-miss"><span><b class="bad2">'+t('The install failed')+'</b></span><button class="b2 sm" onclick="srvComplete(\''+jsa(k)+'\',1)">'+t('Try again')+'</button>'+(su.tail?'<pre>'+esc(su.tail)+'</pre>':'')+'</div>';
 if(n&&!a&&!s.local)miss='<div class="kxc-miss"><span>'+t('The server agent is not installed here: no tunnel and no Xray')+'</span><button class="b2 sm" onclick="srvComplete(\''+jsa(k)+'\',1)">'+t('Install')+'</button></div>';
 // the server in three parts (one shown at a time): settings, cores and network, control and agent
 var tab=SV.tab[s.key]||'base',part=function(k){return '<div class="sxp" data-p="'+k+'"'+(k==tab?'':' hidden')+'>'};
 var h='<div class="kxr-line">'+st.join('<span>·</span>')+'</div>'+miss+
  '<div class="seg sxt" role="tablist">'+[['base','Settings'],['net','Cores'],['ctl','Control']].map(function(z){return '<button type="button" role="tab" data-t="'+z[0]+'" aria-selected="'+(z[0]==tab)+'" class="'+(z[0]==tab?'on':'')+'" onclick="srvTab(\''+jsa(k)+'\',\''+jsa(z[0])+'\')">'+t(z[1])+'</button>'}).join('')+'</div>'+
  part('base')+'<div class="kxr-sec">'+t('Server settings')+'</div><div class="kxf">'+
  '<div><label class="f">'+t('Name')+'</label><input id="sx_nm" value="'+esc(s.name)+'" maxlength="40"></div>'+
  '<div><label class="f">'+t('Location')+'</label><div class="seg kxseg" id="sx_loc"><button type="button" data-l="abroad" class="'+(isIr(s)?'':'on')+'">'+t('Abroad')+'</button><button type="button" data-l="iran" class="'+(isIr(s)?'on':'')+'">'+t('Iran')+'</button></div></div>'+
  (a?'<div class="wide"><label class="f" for="sx_ad">'+t('Main address (domain or IP)')+'</label><input id="sx_ad" class="ltr" value="'+esc(s.main||'')+'" placeholder="'+esc(a.ip||'')+'"><small class="hint">'+t('Users, tunnels and the other servers reach it here. Tunnels that use the old address follow the new one.')+'</small></div>'+
   '<div class="wide"><label class="f" for="sx_cdn">'+t('CDN address (optional)')+'</label><input id="sx_cdn" class="ltr" value="'+esc(s.cdn||'')+'" placeholder="cdn.example.com"><small class="hint">'+t('Another domain of this server behind Cloudflare (orange cloud, SSL mode Full). An inbound or a WSS tunnel uses it only where you choose it.')+'</small></div>':'')+
  (s.domain&&!s.local?'<div class="wide"><label class="chk" style="margin:0"><input type="checkbox" id="sx_ssl"'+(s.ssl!==false?' checked':'')+'>'+t('Get SSL by itself (Let\'s Encrypt)')+'</label><small class="muted">'+t('Used by its install command (Show command).')+'</small></div>':'')+
  (n?'<div class="wide"><label class="f">'+t('Note')+'</label><input id="sx_no" value="'+esc(n.note||'')+'"></div>':'')+'</div>';
 var netH='';
 // its VPN: who is sent there and where they connect
 if(n){
  netH+='<div class="kxr-sec">VPN</div>'+
   '<div class="kxsw"><span>'+t('VPN for users')+'<small>'+t(n.enabled?'VPN serves users':'VPN is installed but serves nobody (a relay)')+'</small></span>'+sw('',n.enabled,"srvVpn('"+jsa(k)+"',this.checked)")+'</div>'+
   '<label class="kxsw" style="cursor:pointer"><span>'+t('Users without their own server list get this server')+'</span><input type="checkbox" id="sx_acc" style="width:auto"'+(n.accept_all?' checked':'')+'></label>'+
   (s.local?'':'<div class="kxf" style="margin-top:4px"><div class="wide"><label class="f">'+t('Server domain')+'</label><div style="display:flex;gap:6px"><input id="sx_dom" class="ltr" value="'+esc(urlHost(n.address))+'" placeholder="node1.example.com"><button type="button" class="btn sm" onclick="srvDomain(\''+jsa(k)+'\',this)">'+t('Change domain')+'</button></div><small class="muted">'+t('Point the new domain to this server first (an A record, no Cloudflare proxy). The server gets SSL for it, then the panel and the configs move to it; if anything fails, nothing changes.')+'</small></div></div>')+
   (s.local?'':'<details class="box"><summary>'+t('Advanced')+'</summary><div class="kxf"><div class="wide"><label class="f">'+t('API address')+'</label><input id="sx_api" class="ltr" value="'+esc(n.address||'')+'"></div>'+
    '<div><label class="f">'+t('Node token')+'</label><input id="sx_tok" class="ltr" placeholder="'+t('empty = keep it')+'"></div>'+
    '<div style="align-self:end"><label class="chk" style="margin:0"><input type="checkbox" id="sx_ins"'+(n.insecure?' checked':'')+'>'+t('Self-signed certificate (no domain on the server)')+'</label></div></div></details>')+
   ''}
 // its tunnel: a second copy of every config through the Iran address
 if(!isIr(s)&&(n||(s.jobs&&s.jobs.xray))&&s.tunnel)netH+=tunBox(s);
 // the save button is under both parts that hold fields
 var save='<div class="kxsave"><button class="b2 sm" onclick="srvClose()">'+t('Cancel')+'</button><button class="btn sm" onclick="srvSave(\''+jsa(k)+'\')">'+t('Save')+'</button></div>';
 h+=save+'</div>'+part('net')+srvCores(s);
 // health and what can be done
 var stt=(n&&n.info&&n.info.stats)||(a&&a.stats);
 if(stt)netH+='<div class="kxm3">'+nMeter('CPU',+stt.cpu||0,N(Math.round(+stt.cpu||0))+'%')+nMeter('RAM',pc(stt.mem_used,stt.mem_total),N(Math.round(pc(stt.mem_used,stt.mem_total)))+'%')+nMeter('Disk',pc(stt.disk_used,stt.disk_total),N(Math.round(pc(stt.disk_used,stt.disk_total)))+'%')+'</div>';
 var hh=n?nHealthOf(n):null;
 if(hh&&hh.r&&hh.r.length&&n.enabled)netH+='<ul class="nwhy">'+hh.r.map(function(x){return '<li class="l'+(+x[0]||0)+'">'+esc(t(x[1]))+'</li>'}).join('')+'</ul>';
 h+=netH+(n||(!isIr(s)&&s.tunnel)?save:'')+'</div>'+part('ctl');
 // (3.62) the controls in three short groups, each a grid of buttons: its VPN part, its agent, the server itself
 var grp=function(title,sub,btns){return btns.length?'<div class="svc-g"><div class="kxr-sec">'+title+(sub?'<small>'+sub+'</small>':'')+'</div><div class="svbtns">'+btns.join('')+'</div></div>':''};
 var bt=function(cls,js,icon,label){return '<button class="b2 sm'+(cls?' '+cls:'')+'" onclick="'+js+'">'+icon+'<span>'+t(label)+'</span></button>'};
 var vpnB=[],agB=[],srvB=[];
 if(n){vpnB.push(bt('',"nHealth('"+jsa(ni)+"')",'♡','Health'),bt('',"nAct('"+jsa(ni)+"','sync')",'⇄','Sync'),bt('',"nAct('"+jsa(ni)+"','repair')",'↻','Restart VPN services'));
  if(!s.local)vpnB.push(bt('',"nAct('"+jsa(ni)+"','update')",'⇪','Update VPN part'));
  vpnB.push(bt('okb',"nAssign('"+jsa(ni)+"',1)",ic('plus',13),'Add to all users'));
  if(!s.local)vpnB.push(bt('',"nAssign('"+jsa(ni)+"',0)",'−','Remove from all users'))}
 // every server with an agent (Iran and abroad alike): the same controls on its agent
 if(a&&!s.local){var ai=a.id;
  agB.push(bt('',"agHealth('"+jsa(ai)+"')",'♡','Health'),
   bt(a.can_update?'okb':'',"srvUpdate('"+jsa(k)+"')",'⇪',a.can_update?'Update this server':'Update agent'))}
 if(!s.local)srvB.push(bt('',"srvCmd('"+jsa(k)+"')",ic('link',13),'Show command'));
 if(a&&!s.local)srvB.push(bt('',"srvReplace('"+jsa(a.id)+"')",ic('move',13),'Replace the machine'));
 // the panel server itself moves with everything it holds (Backup › Move)
 if(s.local)srvB.push(bt('',"srvMovePanel()",ic('move',13),'Move the panel to a new server or IP'));
 // the operating system: what waits there, and the two things that settle it
 var os=(stt&&stt.os)||null,osB=[],osT='';
 if(os){var jb=(os.jobs||{}).os||{};osT=jb.state=='running'?t('Updating…'):os.updates?N(os.updates)+' '+t('updates')+(os.security?' · '+N(os.security)+' '+t('for security'):''):t('Up to date');
  if(jb.state=='failed')osT=t('The last update failed');if(os.reboot)osT+=' · '+t('needs a restart');
  osB.push(bt(os.updates?'okb':'',"srvUpkeep('"+jsa(k)+"','os')",'⇪','Update the system'),bt(os.reboot?'okb':'',"srvUpkeep('"+jsa(k)+"','reboot')",'↻','Restart the server'))}
 h+=grp(t('Operating system'),osT,osB)+grp(t('VPN part'),n?(n.online||s.local?t('Connected'):t('Not connected')):'',vpnB)+grp(t('Agent'),a&&!s.local?(a.online?t('Connected'):t('Not connected'))+(a.version?' · v'+esc(a.version):''):'',agB)+grp(t('Server'),'',srvB);
 if(s.local)h+='<div class="svc-g"><div class="kxr-sec">'+t('Services on this server')+'</div><div id="svcs" class="svcs"></div></div>';
 if(!s.local)h+='<div class="ku-danger">'+(n&&a?'<button class="b2 sm bd" onclick="srvDropVpn(\''+jsa(k)+'\')">'+t('Remove the VPN from this server')+'</button> ':'')+'<button class="b2 sm bd" onclick="srvDel(\''+jsa(k)+'\')">'+ic('trash',13)+' '+t('Delete server')+'</button></div>';
 h+='</div>';
 setTimeout(function(){var sv=$('#svcs');if(sv){sv.onclick=function(e){var b=e.target.closest('[data-svc]');if(b&&!b.disabled)svc(b.dataset.svc,b.dataset.act)};sysSvcLoad()}$$('#sx_loc button').forEach(function(b){b.onclick=function(){$$('#sx_loc button').forEach(function(z){z.classList.toggle('on',z==b)});var bb=b.closest('.kxr-b,#srvm');if(bb)bb.dataset.dirty='1'}})},0);
 return h}

// The tunnel of a server: on/off, the Iran address (chips: the first server of each tunnel that ends here)
// and the name; below, each port with the one it gets on that address
// (3.61) the address of the second configs is never typed: each port gets the Iran server of the tunnel that carries it
function tunBox(s){var tn=s.tunnel||{},n=s.node,ents=entriesOf(s);
 var ep=n&&n.endpoint_mode!='panel'?(n.endpoint||''):'',viaIr=ep&&ents.some(function(e){return e.host==ep});
 var rows=(tn.ports||[]).map(function(p){return '<div class="kxtun-p"><b>'+esc(p.proto)+'</b><span class="kxtun-m ltr">'+(p.carried===false?'— · '+(p.tcp?'TCP':'UDP')+' '+p.port:esc(p.host)+':'+p.via+' → '+(p.tcp?'TCP':'UDP')+' '+p.port)+'</span></div>'}).join('');
 return '<div class="kxr-sec">'+t('Tunnel configs')+'</div>'+
  '<p class="muted" style="font-size:12px;margin:0 2px 6px">'+t('Every core gets a second config through the Iran server of the tunnel that carries its port, by itself: change the tunnel and the users get the new address at their next update.')+' '+t('WireGuard comes only this way.')+'</p>'+
  '<div class="kxf"><div class="wide"><label class="f">'+t('Name of these configs in the app (optional)')+'</label><input id="sx_tn" value="'+esc(tn.name||'')+'" maxlength="40" placeholder="'+esc(s.name+' (تانل)')+'"></div></div>'+
  (viaIr?'<p class="kxtun-w">'+t('Users connect to the Iran address already, so the main configs go through the tunnel too. For direct configs set it to this server\'s own address.')+'</p>':'')+
  (rows?'<div class="kxtun"><div class="muted" style="font-size:12px;margin-bottom:4px">'+t('Ports through the tunnel')+'</div>'+rows+'</div>':'')}

// Save of the open server: its name, place and address (the server), who gets it and where users connect (its VPN)
// what the operating system of a server waits for: its updates, or a restart
window.srvUpkeep=function(key,what){var s=find(key)||{};
 kAsk(t(what=='os'?'Update the operating system of {s}? It runs in the background; its services may restart for a moment.':'Restart {s} now? Its users and tunnels are cut off for about a minute.').replace('{s}',s.name||''),t('Operating system')).then(function(ok){if(ok)api('POST','/api/servers/'+q(key)+'/upkeep',{what:what}).then(function(){toast(t('Sent: the server does it within a few seconds'))}).catch(fail)})};
window.srvDropVpn=function(key){kAsk(t('Remove WireGuard, AmneziaWG and Hysteria2 from this server? Its tunnels and Xray stay. A core comes back with its switch.'),'',t('Remove'),1).then(function(ok){if(!ok)return;
 api('POST','/api/servers/'+q(key)+'/drop-vpn').then(function(r){if(window.kdFollowRemoval)kdFollowRemoval(r.removal);srvClose();load(true)}).catch(fail)})};
window.srvSave=function(key){var s=find(key);if(!s)return;var n=s.node,a=s.agent,jobs=[];
 var loc=(($$('#sx_loc button.on')[0]||{}).dataset||{}).l||(isIr(s)?'iran':'abroad');
 var b={name:$('#sx_nm').value.trim(),loc:loc};if($('#sx_ad')&&$('#sx_ad').value.trim()!=(s.main||''))b.addr=$('#sx_ad').value.trim();if($('#sx_cdn'))b.cdn=$('#sx_cdn').value.trim();if($('#sx_ssl'))b.ssl=$('#sx_ssl').checked;
 if($('#sx_tn'))b.tunnel={name:$('#sx_tn').value.trim()};
 jobs.push(function(){return api('PUT','/api/servers/'+q(key),b)});
 if(n){var nb={note:$('#sx_no')?$('#sx_no').value:n.note,accept_all:$('#sx_acc').checked};
  if($('#sx_api')){var ad=$('#sx_api').value.trim();if(ad)nb.address=ad;if($('#sx_tok').value.trim())nb.token=$('#sx_tok').value.trim();nb.insecure=$('#sx_ins').checked}
  jobs.push(function(){return api('PUT','/api/nodes/'+q(n.id),nb)})}
 // one after the other: both write the server's address
 jobs.reduce(function(p,f){return p.then(f)},Promise.resolve()).then(function(){toast(t('Saved'));srvClose();load(true)}).catch(fail)};

// the host of an https://host:port address ("" when it is not one)
function urlHost(a){try{return new URL(a).hostname.replace(/^\[|\]$/g,'')}catch(e){return ''}}
// a new domain for the VPN part: the server takes SSL for it first (it may take a few minutes), then the panel moves
window.srvDomain=function(key,btn){var d=$('#sx_dom').value.trim().toLowerCase();if(!d){toast(t('Enter the new domain'),1);return}
 kAsk(t('Move this server to')+' '+d+'?',t('Users get the new address in their configs at their next update.'),t('Change domain')).then(function(ok){if(!ok)return;
  btn.disabled=true;toast(t('The server is getting SSL for the new domain; this can take a few minutes…'));
  api('POST','/api/servers/'+q(key)+'/domain',{domain:d}).then(function(){btn.disabled=false;toast(t('Domain changed'));srvClose();load(true)}).catch(function(e){btn.disabled=false;fail(e)})})};

function find(key){var l=(SV.d&&SV.d.servers)||[];for(var i=0;i<l.length;i++)if(l[i].key==key)return l[i]}
window.srvFind=find;
// one server takes the panel's program (an Iran server too; it never needs GitHub)
window.srvUpdate=function(k){api('POST','/api/servers/'+encodeURIComponent(k)+'/update').then(function(r){toast(t('The server takes the new version in a minute')+' (v'+r.version+')');setTimeout(function(){load(true)},60000)}).catch(fail)};

// ---------------------------------------------------------------- add a server (one command)
window.srvAdd=function(loc){loc=loc=='iran'?'iran':'abroad';
 modal(mhead(t('Add server'))+'<div id="sa_in"><label class="f" for="sa_nm">'+t('Name')+'</label><input id="sa_nm" placeholder="Germany-1" maxlength="40">'+
  '<label class="f">'+t('Location')+'</label><div class="seg kxseg" id="sa_loc"><button type="button" data-l="abroad">'+t('Abroad')+'</button><button type="button" data-l="iran">'+t('Inside Iran')+'</button></div>'+
  '<p class="hint" id="sa_ir">'+t('A server inside Iran only carries tunnels: no core is installed on it.')+'</p>'+
  '<div id="sa_ab"><label class="f">'+t('Cores to install')+'</label><div class="core-sw sa-cores">'+CORE4.map(function(c){return '<label class="csw"><span class="nm"><b>'+c[1]+'</b></span><span class="sw"><input type="checkbox" data-core="'+c[0]+'" aria-label="'+esc(c[1])+'"><span></span></span></label>'}).join('')+'</div><p class="hint">'+t('Only what you tick is installed. Others can be added later with their switch.')+'</p>'+
  '<label class="f" for="sa_dm">'+t('Domain (optional, for a real SSL certificate)')+'</label><input id="sa_dm" class="ltr" placeholder="de1.example.com" autocomplete="off" autocapitalize="off"><p class="hint">'+t('It must point straight at the server, not through a CDN, with port 80 open. Without it the server makes its own certificate.')+'</p></div>'+
  '<label class="ku-sw" for="sa_fw"><span class="ku-swt"><b>'+t('Firewall')+'</b><small>'+t('Only SSH and the ports of the panel stay open there')+'</small></span><span class="sw"><input type="checkbox" id="sa_fw" checked><span></span></span></label>'+
  '<button class="btn u-wfull u-mt3" id="sa_go">'+t('Create command')+'</button></div><div id="sa_out"></div>','wide');
 var setLoc=function(l){loc=l;$$('#sa_loc button').forEach(function(b){b.classList.toggle('on',b.dataset.l==l)});$('#sa_ab').hidden=l=='iran';$('#sa_ir').hidden=l!='iran'};
 $$('#sa_loc button').forEach(function(b){b.onclick=function(){setLoc(b.dataset.l)}});setLoc(loc);
 $('#sa_go').onclick=function(){var me=this,ir=loc=='iran',cores=ir?[]:$$('#sa_ab [data-core]').filter(function(x){return x.checked}).map(function(x){return x.dataset.core}),dom=ir?'':$('#sa_dm').value.trim();
  if(!ir&&!cores.length)return toast(t('Tick at least one core'),1);me.disabled=true;
  api('POST','/api/servers',{name:$('#sa_nm').value,loc:loc,domain:dom,ssl:!!dom,vpn:cores.some(function(c){return c!='xray'}),agent_only:ir,cores:cores,firewall:$('#sa_fw').checked}).then(function(r){
   $('#sa_in').classList.add('hide');showCmd(r.command,cores.length?r.ports:null,r.id);load(true)}).catch(function(e){me.disabled=false;fail(e)})}};

function showCmd(cmd,ports,id){var o=$('#sa_out')||$('#mbox');if(!o)return;
 o.innerHTML='<label class="f">'+t('Run this on the new server, as root (Ubuntu / Debian)')+'</label><pre class="cmd" id="sa_cmd">'+esc(cmd)+'</pre>'+
  '<button class="btn" style="width:100%" id="sa_cp">'+ic('link',16)+' '+t('Copy command')+'</button>'+
  (ports&&ports.length==3?'<p class="muted" style="margin:10px 0 0">'+t('Ports given to this server (no other server uses them)')+'</p><div class="kxp-ports">'+['WireGuard','AmneziaWG','Hysteria2'].map(function(x,i){return '<span>'+x+' '+N(ports[i])+'</span>'}).join('')+'</div>':'')+
  '<div class="kxp-steps" id="sa_steps"></div>'+
  '<p class="muted" style="margin:8px 0 0">'+t('Valid for 6 hours. Run it once; it can be run again on the same server.')+'</p>';
 $('#sa_cp').onclick=function(){copy(cmd)};
 SV.wait=id||null;waitTick()}

function waitTick(){var el=$('#sa_steps');if(!el||!SV.wait||!SV.d)return;var s=find(SV.wait);if(!s)return;
 var a=s.agent||{},n=s.node,seen=!!(a.online||a.last_seen),vpn=!!(s.planned&&s.planned.length)||!!n;
 // each step: done, now, or still to come (only the first step not done spins)
 var steps=[[seen,'1. Connect to the server and install the agent'],[vpn?!!n:seen,vpn?'2. Install and start the VPN cores':'2. No VPN core chosen: agent only'],[vpn?!!(n&&(n.online||s.local)):online(s),'3. Firewall and finish']];
 var cur=steps.findIndex(function(x){return !x[0]}),done=cur<0;
 el.innerHTML=steps.map(function(x,i){return '<div class="'+(x[0]?'ok':i==cur?'now':'next')+'">'+(x[0]?'<span class="okc">'+ic('check',16)+'</span>':i==cur?'<span class="spin"></span>':'<span class="kxs-n"></span>')+'<span>'+t(x[1])+'</span></div>'}).join('')+
  (done?'<p class="kxs-done">'+t('The server is ready')+'</p>':'');
 clearTimeout(SV.wt);if(!done&&$('#modal').classList.contains('on'))SV.wt=setTimeout(function(){api('GET','/api/servers').then(function(d){SV.d=d;waitTick();if(S.page=='nodes')draw()}).catch(function(){})},4000)}

// The machine of a server died or its IP was filtered: the same server on a new machine. Its settings stay;
// the command makes the new machine this server again (tunnels, Xray, its VPN part and SSL come back).
window.srvMovePanel=function(){location.hash='#backup';var n=0,iv=setInterval(function(){var el=$('#v37move');if(el||++n>40){clearInterval(iv);if(el)el.scrollIntoView({behavior:'smooth',block:'start'})}},150)};
window.srvReplace=function(id){var s=find(id)||{},a=s.agent||{};
 modal(mhead(t('Replace the machine'),s.name||id)+'<div id="sr_in"><p class="muted" style="margin:0 0 8px">'+t('For a server that is gone (switched off, or its IP filtered). Nothing is deleted: run the new command on the new machine and this server comes back there with its tunnels, Xray, its VPN cores and their ports, its users and SSL.')+'</p>'+
  '<label class="f">'+t('New address (IP or domain) other servers dial')+'</label><input id="sr_addr" class="ltr" placeholder="'+esc(t('empty = the address it connects from'))+'" value="'+esc(a.addr||'')+'">'+
  '<ul class="muted" style="margin:8px 0 0;padding-inline-start:18px;font-size:13px"><li>'+t('A domain on this server: point it to the new IP first, so SSL can be taken again.')+'</li><li>'+t('WireGuard and AmneziaWG get new server keys: the Kanki app takes the new files by itself; files imported by hand must be taken again.')+'</li><li>'+t('Make sure the old machine is off: two machines with one identity take turns.')+'</li></ul>'+
  '<button class="btn" style="width:100%;margin-top:12px" id="sr_go">'+t('Make the new command')+'</button></div><div id="sa_out"></div>','wide');
 $('#sr_go').onclick=function(){var me=this;me.disabled=true;
  api('POST','/api/servers/'+q(id)+'/replace',{addr:$('#sr_addr').value.trim()}).then(function(r){$('#sr_in').classList.add('hide');showCmd(r.command,null,id);load(true)}).catch(function(e){me.disabled=false;fail(e)})}};

window.srvCmd=function(key){api('GET','/api/servers/'+q(key)+'/command').then(function(r){var s=find(key)||{};
 modal(mhead(s.name||t('Server'))+'<div id="sa_out"></div>','wide');showCmd(r.command,s.planned,key)}).catch(fail)};

// ---------------------------------------------------------------- one server
window.srvVpn=function(key,on){if(!confirm(t(on?'Switch the VPN on: users that accept all servers are sent here.':'Switch the VPN off on this server? Its users are taken off; it keeps carrying tunnels.'))){draw(true);return}
 api('POST','/api/servers/'+q(key)+'/vpn',{on:on}).then(function(){toast(t('Done'));load(true)}).catch(function(e){fail(e);load(true)})};

window.srvComplete=function(key,vpn){var s=find(key)||{};
 if(String(key).indexOf('node:')==0){if(!confirm(t('Install tunnels and Xray (the server agent) on this server? It starts next to its VPN within seconds.')))return;
  toast(t('Checking…'));api('POST','/api/servers/'+q(key)+'/complete').then(function(){toast(t('Done'));setTimeout(function(){load(true)},4000)}).catch(fail);return}
 modal(mhead(t('Install VPN'),s.name)+'<p>'+t('Install the VPN part on this server? It runs by itself on the server and takes a few minutes.')+'</p>'+
  '<label class="chk"><input type="checkbox" id="sc_vpn" '+(vpn?'checked':'')+'>'+t('Serve users once installed')+'</label>'+
  '<label class="f">'+t('Domain (optional, for a real SSL certificate)')+'</label><input id="sc_dm" class="ltr" value="'+esc(s.domain||'')+'">'+
  '<div class="g2" style="margin-top:12px"><button class="b2" onclick="closeModal()">'+t('Cancel')+'</button><button class="btn" id="sc_go">'+t('Install VPN')+'</button></div>');
 $('#sc_go').onclick=function(){var me=this;me.disabled=true;api('POST','/api/servers/'+q(key)+'/complete',{vpn:$('#sc_vpn').checked,domain:$('#sc_dm').value}).then(function(){closeModal();toast(t('Installing the VPN part…'));setTimeout(function(){load(true)},6000)}).catch(function(e){me.disabled=false;fail(e)})}};

// Delete the whole server, and every tunnel that starts or ends on it (the other side stops them and closes their ports)
window.srvDel=function(key){var s=find(key)||{},sid=s.agent?s.agent.id:'',tl=((TN.d&&TN.d.tunnels)||[]).filter(function(x){return sid&&(x.entry==sid||x.exit==sid)});
 kAsk(t('Delete {s}? Everything Kanki put on it is removed there and here: its cores, settings, logs and numbers.').replace('{s}',s.name||'')+(tl.length?' '+t('These tunnels go with it: {l}. The other server stops them and closes their ports.').replace('{l}',tl.map(function(x){return x.name}).join('، ')):''),t('Delete server'),t('Delete'),1).then(function(ok){if(!ok)return;
  toast(t('Removing…'));api('DELETE','/api/servers/'+q(key)+'?tunnels=1').then(function(){toast(t('Removed'));srvClose();load(true)}).catch(fail)})};

window.srvFixPorts=function(){if(!confirm(t("Users' WireGuard / AmneziaWG files of the moved server must be downloaded again (subscription links and the app update by themselves). Continue?")))return;
 toast(t('Checking…'));api('POST','/api/servers/fix-ports').then(function(r){var m=r.moved||[];
  modal(mhead(t(m.length?'Ports moved':'No clash'))+(m.length?'<div class="list">'+m.map(function(x){return '<div class="li"><span><b>'+esc(x.server)+'</b> '+protoName(x.proto)+(x.error?'<small class="bad2">'+esc(x.error)+'</small>':'')+'</span><span class="ltr">'+N(x.old)+' → '+N(x.new)+' '+(x.ok?'✅':'❌')+'</span></div>'}).join('')+'</div>':''));
  load(true);svcReload()}).catch(fail)};

// ---------------------------------------------------------------- a VPN port of one server (used by VPN services)
// another server (or another protocol here) already using the port the admin types
window.srvPortClash=function(key,proto,v){var p=+unN(String(v));if(!(p>0&&p<65536))return t('A port is 1-65535');var hit='';
 ((SV.d&&SV.d.servers)||[]).forEach(function(x){var ps=x.ports||{};Object.keys(ps).forEach(function(k){if(+ps[k]==p&&!(x.key==key&&k==proto))hit=x.name+' ('+protoName(k)+')'})});
 return hit?t('Already used by')+' '+hit+': '+t('pick another port'):''};
window.srvSavePort=function(key,proto,v,done){var b={};b[proto]=+unN(String(v));toast(t('Saving…'));
 return api('POST','/api/servers/'+q(key)+'/ports',b).then(function(r){toast(t('Saved: the service restarts on the new port'));load(true);if(done)done(r);return r}).catch(fail)};
window.srvProtoAll=function(pa,add){if(!confirm(t(add?'Turn this on for every user?':'Turn this off for every user?')))return;
 api('POST','/api/protocols/'+pa+'/'+(add?'assign-all':'unassign-all')).then(function(r){toast(t('Done')+' ('+N(r.changed||0)+')')}).catch(fail)};


// ---------------------------------------------------------------- adding a server
// the servers again (after an action): this page redraws; elsewhere only the data is fetched
window.loadNodes=function(){if(S.page=='nodes'&&$('#svp_g'))return load(true);
 api('GET','/api/nodes').then(function(n){S.nodes=n}).catch(fail);
 api('GET','/api/xray').then(function(d){XR.d=d}).catch(function(){});
 api('GET','/api/tunnels').then(function(d){TN.d=d}).catch(function(){})};


})();
