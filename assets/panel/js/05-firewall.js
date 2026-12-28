// ==================================================================== firewall
// The one place for the firewall of every server: its switch, the ports that are open and what each one is for, the ones
// nothing uses, and the rules made by hand. The ports themselves are changed where they belong (a core, an inbound, a
// tunnel); the old one closes by itself.
var FW={d:null,open:{},tun:{}};
var FW_NOTE={'rolled back: the panel did not see this server working with the firewall on':'Turned off again: the panel did not see this server working with the firewall on',
 'the panel could not reach this server\'s VPN part with the firewall on':'Turned off again: the panel could not reach this server\'s VPN part with the firewall on',
 'a tunnel of this server did not come back with the firewall on':'Turned off again: a tunnel of this server did not come back with the firewall on',
 'ufw was turned off on the server':'Turned off on the server itself (ufw disable)','ufw is not installed and could not be installed':'ufw could not be installed on this server'};
// what a port is for: its name, the page that sets it, its group
var FW_FOR={ssh:['SSH','','sys'],panel:['Panel','','sys'],web:['Web server','','sys'],node:['Link to the panel','','sys'],subsrv:['Subscription links','settings','sys'],subdomain:['Subscription links','settings','sys'],cdn:['Panel CDN domain','settings','sys'],
 acme:['SSL certificates','','sys'],cert:['SSL certificates','','sys'],'subsrv-acme':['SSL certificates','','sys'],
 xray:['Xray','xray/inbounds','vpn'],wg:['WireGuard','wg/servers','vpn'],awg:['AmneziaWG','awg/servers','vpn'],hy2:['Hysteria2','hy2/servers','vpn'],vpn:['VPN','','vpn'],kernel:['VPN','','vpn'],
 tunnel:['Tunnel','tunnels','tun'],tunnels:['Tunnel','tunnels','tun'],controller:['Tunnel controller','','tun'],nat:['Forwarded port','','tun']};
var FW_GRP=[['sys','System and panel','nodes'],['vpn','VPN cores','shield2'],['tun','Tunnels','tunnel']];
function fwWhy(w){w=w||[];return w.filter(function(x){return x!='vpn'&&x!='nat'&&x!='kernel'})[0]||w[0]||''}
// its state: the colour, two words, the sentence under them
function fwState(x){
 if(!x.online)return ['','Not connected','This is what the server said last'];
 if(x.want&&x.on&&x.confirmed)return ['g','On','Only the ports below are open'];
 if(x.want&&x.on)return ['y','Checking…','The panel checks that everything still works'];
 if(x.want)return ['y','Turning on…',''];
 if(x.note)return ['r','Off',FW_NOTE[x.note]||x.note];
 if(x.active)return ['y','Managed outside the panel','The own firewall of the server (ufw) is on, with rules the panel did not make. Turn the switch on to let the panel manage it.'];
 return ['r','Off','Every port of this server can be reached']}
window.p_firewall=function(){FW.open={};
 $('#pg').innerHTML='<div class="ku">'+kuHead('shield2',t('Firewall'),t('Only the needed ports (SSH, panel, tunnels and active cores) stay open; an old port is closed by itself.'),'<button type="button" class="b2" id="fw_all" disabled>'+t('Turn on for every server')+'</button>')+'<div id="fw">'+skel()+'</div>'+
  '<p class="hint fw-note">'+ic('info',15)+'<span>'+t('Ports are opened and closed by the panel itself: make or change the core, the inbound or the tunnel, and its port follows.')+'</span></p></div>';
 $('#fw_all').onclick=fwAll;fwLoad();autoRefresh(fwLoad)};
function fwLoad(){return Promise.all([api('GET','/api/firewall'),api('GET','/api/ports').catch(function(e){console.warn(e);return {used:[]}})]).then(function(r){FW.d=r[0].servers||[];FW.tun={};
  (r[1].used||[]).forEach(function(u){if(u.kind=='tunnel')FW.tun[u.server+'|'+u.port+'/'+(u.udp?'udp':'tcp')]=u.name});fwDraw()})
 .catch(function(e){var el=$('#fw');if(el&&!FW.d)el.innerHTML=kEmpty('warn',t('Could not load'),esc(t(e.message||'')));else console.warn(e)})}
