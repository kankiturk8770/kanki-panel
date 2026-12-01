// Kanki Panel: the whole panel script.

// ==================================================================== users form, VPN overview
// the VPN services page (Kanki VPN | Xray), node types and the services part of the user form
// ---- Xray and DNS servers: repair, a quick health view, and the protocol for every user
function srvData(kind){return kind=='xray'?XR.d:DN.d}
function srvReload(kind){if(kind=='xray')xrLoad(true);if(kind=='dns')dnsLoad(true)}
function srvRepair(kind,id){toast(t('Checking…'));
 api('POST','/api/'+kind+'/servers/'+encodeURIComponent(id)+'/repair').then(function(r){
  toast(t(r.waiting?'Repair sent: the server has not reported for a while, it is repaired as soon as it is back':'Repair sent: the server restarts it within a few seconds'));
  setTimeout(function(){srvReload(kind)},9000)}).catch(fail)}
function srvHealth(kind,id){var d=srvData(kind),x=d&&(d.servers||[]).filter(function(s){return s.server==id})[0];if(!x)return;
 var st=x.status||{},age=x.status_at?Math.max(0,Math.floor(Date.now()/1000-x.status_at)):-1,fresh=age>=0&&age<=60,
  errs=[st.deploy_error,st.error].concat(st.errors||[]).filter(Boolean),rows=[];
 rows.push([t('Service'),st.active?'<span class="badge g">'+t('Running')+'</span>':'<span class="badge r">'+t(x.status_at?'Not running':'Waiting for the server…')+'</span>']);
 rows.push([t('Last report'),age<0?t('never'):'<span style="color:'+(fresh?'var(--ok)':'var(--bad)')+'">'+ago(x.status_at)+'</span>']);
 if(kind=='xray'){if(st.core)rows.push(['Xray','<span class="ltr">'+esc(st.core)+'</span>']);
  var ib=(d.inbounds||[]).filter(function(i){return i.server==id}),on=ib.filter(function(i){return i.enabled}).length;
  rows.push([t('Inbounds'),N(on)+' / '+N(ib.length)]);rows.push([t('Online now'),N((st.online||[]).length)]);
  rows.push(['SSL',x.domain?(st.ssl||(st.certs||[]).length?'<span class="badge g">✓</span>':'<span class="badge y">'+t('waiting')+'</span>'):'—'])}
 else{var q=st.q||{};if(st.version)rows.push([t('Version'),'<span class="ltr">v'+esc(st.version)+'</span>']);
  rows.push([t('Queries'),N(q.total||0)]);rows.push([t('Connections'),N(st.conns||0)]);rows.push([t('Allowed addresses'),N(st.allowed||0)]);
  // other sites: answered by the exit through the tunnel (relay), directly from abroad, or by the data center's DNS
  if(q.exit||q.direct||q.local)rows.push([t('Other sites answered by'),[[q.exit,'Exit through the tunnel'],[q.direct,'DNS abroad'],[q.local,'Data center DNS']].filter(function(a){return a[0]}).map(function(a){return t(a[1])+' '+N(a[0])}).join(' · ')]);
  rows.push(['SSL',st.ssl?'<span class="badge g">✓</span>':st.ssl_error?'<span class="badge r">'+t('error')+'</span>':'<span class="badge y">'+t('waiting')+'</span>'])}
 // ports of this service that another program holds (Caddy, nginx … from an earlier setup)
 var tk=st.taken||[],fr=tk.filter(function(p){return p.free}).map(function(p){return p.unit}).filter(function(u,i,a){return a.indexOf(u)==i});
 var tkHtml=tk.length?'<div class="warnbox" style="margin-top:10px"><b>'+t('Ports taken by another program')+'</b><br>'+tk.map(function(p){
   return '<span class="ltr">'+p.port+'/'+p.proto+'</span> · '+esc(p.prog)+(p.unit?' <span class="ltr">('+esc(p.unit)+')</span>':'')+
    ((p.serves||[]).length?'<br><small>'+t('It serves')+': <span class="ltr">'+esc(p.serves.join(', '))+'</span></small>':'')+
    (p.free?'':'<br><small>'+esc(t(p.why||''))+'</small>')}).join('<br>')+'</div>'+
  (fr.length&&x.server!='local'?'<button class="b2 bd" style="width:100%;margin-top:8px" id="hl_free">'+t('Free the ports')+' ('+esc(fr.join(', '))+')</button>':''):'';
 modal(mhead(t('Health'),x.name||x.server)+'<div class="list">'+rows.map(function(r){return '<div class="li"><span>'+r[0]+'</span><span>'+r[1]+'</span></div>'}).join('')+'</div>'+tkHtml+
  (errs.length?'<div class="warnbox ltr" style="margin-top:10px">'+errs.map(esc).join('<br>')+'</div>':'')+
  (!fresh?'<p class="muted" style="margin-top:10px">'+t('The server is not reporting: check that it is on and that its agent runs, then press Repair')+'</p>':'')+
  '<div id="hl_fw"></div>'+
  '<div class="g2" style="margin-top:12px"><button class="btn" onclick="closeModal();srvRepair(\''+kind+'\',\''+esc(id)+'\')">↻ '+t('Repair')+'</button>'+
  '<button class="b2" id="hl_ssl">'+t('Try SSL again')+'</button></div>');
 $('#hl_ssl').onclick=function(){var b=this;b.disabled=true;api('POST','/api/tunnels/servers/'+encodeURIComponent(id)+'/ssl-retry').then(function(){toast(t('Sent: the server tries SSL again within a minute'))}).catch(function(e){b.disabled=false;fail(e)})};
 srvFirewall(id,$('#hl_fw'));
 var fb=$('#hl_free');if(fb)fb.onclick=function(){
  var sites=[];tk.forEach(function(p){if(p.free)(p.serves||[]).forEach(function(s){if(sites.indexOf(s)<0)sites.push(s)})});
  var msg=t('Stop and turn off __U__ on this server? Then __S__ takes its ports.').replace('__U__',fr.join(', ')).replace('__S__',kind=='xray'?'Xray':'Kanki DNS')+
   (sites.length?'\n\n'+t('These sites go down with it')+': '+sites.join(', '):'')+'\n\n'+t('To bring it back')+': systemctl enable --now '+fr.join(' ');
  if(!confirm(msg))return;
  api('POST','/api/tunnels/servers/'+encodeURIComponent(id)+'/free-ports',{units:fr}).then(function(){closeModal();toast(t('Sent: the server frees the ports on its next report (a few seconds)'))}).catch(fail)}}
