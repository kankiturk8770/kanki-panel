// ==================================================================== servers: the list
// The panel runs on one server; every other server is added with ONE command that installs what was chosen for it. Two
// boxes of rows, abroad and Iran; a row opens the window of its server (14-server-window.js).
var SV={d:null,wait:null,tab:'base'};
function isIr(s){return s.loc=='iran'||String(s.cc||'').toUpperCase()=='IR'}
function srvFind(key){return ((SV.d&&SV.d.servers)||[]).filter(function(s){return s.key==key})[0]||null}
function srvIp(s){var a=s.agent||{},n=s.node||{};return a.addr||a.ip||(n.effective_endpoint&&n.effective_endpoint!=n.endpoint?'':n.endpoint)||''}
function srvUp(s){return !!(s.local||(s.agent&&s.agent.online)||(s.node&&s.node.online))}
function srvOrder(x,y){return (y.local?1:0)-(x.local?1:0)||(x.loc=='iran')-(y.loc=='iran')||String(x.name).localeCompare(String(y.name))}
function srvVer(s){var n=s.node,a=s.agent;return (a&&a.version)||(n&&n.info&&n.info.version)||''}
function statsOf(s){var n=s.node,a=s.agent;return (n&&n.info&&n.info.stats)||(a&&a.stats)||null}

// ---- the health of its VPN part: judged from the last sync and the load it reports
// the version the panel really runs (an older saved one of its own server made every up-to-date agent look old)
function panelVer(){if(S.me&&S.me.version)return S.me.version;var l=(S.nodes||[]).filter(function(x){return x.id=='local'})[0];return l&&l.info&&l.info.version||''}
function nHealthOf(n){var loc=n.id=='local',i=n.info||{},st=i.stats,r=[],lv=0,bump=function(l,m){r.push([l,m]);if(l>lv)lv=l};
 if(!loc&&n.sync_state=='pin mismatch')return {c:'r',r:[[2,t('The node\'s certificate changed (reinstalled?): run its join command again, or remove and add the node')]]};
 if(!loc&&!n.online)return {c:'r',r:[[2,t('Not reachable: check the server, its agent and the firewall')]]};
 if(!loc&&n.last_sync&&Date.now()/1000-n.last_sync>180)bump(1,t('No contact for more than 3 minutes'));
 if(n.sync_state=='mismatch')bump(1,t('Some users are not on this server yet (config mismatch): press Sync'));
 // the panel's own server: a VPN core that is off (or was removed) there is not a problem, only the panel and its web server are
 (i.services||[]).forEach(function(s){if(!s.active&&!(loc&&['panel','web'].indexOf(s.key)<0))bump(2,t('Service stopped')+': '+s.key+' ('+s.state+')')});
 if(st){var full=function(p,hi,mid,a,b){if(p>=hi)bump(2,t(a)+' ('+N(Math.round(p))+'%)');else if(p>=mid)bump(1,t(b)+' ('+N(Math.round(p))+'%)')},sw=pc(st.swap_used,st.swap_total);
  full(+st.cpu||0,90,70,'CPU is full','CPU is busy');full(pc(st.mem_used,st.mem_total),92,80,'RAM is almost full','RAM is getting full');full(pc(st.disk_used,st.disk_total),95,85,'Disk is almost full','Disk is getting full');
  if(st.swap_total>0&&sw>=50)bump(1,t('Using a lot of swap: the server needs more RAM')+' ('+N(Math.round(sw))+'%)')}
 var pv=panelVer();if(!loc&&pv&&i.version&&verLt(i.version,pv))bump(1,t('Agent is on an older version')+' (v'+i.version+')');
 if(i.hy2_acl_off===true)bump(2,t('Hysteria2 runs without its safety rules (ACL): its users can reach this server itself'));
 if(n.maint)bump(1,t('Under maintenance: new users are not sent here'));
 return {c:lv==2?'r':lv==1?'y':'g',r:r}}