function fwOf(id){return (FW.d||[]).filter(function(x){return x.id==id})[0]}
function fwAllOn(){return FW.d.length&&FW.d.every(function(x){return x.want})}
function fwDraw(){var el=$('#fw'),b=$('#fw_all');if(!el||!FW.d)return;var on=fwAllOn();b.disabled=!FW.d.length;b.textContent=t(on?'Turn off for every server':'Turn on for every server');b.classList.toggle('bd',!!on);b.classList.toggle('wn',!on);
 el.innerHTML=FW.d.map(function(x){var st=fwState(x),op=!!FW.open[x.id],un=x.unused.length;
  return '<section class="pnl fw'+(op?' open':'')+'"><div class="fw-h"><button type="button" class="fw-n" data-op="'+esc(x.id)+'" aria-expanded="'+op+'">'+flagOf(x.cc)+'<b><bdi>'+esc(x.name)+'</bdi></b><span class="chev">'+ic('chev',16)+'</span></button>'+
    '<label class="sw"><input type="checkbox" data-fw="'+esc(x.id)+'"'+(x.want?' checked':'')+' aria-label="'+esc(t('Firewall')+' '+x.name)+'"><span></span></label></div>'+
   '<div class="fw-s">'+kBadge(t(st[1]),st[0])+(x.ports.length?kuTag(N(x.ports.length)+' '+t('ports')):'')+(un?kuTag(N(un)+' '+t('unused'),'y'):'')+(st[2]?'<small>'+esc(t(st[2]))+'</small>':'')+'</div>'+(op?fwBody(x):'')+'</section>'}).join('')||kEmpty('nodes',t('No server yet'));
 el.onclick=function(e){var o=e.target.closest('[data-op]'),c=e.target.closest('[data-cl]');
  // each row opens on its own: nothing above it moves, so the page never jumps
  if(o){FW.open[o.dataset.op]=!FW.open[o.dataset.op];fwDraw()}else if(c)fwClose(c.dataset.cl)};
 el.onchange=function(e){var i=e.target.closest('[data-fw]');if(i)fwSet(i.dataset.fw,i.checked,i)}}
function fwPort(r,cls){var p=String(r).split('/');return '<span class="prt '+(cls||(p[1]=='tcp'||p[1]=='udp'?p[1]:''))+'"><small>'+esc(String(p[1]||'').toUpperCase())+'</small><b>'+esc(p[0].replace(':','–'))+'</b></span>'}
function fwNum(r){return parseInt(r,10)||0}
// the open ports of a server by what they are for: {sys: [[name, page, [rules]]], vpn: …, tun: …}
function fwGroups(x){var g={sys:[],vpn:[],tun:[]};
 x.ports.forEach(function(p){var w=fwWhy(p[1]),f=FW_FOR[w]||[w,'','sys'],nm=f[2]=='tun'&&FW.tun[x.id+'|'+p[0]],name=nm?'<bdi>'+esc(nm)+'</bdi>':esc(t(f[0])),l=g[f[2]],r=l.filter(function(z){return z[0]==name})[0];
  if(!r)l.push(r=[name,f[1],[]]);r[2].push(p[0])});
 Object.keys(g).forEach(function(k){g[k].forEach(function(r){r[2].sort(function(a,b){return fwNum(a)-fwNum(b)})})});return g}
