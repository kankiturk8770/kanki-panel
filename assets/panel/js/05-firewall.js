// ==================================================================== firewall
// The one place for the firewall of every server: its switch, the ports that are open and what each one is for, the ones
// nothing uses, and the rules made by hand. The ports themselves are changed where they belong (a core, an inbound, a
// tunnel); the old one closes by itself.
var FW={d:null,open:''};
var FW_NOTE={'rolled back: the panel did not see this server working with the firewall on':'Turned off again: the panel did not see this server working with the firewall on',
 'the panel could not reach this server\'s VPN part with the firewall on':'Turned off again: the panel could not reach this server\'s VPN part with the firewall on',
 'a tunnel of this server did not come back with the firewall on':'Turned off again: a tunnel of this server did not come back with the firewall on',
 'ufw was turned off on the server':'Turned off on the server itself (ufw disable)','ufw is not installed and could not be installed':'ufw could not be installed on this server'};
// what a port is for, the page that sets it
var FW_FOR={ssh:['SSH'],wg:['WireGuard','wg/servers'],awg:['AmneziaWG','awg/servers'],hy2:['Hysteria2','hy2/servers'],xray:['Xray','xray/inbounds'],tunnel:['Tunnels','tunnels'],tunnels:['Tunnels','tunnels'],
 controller:['Tunnel controller'],panel:['Panel'],node:['Link to the panel'],web:['Web server'],acme:['SSL certificates'],'subsrv-acme':['SSL certificates'],subsrv:['Subscription links','settings'],subdomain:['Subscription links','settings'],cdn:['Panel CDN domain','settings'],vpn:['VPN'],nat:['Forwarded port'],kernel:['VPN']};
function fwWhy(w){w=(w||[]).filter(function(x){return x!='vpn'&&x!='nat'&&x!='kernel'})[0]||(w||[])[0]||'';return w}
function fwState(x){
 if(!x.online)return ['','Not connected'];
 if(x.want&&x.on&&x.confirmed)return ['g','On: only the ports below are open'];
 if(x.want&&x.on)return ['y','Checking that everything still works…'];
 if(x.want)return ['y','Turning on…'];
 if(x.note)return ['r',FW_NOTE[x.note]||x.note];
 return ['',x.active?'The server\'s own firewall is on, not managed by the panel':'Off: every port of this server can be reached']}
window.p_firewall=function(){
 $('#pg').innerHTML='<div class="ku">'+kuHead('shield2',t('Firewall'),t('Only SSH and the ports the panel uses stay open. A port that is changed or deleted in the panel closes by itself.'),'<button class="btn" id="fw_all" disabled>'+t('Turn on for every server')+'</button>')+'<div id="fw">'+skel()+'</div></div>';
 $('#fw_all').onclick=function(){var on=!FW.d.every(function(x){return x.want});
  kAsk(t(on?'Turn the firewall on for every server? On each one only SSH and the ports of the panel stay open. A server that stops working with it turns it off again by itself within 3 minutes.':'Turn the firewall off for every server?'),t('Firewall')).then(function(ok){if(ok)api('POST','/api/firewall/guard',{on:on}).then(function(){toast(t('Sent: each server does it within a few seconds'));fwLoad()}).catch(fail)})};
 fwLoad();autoRefresh(fwLoad)};