// everything that wants the admin at a server, the worst first: [[colour, short words, the whole sentence]]. The counter on
// top, the dot and the mark of the row all come from this one list
function srvTodo(s){if(!srvUp(s))return [['r',t('Not connected'),t('Not reachable: check the server, its agent and the firewall')]];
 var l=[],n=s.node,x=statsOf(s),os=(x&&x.os)||{},h=n&&n.enabled?nHealthOf(n):null;
 if(h)h.r.forEach(function(z){l.push([z[0]>1?'r':'y',t(z[0]>1?'Problem':'Needs a look'),z[1]])});
 if(s.setup&&s.setup.state=='failed')l.push(['r',t('The install failed'),t('The install failed')]);
 if(os.reboot)l.push(['y',t('Restart needed'),t('Restart it to apply the system updates')]);
 if(os.security)l.push(['y',N(os.security)+' '+t('security updates'),N(os.security)+' '+t('security updates')]);
 if(s.agent&&s.agent.can_update)l.push(['y',t('Update ready'),t('A new version of the agent is ready')]);
 return l.sort(function(a,b){return (b[0]=='r')-(a[0]=='r')})}
function coresOf(s){var n=s.node,i=(n&&n.info)||{},j=s.jobs||{},pt=s.ports||{},out=[],off=((SV.d&&SV.d.core_off)||{})[n?n.id:'']||[];
 [['wg','wireguard'],['awg','amneziawg'],['hy2','hysteria2']].forEach(function(c){if(!n)return;var sv=(i.services||[]).filter(function(x){return x.key==c[1]})[0],port=pt[c[0]]||i[c[0]+'_port'];
  if(port||sv)out.push([c[0],protoName(c[0]),!n.enabled||off.indexOf(c[0])>=0?'':sv&&!sv.active?'r':'g'])});
 if(j.xray_on)out.push(['xray','Xray','g']);return out}
// one server as a row, the same on the dashboard and here: name and place, what it is for, its load, its cores
function srvRow(s,full){var on=srvUp(s),todo=srvTodo(s),x=statsOf(s),n=s.node,role=s.local?t('Panel'):isIr(s)?t('Tunnels'):n&&n.enabled?N(n.users||0)+' '+t('users'):t('Agent only'),
  bar=function(l,p){return '<span class="mini '+lvOf(p)+'"><small class="ltr">'+l+'</small><i><s style="width:'+Math.round(p)+'%"></s></i><b class="tech">'+N(Math.round(p))+'%</b></span>'};
 return '<button type="button" class="srvl-r'+(on?'':' off')+'" data-k="'+esc(s.key)+'"><span class="srvl-n"><span class="dot '+(todo[0]?todo[0][0]:'g')+'"></span>'+flagOf(s.cc)+'<b dir="auto">'+esc(s.name)+'</b><span class="srvl-u">'+role+'</span></span>'+
  (on&&x?'<span class="srvl-m">'+bar('CPU',+x.cpu||0)+bar('RAM',pc(x.mem_used,x.mem_total))+bar('Disk',pc(x.disk_used,x.disk_total))+'</span>':'<span class="srvl-w">'+t(on?'No numbers yet':'Not connected')+'</span>')+
  '<span class="srvl-t">'+(todo.length&&on?kBadge(todo[0][1]+(todo.length>1?' +'+N(todo.length-1):''),todo[0][0]):'')+(full?coresOf(s).filter(function(c){return c[2]}).map(function(c){return '<span class="srvl-c '+c[2]+' ltr">'+c[1]+'</span>'}).join(''):'')+'</span></button>'}
// a server's window, from anywhere
function goServer(k){S.openSrv=k;if(S.page=='nodes')route();else location.hash='#nodes'}

// ---- the page
function srvLoad(quiet){var also=function(u){return api('GET',u).catch(function(e){console.warn(e);return null})};
 return Promise.all([api('GET','/api/servers'),also('/api/nodes'),also('/api/tunnels')]).then(function(r){SV.d=r[0];if(r[1])S.nodes=r[1];if(r[2])TN.d=r[2];if(S.page=='nodes')srvDraw();srvAgain();srvWait();return SV.d})
 .catch(function(e){if(quiet){console.warn(e);return SV.d}var g=$('#svp_g');if(g&&!SV.d)g.innerHTML=kPanel(t('Servers'),kEmpty('warn',t('Could not load'),t(e.message||''),'<button type="button" class="b2" onclick="srvLoad()">'+t('Try again')+'</button>'),{open:1});fail(e)})}