// the firewall of a server: ports Kanki opened (closed again when what needed them is removed), and open
// ports nothing uses any more (opened by an older version for something deleted since, or by hand)
var FW_NAMES={tunnels:'Tunnels',dns:'Kanki DNS',xray:'Xray',kmix:'KANKI MIX',subsrv:'Subscription link',acme:'SSL (port 80)'};
function srvFirewall(id,box){if(!box)return;api('GET','/api/tunnels/servers/'+encodeURIComponent(id)+'/firewall').then(function(f){if(!f||!box.isConnected)return;
 var own=f.owners||{},un=f.unused||[],keys=Object.keys(own);if(!keys.length&&!un.length)return;
 box.innerHTML='<div class="box" style="margin-top:10px;padding:10px 12px"><b>'+t('Firewall (ufw)')+'</b>'+
  (keys.length?'<div class="list" style="margin-top:6px">'+keys.map(function(k){return '<div class="li"><span>'+esc(t(FW_NAMES[k]||k))+'</span><span class="ltr">'+esc((own[k]||[]).join(' · '))+'</span></div>'}).join('')+'</div>':'')+
  (un.length?'<div class="warnbox" style="margin-top:8px"><b>'+t('Open ports that nothing uses')+'</b><br><span class="ltr">'+esc(un.join(' · '))+'</span><br><small>'+t('Opened earlier for something that was deleted, or by hand. SSH is never closed.')+'</small></div>'+
   '<button class="b2 bd" style="width:100%;margin-top:8px" id="fw_close">'+t('Close these ports')+' ('+N(un.length)+')</button>':'')+'</div>';
 var b=$('#fw_close');if(b)b.onclick=function(){if(!confirm(t('Close these ports in the firewall of this server?')+'\n\n'+un.join(', ')))return;b.disabled=true;
  api('POST','/api/tunnels/servers/'+encodeURIComponent(id)+'/firewall',{rules:un}).then(function(){toast(t('Sent: the server closes them on its next report (a few seconds)'))}).catch(function(e){b.disabled=false;fail(e)})}}).catch(function(){})}