function fwLoad(){return api('GET','/api/firewall').then(function(d){FW.d=d.servers||[];fwDraw()}).catch(function(e){var el=$('#fw');if(el&&!FW.d)el.innerHTML='<p class="muted">'+esc(t(e.message||'Could not load'))+'</p>'})}
function fwDraw(){var el=$('#fw'),b=$('#fw_all');if(!el||!FW.d)return;
 if(b){b.disabled=false;b.textContent=t(FW.d.every(function(x){return x.want})?'Turn off for every server':'Turn on for every server')}
 el.innerHTML=FW.d.map(function(x){var st=fwState(x),op=FW.open==x.id,un=x.unused||[];
  return '<section class="pnl fw'+(op?' open':'')+'"><div class="fw-h"><button type="button" class="fw-n" data-op="'+esc(x.id)+'" aria-expanded="'+op+'">'+ic('chev',16)+(x.cc?flagOf(x.cc):'')+'<span><b><bdi>'+esc(x.name)+'</bdi></b><small class="c-'+st[0]+'">'+t(st[1])+'</small></span></button>'+
   (x.ports.length?'<span class="fw-c">'+N(x.ports.length)+' '+t('ports')+'</span>':'')+(un.length?'<span class="fw-c y">'+N(un.length)+' '+t('unused')+'</span>':'')+
   '<label class="sw"><input type="checkbox" data-fw="'+esc(x.id)+'"'+(x.want?' checked':'')+' aria-label="'+esc(t('Firewall')+' '+x.name)+'"><span></span></label></div>'+(op?fwBody(x):'')+'</section>'}).join('');
 el.onclick=function(e){var o=e.target.closest('[data-op]'),c=e.target.closest('[data-cl]');
  if(o){FW.open=FW.open==o.dataset.op?'':o.dataset.op;fwDraw()}
  if(c)fwClose(c.dataset.cl)};
 el.onchange=function(e){var i=e.target.closest('[data-fw]');if(i)fwSet(i.dataset.fw,i.checked,i)}}
function fwPort(r,cls){var p=String(r).split('/');return '<span class="prt'+(cls?' '+cls:'')+'"><b class="ltr">'+esc(p[0].replace(':','–'))+'</b><small>'+esc(String(p[1]||'').toUpperCase())+'</small></span>'}
function fwBody(x){var g={},order=[];
 x.ports.forEach(function(p){var w=fwWhy(p[1]),k=(FW_FOR[w]||[w])[0];if(!g[k]){g[k]={w:w,l:[]};order.push(k)}g[k].l.push(p[0])});
 var num=function(r){return parseInt(r,10)||0};
 return '<div class="fw-b">'+(order.length?'<dl class="fw-l">'+order.map(function(k){var f=FW_FOR[g[k].w]||[k];
   return '<div><dt>'+(f[1]?'<a href="#'+f[1]+'">'+esc(t(f[0]))+'</a>':esc(t(f[0])))+'</dt><dd>'+g[k].l.sort(function(a,b){return num(a)-num(b)}).map(function(r){return fwPort(r)}).join('')+'</dd></div>'}).join('')+'</dl>':
   '<p class="muted">'+t('This server has not reported its ports yet')+'</p>')+
  (x.unused.length?'<div class="fw-u"><div><b>'+t('Open, but nothing uses them')+'</b><small>'+t(x.want?'They close by themselves after 10 minutes without use':'Left by an older version or opened by hand')+'</small></div><button class="b2 sm" data-cl="'+esc(x.id)+'">'+t('Close them now')+'</button><p>'+x.unused.map(function(r){return fwPort(r,'y')}).join('')+'</p></div>':'')+
  (x.manual.length?'<div class="fw-u"><div><b>'+t('Rules made by hand on the server')+'</b><small>'+t('The panel never changes these')+'</small></div><p>'+x.manual.map(function(r){return '<code class="ltr">'+esc(r)+'</code>'}).join('')+'</p></div>':'')+'</div>'}
function fwSet(id,on,box){var x=FW.d.filter(function(z){return z.id==id})[0]||{};
 kAsk(t(on?'Turn the firewall on for {s}? Only SSH and the ports of the panel stay open; a website or another program you run there by hand is closed.':'Turn the firewall off for {s}?').replace('{s}',x.name||''),t('Firewall')).then(function(ok){if(!ok){box.checked=!on;return}
  api('POST','/api/firewall/'+encodeURIComponent(id)+'/guard',{on:on}).then(function(){toast(t('Sent: the server does it within a few seconds'));fwLoad()}).catch(function(e){box.checked=!on;fail(e)})})}
function fwClose(id){var x=FW.d.filter(function(z){return z.id==id})[0];if(!x)return;
 kAsk(t('Close {n} ports nothing uses on {s}?').replace('{n}',N(x.unused.length)).replace('{s}',x.name),t('Firewall')).then(function(ok){if(ok)api('POST','/api/firewall/'+encodeURIComponent(id)+'/close',{rules:x.unused}).then(function(){toast(t('Sent: the server does it within a few seconds'));setTimeout(fwLoad,8000)}).catch(fail)})}