function fwBody(x){var g=fwGroups(x),any=x.ports.length;
 return '<div class="fw-b"><h4>'+t(x.want&&x.on?'Allowed ports':'Allowed ports (once the firewall is on)')+'</h4>'+
  (any?FW_GRP.filter(function(k){return g[k[0]].length}).map(function(k){return '<div class="fw-g"><h5>'+ic(k[2],15)+'<span>'+t(k[1])+'</span></h5><div class="fw-l">'+g[k[0]].map(function(r){
    var more=r[2].length>6?r[2].slice(5):[],ps=(more.length?r[2].slice(0,5):r[2]).map(function(p){return fwPort(p)}).join('');
    return '<div>'+(r[1]?'<a href="#'+r[1]+'">'+r[0]+ic('ext',13)+'</a>':'<span>'+r[0]+'</span>')+'<span class="fw-p">'+ps+(more.length?'<details><summary><bdi dir="ltr">+'+N(more.length)+'</bdi></summary>'+more.map(function(p){return fwPort(p)}).join('')+'</details>':'')+'</span></div>'}).join('')+'</div></div>'}).join(''):
   '<p class="muted">'+t('This server has not reported its ports yet')+'</p>')+
  (x.unused.length?'<div class="fw-u"><div><b>'+t('Open, but nothing uses them')+'</b><small>'+t(x.want?'They close by themselves after 10 minutes without use':'Left by an older version or opened by hand')+'</small></div><button type="button" class="b2 sm bd" data-cl="'+esc(x.id)+'">'+t('Close them now')+'</button><p class="fw-p">'+x.unused.map(function(r){return fwPort(r,'y')}).join('')+'</p></div>':'')+
  (x.manual.length?'<div class="fw-u"><div><b>'+t('Rules made by hand on the server')+'</b><small>'+t('The panel never changes these')+'</small></div><p class="fw-p">'+x.manual.map(function(r){return kTech(r)}).join('')+'</p></div>':'')+'</div>'}
function fwSent(){toast(t('Sent: the server does it within a few seconds'));return fwLoad()}
function fwSet(id,on,box){var x=fwOf(id);if(!x)return;var g=x.ports.map(function(p){return fwPort(p[0])}).join('');
 kAsk(t(on?'Only the ports below stay open. Other programs you run there by hand are closed. If the server stops working with it, the firewall turns off again within 3 minutes.':'Every port of this server can be reached from the internet then.'),t(on?'Turn the firewall on for {s}?':'Turn the firewall off for {s}?').replace('{s}',x.name),t(on?'Turn on':'Turn off'),!on,{warn:on,html:on&&g?'<div class="fw-p fw-sum">'+g+'</div>':''}).then(function(ok){if(!ok){box.checked=!on;return}
  return api('POST','/api/firewall/'+encodeURIComponent(id)+'/guard',{on:on}).then(fwSent).catch(function(e){box.checked=!on;fail(e)})})}
// every server at once: what stays open on each one is shown before anything is sent
function fwAll(){var on=!fwAllOn(),l=FW.d.filter(function(x){return x.want!=on});
 kAsk(t(on?'Only these ports stay open. Other programs you run on these servers by hand are closed. A server that stops working with it turns its firewall off again within 3 minutes.':'Every port of these servers can be reached from the internet then.'),t(on?'Turn the firewall on for every server?':'Turn the firewall off for every server?'),t(on?'Turn on for {n} servers':'Turn off for {n} servers').replace('{n}',N(l.length)),!on,
  {warn:on,html:'<div class="fw-sums">'+l.map(function(x){return '<div class="fw-sum"><b>'+flagOf(x.cc)+'<bdi>'+esc(x.name)+'</bdi></b>'+(on?'<div class="fw-p">'+(x.ports.map(function(p){return fwPort(p[0])}).join('')||'<small>'+t('This server has not reported its ports yet')+'</small>')+'</div>':'')+'</div>'}).join('')+'</div>',tick:on?t('I have checked the ports of every server'):''}).then(function(ok){if(ok)return api('POST','/api/firewall/guard',{on:on}).then(fwSent)}).catch(fail)}
function fwClose(id){var x=fwOf(id);if(!x)return;
 kAsk(t('Nothing the panel knows uses these ports. A program you run there by hand on one of them is cut off.'),t('Close {n} ports of {s}?').replace('{n}',N(x.unused.length)).replace('{s}',x.name),t('Close them now'),1,{html:'<div class="fw-p fw-sum">'+x.unused.map(function(r){return fwPort(r,'y')}).join('')+'</div>'}).then(function(ok){
  if(ok)return api('POST','/api/firewall/'+encodeURIComponent(id)+'/close',{rules:x.unused}).then(fwSent)}).catch(fail)}