function protoAll(p,add){var nm=p=='xray'?'Xray':'DNS';
 if(!confirm(t(add?'Turn on __P__ for ALL users? Every user gets it in the subscription.':'Turn off __P__ for ALL users? It leaves every subscription.').replace('__P__',nm)))return;
 toast(t('Checking…'));
 api('POST','/api/protocols/'+p+'/'+(add?'assign-all':'unassign-all')).then(function(r){toast(t('Done')+' · '+N(r.changed||0)+' '+t('users changed'));
  srvReload(p);if(S.page=='users')loadUsers()}).catch(fail)}

// ---------------------------------------------------------------- the VPN services page: Kanki VPN | Xray
function p_vpn(){$('#pg').innerHTML='<div class="ku">'+kuHead('cores',t('VPN & cores'),t('Every core your users get, each on its own card'))+'<div id="vh_s"></div><div id="vh_g">'+skel()+'</div>'+
  '<section class="card kv-svc"><div class="kc-h"><div><h3>'+t('Tools & background services')+'</h3><small class="muted">'+t('Start, stop or restart the VPN services')+'</small></div></div>'+
  '<a class="kv-tool" href="#xray/inbounds" style="--pc:'+PCOL.xray+'"><span class="cci">'+ic('security',18)+'</span><span><b>'+t('Anti-DPI inbounds')+'</b><small>'+t('REALITY, CDN and the other presets of the Xray inbound editor')+'</small></span><span class="kv-go" aria-hidden="true">'+ic('chev',16)+'</span></a>'+
  '<a class="kv-tool" href="#tunnels" style="--pc:'+PCOL.awg+'"><span class="cci">'+ic('tunnel',18)+'</span><span><b>'+t('Anti-DPI transports')+'</b><small>'+t('Tunnels between your servers that filters cannot see')+'</small></span><span class="kv-go" aria-hidden="true">'+ic('chev',16)+'</span></a>'+
  '<div id="svcs" class="svcs"><span class="muted">'+t('Loading…')+'</span></div></section></div>';
 $('#svcs').onclick=function(e){var b=e.target.closest('[data-svc]');if(b&&!b.disabled)svc(b.dataset.svc,b.dataset.act)};sysSvcLoad();
 var go=function(){Promise.all([api('GET','/api/nodes').catch(function(){return []}),api('GET','/api/overview').catch(function(){return {}}),api('GET','/api/xray').catch(function(){return null}),api('GET','/api/dns').catch(function(){return null})]).then(function(r){if(S.page!='vpn')return;S.nodes=r[0]||[];if(r[2])XR.d=r[2];if(r[3])DN.d=r[3];vhGrid(r[0]||[],r[1]||{},r[2],r[3])})};
 go();clearInterval(S.timer);S.timer=setInterval(function(){if(document.visibilityState=='visible'&&!$('#modal').classList.contains('on'))go()},refreshMs())}