// the server open in its window follows the new data (unless something is being typed there)
function srvAgain(){var m=$('#srvm');if(m&&modalOn()&&!m.dataset.dirty&&!typingIn(m)&&srvFind(m.dataset.key))srvOpen(m.dataset.key,1)}
function pNodes(){$('#pg').innerHTML='<div class="ku">'+kuHead('nodes',t('Servers'),t('Each server is added with one command and gets only the cores you choose.'),'<button type="button" class="btn" onclick="srvAdd()">'+ic('plus',15)+'<span>'+t('Add server')+'</span></button>')+
  '<div id="svp_sum">'+kuStats([[t('Online'),'—'],[t('Needs a look'),'—'],[t('Not connected'),'—'],[t('Update ready'),'—']])+'</div><div id="svp_clash"></div><div id="svp_g">'+skel()+'</div></div>';
 $('#svp_g').onclick=function(e){var b=e.target.closest('[data-k]');if(b){SV.tab='base';srvOpen(b.dataset.k)}};
 if(SV.d)srvDraw();srvLoad().then(function(){var k=S.openSrv;S.openSrv='';if(k&&srvFind(k)){SV.tab='base';srvOpen(k)}});autoRefresh(function(){srvLoad(true)})}
function srvDraw(){var g=$('#svp_g'),d=SV.d;if(!g||!d)return;var cl=d.clashes||[],list=(d.servers||[]).slice().sort(srvOrder),up=list.filter(srvUp),off=list.length-up.length,todo=up.filter(function(s){return srvTodo(s).length}).length,upd=list.filter(function(s){return s.agent&&s.agent.can_update}).length,
  box=function(title,l){return kPanel(t(title),l.length?'<div class="srvl">'+l.map(function(s){return srvRow(s,1)}).join('')+'</div>':kEmpty('nodes',t('No server yet')),{open:1,act:'<small class="muted">'+N(l.length)+'</small>'})};
 $('#svp_sum').innerHTML=kuStats([[t('Online'),kTech(N(up.length)+' / '+N(list.length)),off?'':'g'],[t('Needs a look'),N(todo),todo?'y':''],[t('Not connected'),N(off),off?'r':''],[t('Update ready'),N(upd),upd?'y':'']]);
 $('#svp_clash').innerHTML=cl.length?'<div class="warnbox clash"><div><b>'+t('Port clash')+'</b>'+cl.map(function(c){return '<p>'+kTech('UDP '+c.port)+' '+t('is used by')+' '+c.users.map(function(u){return '<bdi>'+esc(u.name)+'</bdi> ('+kTech(protoName(u.proto))+')'}).join('، ')+'</p>'}).join('')+
  '<p class="hint">'+t('One Iran server cannot carry the same port to two servers. «Fix» moves the later one.')+'</p></div><button type="button" class="btn wn" onclick="srvFixPorts()">'+t('Fix ports')+'</button></div>':'';
 g.innerHTML=box('Abroad servers',list.filter(function(s){return !isIr(s)}))+box('Iran servers',list.filter(isIr))}
// the servers again after an action: this page redraws, elsewhere only the data is fetched
function loadNodes(){return srvLoad(true).then(function(){if(window.svcReload)svcReload()})}

function srvFixPorts(){kAsk(t('WireGuard and AmneziaWG files of that server must be downloaded again. Continue?'),t('Fix ports'),t('Fix ports'),0,{warn:1}).then(function(ok){if(!ok)return;toast(t('Checking…'),'i');
 return api('POST','/api/servers/fix-ports').then(function(r){var m=r.moved||[];
  modal(mhead(t(m.length?'Ports moved':'No clash'))+(m.length?m.map(function(x){return kRow('<bdi>'+esc(x.server)+'</bdi> · '+kTech(protoName(x.proto)),x.error?'<span class="ferr">'+esc(t(x.error))+'</span>':kTech(x.old+' → '+x.new),kBadge(t(x.ok?'Done':'Failed'),x.ok?'g':'r'))}).join(''):'<p>'+t('Everything looks fine')+'</p>')+mfoot('','',{no:'Close'}));return loadNodes()})}).catch(fail)}

// ---- the VPN port of a core on one server (the pages of the cores)
// another server (or another core here) that already uses the port the admin types
function srvPortClash(key,proto,v){var p=+unN(String(v));if(!(p>0&&p<65536&&Math.floor(p)==p))return t('A port is 1-65535');var hit='';
 ((SV.d&&SV.d.servers)||[]).forEach(function(x){var ps=x.ports||{};Object.keys(ps).forEach(function(k){if(+ps[k]==p&&!(x.key==key&&k==proto))hit=x.name+' ('+protoName(k)+')'})});
 return hit?t('Already used by')+' '+hit+': '+t('pick another port'):''}