// one card per core (3.34): status, servers running it and users; the whole card opens the core's own page
function vhGrid(nodes,o,xr,dn){var el=$('#vh_g');if(!el)return;var pr=o.protocols||{};
 var up=function(n){return n.id=='local'||n.online},num=function(v){return v!=null&&v!==''&&+v>0};
 // servers that run a core (the agent reports its port) and how many of them are up
 var on=function(k){var l=nodes.filter(function(n){return num((n.info||{})[k])});return [l.filter(up).length,l.length]};
 var K=[['wg','WireGuard','shield2','Standard and fast; through Iran only',on('wg_port')],['awg','AmneziaWG','security','WireGuard with hidden packets; direct or through Iran',on('awg_port')],
  ['hy2','Hysteria2','globe','QUIC, fast on weak internet',on('hy2_port')],['kmix','KANKI MIX','game','Kanki\'s own game protocol, low ping',on('kmix_port')]];
 var card=function(href,col,icon,name,sub,st,stats){return '<a class="ccard" href="'+href+'" style="--pc:'+col+'"><div class="cc1"><span class="cci">'+ic(icon,20)+'</span><span class="ccs '+st[0]+'"><i></i>'+st[1]+'</span></div>'+
  '<b class="ccn">'+name+'</b><small class="ccd">'+t(sub)+'</small><div class="ccst">'+stats.map(function(x){return '<div><small>'+x[0]+'</small><b class="ltr">'+x[1]+'</b></div>'}).join('')+'</div></a>'};
 var state=function(u,all){return all==0?['n',t('Not installed')]:u==all?['g',t('Running')]:u==0?['r',t('Down')]:['y',t('Partly down')]};
 // (3.57) three groups: the game cores, the VPN cores, the services; each card as tall as the others
 var by={};K.forEach(function(c){var u=c[4][0],all=c[4][1];by[c[0]]=card('#'+c[0],PCOL[c[0]],c[2],c[1],c[3],state(u,all),[[t('Servers'),N(u)+' / '+N(all)],[t('Users'),N(pr[c[0]]||0)]])});
 var sv='';
 if(xr){var act=xr.inbounds.filter(function(x){return x.enabled&&!x.state}).length;
  sv+=card('#xray/status',PCOL.xray,'xray','Xray','VLESS · VMess · Trojan · Shadowsocks',xr.on?(act?['g',t('Running')]:['y',t('No inbound')]):['r',t('Off')],[[t('Inbounds'),N(act)+' / '+N(xr.inbounds.length)],[t('Online now'),N((xr.online||[]).length)]])}
 if(dn){var run=dn.servers.filter(function(x){return x.status&&x.status.active}).length;
  sv+=card('#dns/overview',PCOL.dns,'dns','Kanki DNS','Private DNS for sanctioned sites',dn.on?(run?['g',t('Running')]:['y',t('No server')]):['r',t('Off')],[[t('Servers'),N(run)+' / '+N(dn.servers.length)],[t('Users'),N(dn.users||0)]])}
 var grp=function(title,keys,extra){var c=keys.map(function(k){return by[k]||''}).join('')+(extra||'');return c?'<section class="cgrp"><h3 class="cgrp-h">'+t(title)+'</h3><div class="cgrid">'+c+'</div></section>':''};
 el.innerHTML=grp('Game cores',['kmix'])+grp('VPN cores',['wg','awg','hy2'])+grp('Services',[],sv);
 var ups=nodes.filter(up).length,s=$('#vh_s');
 var ex=nodes.filter(function(n){return n.enabled!==false&&n.role!='panel'&&n.role!='iran'}),exUp=ex.filter(up).length;
 if(s)s.innerHTML=kuStats([[t('VPN exits online'),N(exUp)+' / '+N(ex.length),exUp<ex.length?'warn':'ok'],[t('Online now'),N(o.online||0),'ok'],[t('Total traffic'),'<span class="ltr">'+N(o.traffic_gb||0)+' GB</span>'],[t('Users'),N(o.users||0)]])}

// ---------------------------------------------------------------- user form: tier, cores and servers (3.78)
// Three nested tiers: BASIC (Xray + Hysteria2), PRO (+ AmneziaWG + WireGuard), VIP (every core and the Kanki app).
// Picking a tier ticks its default cores (each can still be switched by hand); a core outside the tier is locked
// (the server refuses it too). Servers: «Auto» = every server tagged for the tier; a tap on one picks them by hand.
var TIER_KEYS=['basic','pro','vip'];
// (3.80) the plain tier names (no coloured balls); beside a user's name the tier is its crown alone (crown())
// 3.82: the three strict tiers by what they are (the keys basic / pro / vip stay)
var TIER_NAMES={basic:'V2Ray',pro:'آمنزیا و وایرگارد',vip:'Kanki VPN'};
var TIER_SHORT={basic:'V2Ray',pro:'آمنزیا/وایرگارد',vip:'Kanki VPN'};
var TIER_CORES={basic:['xray','hy2'],pro:['awg','wg'],vip:['xray','hy2','kmix','awg','wg','dns']};
// an account from before 3.82 keeps its tier's older, wider set while it stays in that tier (PRO still had V2Ray)
var TIER_WIDE={basic:['xray','hy2'],pro:['xray','hy2','awg','wg'],vip:['xray','hy2','kmix','awg','wg','dns']};
var UF_KEEP=null,UF_HAD=[];
var TIER_HINT={basic:'Xray · Hy2',pro:'AWG · WG',vip:'App · MIX · DNS'};
// the names before 3.78 still read: v2ray = basic, gaming / game = pro, combo = vip
function tierKey(k){k=String(k||'').toLowerCase();return k=='v2ray'?'basic':(k=='gaming'||k=='game')?'pro':k=='combo'?'vip':(TIER_CORES[k]?k:'')}
// 3.80: the three tier crowns (the same drawing in the panel, the mini app and the subscription page): Silver = V2Ray,
// Orange = PRO, jeweled Gold = VIP. Their gradients live once in KC_DEFS (an off-screen <svg> put in the page once).
var KC_DEFS='<svg width="0" height="0" style="position:absolute;width:0;height:0;overflow:hidden" aria-hidden="true" focusable="false"><defs>'+
 '<linearGradient id="kcg-basic" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#F8FAFC"/><stop offset=".5" stop-color="#CBD5E1"/><stop offset="1" stop-color="#94A3B8"/></linearGradient>'+
 '<linearGradient id="kcg-pro" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#FED7AA"/><stop offset=".45" stop-color="#FB923C"/><stop offset="1" stop-color="#F97316"/></linearGradient>'+
 '<linearGradient id="kcg-vip" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#FDE047"/><stop offset=".5" stop-color="#FBBF24"/><stop offset="1" stop-color="#F59E0B"/></linearGradient>'+
 '</defs></svg>';
var KC_NAME={basic:'V2Ray',pro:'آمنزیا و وایرگارد',vip:'Kanki VPN'};
function crown(k,sz){k=k=='pro'||k=='vip'?k:'basic';var s=sz||16,g='url(#kcg-'+k+')',ed={basic:'#64748B',pro:'#C2410C',vip:'#B45309'}[k],n=KC_NAME[k];
 var h='<svg class="kc kc-'+k+'" width="'+s+'" height="'+s+'" viewBox="0 0 24 24" role="img" aria-label="'+n+'"><title>'+n+'</title>'+
  '<path d="M3.2 8.7 7.5 12.4 12 5.6l4.5 6.8 4.3-3.7-1.6 8.6H4.8z" fill="'+g+'" stroke="'+ed+'" stroke-width=".9" stroke-linejoin="round"/>'+
  '<rect x="4.4" y="17.3" width="15.2" height="2.8" rx="1.2" fill="'+g+'" stroke="'+ed+'" stroke-width=".9"/>'+
  '<circle cx="3.2" cy="7.9" r="1.6" fill="'+g+'" stroke="'+ed+'" stroke-width=".6"/><circle cx="12" cy="4.4" r="1.7" fill="'+g+'" stroke="'+ed+'" stroke-width=".6"/><circle cx="20.8" cy="7.9" r="1.6" fill="'+g+'" stroke="'+ed+'" stroke-width=".6"/>'+
  '<path d="M7.6 14.6h8.8" stroke="#fff" stroke-opacity=".35" stroke-width=".8" stroke-linecap="round"/>';
 if(k=='vip')h+='<circle cx="12" cy="4.4" r=".85" fill="#F43F5E"/><circle cx="3.2" cy="7.9" r=".75" fill="#34D399"/><circle cx="20.8" cy="7.9" r=".75" fill="#38BDF8"/>'+
  '<circle cx="8" cy="18.7" r=".9" fill="#34D399"/><rect x="11.15" y="17.85" width="1.7" height="1.7" rx=".3" transform="rotate(45 12 18.7)" fill="#F43F5E"/><circle cx="16" cy="18.7" r=".9" fill="#38BDF8"/>'+
  '<circle cx="11.6" cy="4" r=".3" fill="#fff"/>';
 return h+'</svg>'}
function kcDefs(){if(!document.getElementById('kc-defs')){var d=document.createElement('div');d.id='kc-defs';d.innerHTML=KC_DEFS;document.body.appendChild(d)}}
if(document.body)kcDefs();else document.addEventListener('DOMContentLoaded',kcDefs);
function tierCrown(k,sz){k=tierKey(k)||'vip';return '<span class="ucr" title="'+TIER_SHORT[k]+'">'+crown(k,sz||17)+'</span>'}
function tierBadge(k){k=tierKey(k)||'vip';return '<span class="tb tb-'+k+'" dir="auto">'+TIER_SHORT[k]+'</span>'}
function nodeTiers(n){var l=(n&&n.allowed_tiers)||[];l=l.map(tierKey).filter(Boolean);return l.length?l:TIER_KEYS.slice()}
var UF_CORES=[['xray','Xray','xray'],['hy2','Hysteria2','globe'],['awg','AmneziaWG','security'],['wg','WireGuard','shield2'],['kmix','KANKI MIX','game'],['dns','Kanki DNS','dns']];
function tierOfProtos(protos){var ps=protos.filter(Boolean);
 if(!ps.length||ps.some(function(p){return TIER_WIDE.pro.indexOf(p)<0}))return 'vip';
 return ps.some(function(p){return p=='wg'||p=='awg'})?'pro':'basic'}
function ufServices(protos,un,tier,strict){tier=tierKey(tier)||(protos.length?tierOfProtos(protos):'');UF_KEEP=strict===false&&tier?tier:null;UF_HAD=protos.slice();
 // only servers that carry users (never the panel-only machine or an Iran entry)
 var nodes=(S.nodes||[]).filter(function(n){return n.role!='panel'&&n.role!='iran'});
 // a new user: the «New user» default tier with exactly its cores (never every core by default)
 if(!tier){tier=tierKey((S.me&&S.me.default_tier)||'vip')||'vip';protos=TIER_CORES[tier].slice()}
 var has=function(p){return protos.indexOf(p)>=0};
 var h='<div class="uf-sec"><label class="f" id="uf_tl">'+t('Subscription tier')+'</label>'+
  '<div class="uf-tier" id="uf_tier" role="radiogroup" aria-labelledby="uf_tl">'+TIER_KEYS.map(function(k){
   return '<button type="button" role="radio" data-tier="'+k+'" aria-checked="'+(k==tier)+'" class="tier-'+k+(k==tier?' on':'')+'"><b dir="auto">'+crown(k,15)+' '+TIER_NAMES[k]+'</b><small dir="ltr">'+TIER_HINT[k]+'</small></button>'}).join('')+'</div></div>'+
  // (3.79) the cores: only the user's own by default (compact chips, whole names), the others behind one toggle
  '<div class="uf-sec"><label class="f" id="uf_cl">'+t('Cores of this user')+'</label><div class="uf-cores" id="uf_cores" role="group" aria-labelledby="uf_cl">'+UF_CORES.map(function(c){
   return '<label class="uf-core" style="--pc:'+(PCOL[c[0]]||'var(--a)')+'" data-core="'+c[0]+'"><span class="ni">'+ic(c[2],15)+'</span><span class="nm"><b dir="ltr">'+c[1]+'</b><small class="uf-out">'+t('Outside the tier')+'</small></span>'+
    '<span class="sw"><input type="checkbox" class="f_pr" value="'+c[0]+'" '+(has(c[0])?'checked':'')+' aria-label="'+esc(c[1])+'"><span></span></span></label>'}).join('')+'</div>'+
   '<button type="button" class="uf-more" id="uf_cmore" aria-expanded="false" aria-controls="uf_cores"></button></div>'+
  // (3.79) the servers: a one-line summary (flags + «Auto (by tier)» or the chosen ones), the grid behind «Change servers»
  (nodes.length?'<div class="uf-sec"><div class="uf-sh"><label class="f" id="uf_sl">'+t('Servers')+'</label><button type="button" class="uf-more" id="uf_smore" aria-expanded="false" aria-controls="uf_sbox">'+t('Change servers')+' ▾</button></div>'+
   '<div class="uf-ssum" id="uf_ssum"></div>'+
   '<div class="uf-sbox" id="uf_sbox" hidden><button type="button" class="uf-auto'+(un.length?'':' on')+'" id="uf_auto" aria-pressed="'+(!un.length)+'">'+t('Auto (by tier)')+'</button>'+
   '<div class="uf-srvs" id="uf_srvs" role="group" aria-labelledby="uf_sl" data-auto="'+(un.length?'0':'1')+'">'+nodes.map(function(n){var tg=nodeTiers(n);
    return '<label class="uf-srv" data-tiers="'+tg.join(',')+'" data-acc="'+(n.accept_all!==false?'1':'0')+'"><input type="checkbox" class="f_nd" value="'+esc(n.id)+'" '+(un.indexOf(n.id)>=0?'checked':'')+'>'+
     '<span class="fl">'+(n.cc?flagOf(n.cc):'🌐')+'</span><span class="nm"><b>'+esc(n.name)+'</b><small dir="auto">'+tg.map(function(k){return TIER_SHORT[k]}).join(' · ')+'</small></span></label>'}).join('')+'</div></div></div>':'');
 setTimeout(ufWire,0);return h}
function ufTier(){var b=$('#uf_tier [aria-checked=true]');return b?b.dataset.tier:'vip'}
// the servers the account is on: «Auto» = []; else the ticked ones
function ufNodes(){var g=$('#uf_srvs');if(!g||g.dataset.auto=='1')return [];return $$('.f_nd',g).filter(function(x){return x.checked}).map(function(x){return x.value})}
function ufWire(){if(!$('#uf_tier'))return;
 var mark=function(){var k=ufTier(),set=(k===UF_KEEP?TIER_WIDE:TIER_CORES)[k];$$('.uf-core').forEach(function(c){var x=$('.f_pr',c),out=set.indexOf(c.dataset.core)<0;
  if(out)x.checked=false;x.disabled=out;c.classList.toggle('on',x.checked);c.classList.toggle('out',out)});
  var g=$('#uf_srvs');if(!g)return;var auto=g.dataset.auto=='1';
  $$('.uf-srv',g).forEach(function(l){var x=$('.f_nd',l),fits=l.dataset.tiers.split(',').indexOf(k)>=0;
   if(auto)x.checked=fits&&l.dataset.acc=='1';l.classList.toggle('on',x.checked);l.classList.toggle('dim',!fits)});
  var a=$('#uf_auto');if(a){a.classList.toggle('on',auto);a.setAttribute('aria-pressed',auto)}
  // the summary under «Servers»: the flags (and names when picked by hand) of the servers the user is on
  var sm=$('#uf_ssum');if(sm){var on=$$('.uf-srv',g).filter(function(l){return $('.f_nd',l).checked});
   sm.innerHTML=(auto?'<span class="uf-chip auto">'+t('Auto (by tier)')+'</span>':'')+(on.length?on.map(function(l){var f=$('.fl',l).textContent,nm=$('.nm b',l).textContent;
    return '<span class="uf-chip" title="'+esc(nm)+'"><span class="fl">'+f+'</span>'+(auto?'':'<bdi>'+esc(nm)+'</bdi>')+'</span>'}).join(''):'<span class="uf-chip none">—</span>')}};
 $$('#uf_tier [data-tier]').forEach(function(b){b.onclick=function(){var k=b.dataset.tier;
  $$('#uf_tier [data-tier]').forEach(function(x){var on=x==b;x.classList.toggle('on',on);x.setAttribute('aria-checked',on)});
  // back on the tier an older account has: its own cores again (never a silent loss of its V2Ray)
  var set=k===UF_KEEP?UF_HAD:TIER_CORES[k];$$('.uf-core .f_pr').forEach(function(x){x.checked=set.indexOf(x.value)>=0});mark()}});
 // «Other cores (+N)»: how many cores are not on; open = every core with its switch
 var coresMore=function(){var b=$('#uf_cmore'),box=$('#uf_cores');if(!b||!box)return;var open=box.classList.contains('open'),n=$$('.uf-core',box).filter(function(c){return !c.classList.contains('on')}).length;
  b.hidden=!n&&!open;b.setAttribute('aria-expanded',open);b.textContent=open?t('Fewer')+' ▴':t('Other cores')+' (+'+N(n)+') ▾'};
 var cm=$('#uf_cmore');if(cm)cm.onclick=function(){$('#uf_cores').classList.toggle('open');coresMore()};
 $$('.uf-core .f_pr').forEach(function(x){x.addEventListener('change',coresMore)});
 $$('#uf_tier [data-tier]').forEach(function(b){b.addEventListener('click',coresMore)});
 var smb=$('#uf_smore');if(smb)smb.onclick=function(){var bx=$('#uf_sbox'),open=bx.hidden;bx.hidden=!open;smb.setAttribute('aria-expanded',open);smb.textContent=open?t('Fewer')+' ▴':t('Change servers')+' ▾'};
 $$('.uf-core .f_pr').forEach(function(x){x.addEventListener('change',mark)});
 var g=$('#uf_srvs');if(g){$$('.f_nd',g).forEach(function(x){x.addEventListener('change',function(){g.dataset.auto='0';mark()})});
  var a=$('#uf_auto');if(a)a.onclick=function(){g.dataset.auto='1';mark()}}
 mark();coresMore()}

