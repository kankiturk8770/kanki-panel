// ==================================================================== settings
// Four tabs; a tab sends only what was changed on it, from the one save bar. What works at once (the logo, the language, the
// theme, taking an SSL certificate, asking for an update) has a button of its own and never waits for that bar.
var STT=[['look','Appearance'],['net','Addresses'],['newu','New users'],['upd','Update & version']];
window.p_settings=function(){var k=corePage('settings','st','settings',t('Settings'),t('Everything about how the panel looks and works, in one place'),STT);if(k)stLoad(k)};
window.tab_settings=function(sub){var k=ctabOf(sub,STT);if(k!=sub){location.replace('#settings/'+k);return}coreTabsMark('st',k);$('#st').innerHTML=skel();stLoad(k)};
function stLoad(k){var none=function(e){console.warn(e);return {error:t(e.message||'Could not load')}},more=k=='net'?[api('GET','/api/sub-iran').catch(none),api('GET','/api/panel-cdn').catch(none),api('GET','/api/servers/direct').catch(none)]:[];
 return Promise.all([api('GET','/api/settings')].concat(more)).then(function(r){S.st=r[0];if(k=='net'){ST.iran=r[1];ST.cdn=r[2];ST.dir=r[3]}if(S.page=='settings'&&$('#st')&&ctabOf(S.sub,STT)==k)stDraw(k)})
  .catch(function(e){var el=$('#st');if(el)el.innerHTML=kEmpty('warn',t('Could not load'),'','<button type="button" class="b2" onclick="stAgain()">'+t('Try again')+'</button>');fail(e)})}
var ST={iran:null,cdn:null,dir:null};
function stAgain(){return stLoad(ctabOf(S.sub,STT))}
function stDraw(k){saveOff();$('#st').innerHTML={look:stLook,net:stNet,newu:stNew,upd:stUpd}[k](S.st);({look:stLookWire,net:stNetWire,newu:stNewWire,upd:stUpdWire})[k](S.st)}
// the fields of the tab (data-k) as they stand, and the ones that differ from what is saved
function stRead(){var o={};$$('#st [data-k]').forEach(function(e){o[e.dataset.k]=unN(e.value).trim()});return o}
function stDiff(){var v=stRead(),o={};Object.keys(v).forEach(function(k){if(v[k]!==String(S.st[k]==null?'':S.st[k]))o[k]=v[k]});return o}
function stPut(b){return Object.keys(b).length?api('PUT','/api/settings',b).then(function(){Object.assign(S.st,b);if(S.me)Object.assign(S.me,b)}):Promise.resolve()}

// ---------------------------------------------------------------- appearance
function setLogo(data){return api('PUT','/api/settings',{logo:data}).then(function(){S.me.logo=data;lsSet('kk_logo',data);toast(t('Saved'));shell();route()})}
function stLook(s){var look=function(v,name){return '<button type="button" data-look="'+v+'"><i class="th-'+v.charAt(0)+'"></i>'+t(name)+'</button>'},lang=function(v,name){return '<button type="button" data-lg="'+v+'" class="'+(S.lang==v?'on':'')+'" aria-pressed="'+(S.lang==v)+'">'+name+'</button>'},cur=String(s.refresh||'15');
 return kPanel(t('Name and refresh'),'<div class="setf in">'+inField('st_name',t('Panel name'),{k:'panel_name',val:s.panel_name,ph:'Kanki Panel',hint:t('Shown in the menu, the browser tab and the login page.')}).replace('class="ltr"','dir="auto"')+
   '<div><label class="f" for="st_ref">'+t('Auto refresh')+'</label><k-select id="st_ref" data-k="refresh">'+[5,10,15,30,60].map(function(n){return '<option value="'+n+'"'+(String(n)==cur?' selected':'')+'>'+N(n)+' '+t('seconds')+'</option>'}).join('')+'</k-select><small class="hint">'+t('How often lists and the dashboard refresh themselves.')+'</small></div></div>')+
  kPanel(t('Logo'),'<div class="lgrow"><div class="'+logoCls()+'" id="lg_prev">'+logoInner(((S.me&&S.me.panel_name)||'K').charAt(0))+'</div><label class="b2" for="lg_file">'+ic('image',16)+'<span>'+t('Choose image')+'</span></label><input type="file" id="lg_file" accept="image/*" class="hide">'+
   (curLogo()?'<button type="button" class="b2 bd" id="lg_rm">'+ic('trash',16)+'<span>'+t('Remove the logo (back to the default one)')+'</span></button>':'')+'</div>',{sub:t('Saved at once. Shown in the header, the menu, the login page and the subscription page.')})+
  kPanel(t('Theme and language'),'<span class="f">'+t('Theme')+'</span><div class="thc">'+look('dark','Dark')+look('light','Light')+'</div><span class="f">'+t('Language')+'</span><div class="thc">'+lang('fa','فارسی')+lang('en','English')+'</div>',{sub:t('Changes at once, the same as the buttons of the header; a new browser starts with it too.')})}
function stLookWire(){V37.drawLooks();stLogoWire();
 $$('#st [data-look]').forEach(function(b){b.onclick=function(){setTheme(b.dataset.look);stPut({theme:S.theme}).catch(fail)}});
 $$('#st [data-lg]').forEach(function(b){b.onclick=function(){if(b.dataset.lg==S.lang)return;saveLeave(function(){stPut({lang:b.dataset.lg}).then(function(){setLang(b.dataset.lg);shell();route()}).catch(fail)})}});
 S.st.refresh=String(S.st.refresh||'15');
 saveBar({read:stRead,undo:function(){stDraw('look')},save:function(){var b=stDiff();return stPut(b).then(function(){toast(t('Saved'));saveOff();shell();route()})}})}
// the picture is made small enough here; one that stays too big is refused
function stLogoWire(){var f=$('#lg_file'),rm=$('#lg_rm');
 f.onchange=function(){var file=f.files&&f.files[0];if(!file)return;var rd=new FileReader();
  rd.onload=function(){var im=new Image();im.onload=function(){var best='',sz=[256,192,128],iw=im.width||256,ih=im.height||256;
    for(var i=0;i<sz.length&&!best;i++){var cv=document.createElement('canvas');cv.width=cv.height=sz[i];var cx=cv.getContext('2d'),r=Math.min(sz[i]/iw,sz[i]/ih),w=iw*r,h=ih*r;
     cx.drawImage(im,(sz[i]-w)/2,(sz[i]-h)/2,w,h);var d=cv.toDataURL('image/png');if(d.length<150000)best=d}
    if(!best)return toast(t('Image is too complex, use a simpler logo'),1);setLogo(best).catch(fail)};
   im.onerror=function(){toast(t('Cannot read this image'),1)};im.src=rd.result};
  rd.readAsDataURL(file)};
 if(rm)rm.onclick=function(){confirmDo(function(){setLogo('').catch(fail)},t('The default logo comes back everywhere.'))}}

// ---------------------------------------------------------------- new users
function stNew(s){return kPanel(t('Ready values of a new user'),'<div class="setf in"><div class="wide"><label class="f" for="st_dtier">'+t('Subscription tier')+'</label><k-select id="st_dtier" data-k="default_tier">'+
  TIER_KEYS.map(function(k){return '<option value="'+k+'" data-sub="'+esc(TIER_CORES[k].join(', '))+'"'+(k==s.default_tier?' selected':'')+'>'+tierName(k)+'</option>'}).join('')+'</k-select><small class="hint" id="st_dc"></small></div>'+
  inField('st_gb',t('Volume (GB)'),{k:'def_gb',val:s.def_gb,dec:1,ph:'30',hint:t('0 = unlimited')})+inField('st_dd',t('Days'),{k:'def_days',val:s.def_days,num:1,ph:'30'})+inField('st_dn',t('Simultaneous connections'),{k:'def_conns',val:s.def_conns,num:1,ph:'1',hint:t('0 = unlimited')})+'</div>',{sub:t('The «New user» form opens with these.')})}
function stNewWire(){var sel=$('#st_dtier'),say=function(){$('#st_dc').innerHTML=t('Cores of this tier')+': '+kTech((TIER_CORES[sel.value]||[]).join(', '))};sel.onchange=say;say();
 saveBar({read:stRead,undo:function(){stDraw('newu')},save:function(){var b=stDiff();
  // a number field is empty (the default) or a number in its range: text never turns into 0
  [['def_gb',0,100000,0,'Volume (GB)'],['def_days',1,36500,1,'Days'],['def_conns',0,1000,1,'Simultaneous connections']].forEach(function(x){var v=b[x[0]],n=+v;if(v===undefined||v==='')return;if(!Number.isFinite(n)||x[3]&&n!==Math.floor(n)||n<x[1]||n>x[2])throw new Error(t(x[4])+': '+x[1]+'-'+x[2])});
  return stPut(b).then(function(){toast(t('Saved'))})}})}

// ---------------------------------------------------------------- update & version
function stUpd(s){return kPanel(t('Version of the panel'),'<div class="vcard"><div><small>'+t('Current version')+'</small>'+kTech('v'+S.me.version)+'</div><div><small>'+t('Latest version')+'</small><span id="st_lv">'+kTech('…')+'</span></div></div><div id="st_um"></div>'+
   '<div class="row"><button type="button" class="b2" id="st_chk">'+ic('refresh',15)+'<span>'+t('Check for update')+'</span></button><span id="st_go"></span></div><small class="hint">'+t('Nothing updates by itself: a new version shows at the top of the panel.')+'</small>')+
  kPanel(t('Update source'),(s.repo_env?'<div class="warnbox">'+t('KANKI_REPO in /etc/kanki/kanki.env is set; it wins over this field.')+'</div>':'')+'<div class="setf in">'+inField('st_repo',t('GitHub repository'),{k:'update_repo',val:s.update_repo,ph:'owner/kanki-panel',hint:t('Updates come from this repository.'),wide:1})+'</div>')}
function stUpdWire(){$('#st_chk').onclick=function(){stUpdate(true)};stUpdate(false);
 saveBar({read:stRead,undo:function(){stDraw('upd')},save:function(){var b=stDiff();if(b.update_repo&&!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(b.update_repo))throw new Error(t('Write it as owner/repo'));
  return stPut(b).then(function(){toast(t('Saved'));return stUpdate(true)})}})}
function stUpdate(now){var m=$('#st_um'),b=$('#st_chk');if(!m)return;m.innerHTML='<div class="vmsg">'+t('Checking…')+'</div>';b.disabled=true;
 return updCheck(now).then(function(r){if(!$('#st_um'))return;var l=r.servers||[],any=r.available||l.length;$('#st_lv').innerHTML=kTech(r.latest?'v'+r.latest:'—');
  $('#st_um').innerHTML=r.error?'<div class="vmsg er">'+esc(t(r.error))+'</div>':any?'<div class="vmsg up"><b>'+t('An update is ready')+'</b><small>'+t('What is updated')+': '+[r.available?t('the panel')+' '+kTech('v'+r.latest):'',l.length?t('the agent of {n} servers').replace('{n}',N(l.length))+' ('+l.map(function(x){return '<bdi>'+esc(x)+'</bdi>'}).join('، ')+')':r.available?t('the agent of every server'):''].filter(Boolean).join(' + ')+'</small></div>':
   '<div class="vmsg ok">'+t('The panel and the agents of the servers are up to date.')+'</div>';
  $('#st_go').innerHTML='<button type="button" class="'+(any?'btn':'b2')+'" onclick="updateAll('+(any?'':'1')+')">'+ic(any?'up':'reset',15)+'<span>'+t(any?'Update all':'Install again')+'</span></button>'})
  .catch(function(e){if($('#st_um'))$('#st_um').innerHTML='<div class="vmsg er">'+esc(t(e.message||''))+'</div>'}).then(function(){if($('#st_chk'))$('#st_chk').disabled=false})}

// ---------------------------------------------------------------- addresses
// The link users get is the first of these that is set and works: the Iran server, the domain of its own, the base
// address, the address of the panel (api/mod.rs: sub_origin).
function stAddr(s){return 'https://'+(s.domain||'')+(s.https_port&&s.https_port!='443'?':'+s.https_port:'')}
function stFinal(){var r=ST.iran||{},s=S.st,b=$('#st_base'),base=(b?b.value.trim():s.sub_base||'').replace(/\/+$/,'');
 return r.server&&r.ready&&r.link?{n:1,url:r.link,from:'From the Iran server'}:s.sub_domain?{n:2,url:'https://'+s.sub_domain,from:'From the separate domain'}:base?{n:3,url:base,from:'From the base address'}:{n:4,url:stAddr(s),from:'From the address of the panel'}}
function stFinalDraw(){var f=stFinal(),el=$('#st_final');if(!el)return;el.innerHTML='<small>'+t('The link users get now')+'</small>'+kCopy(f.url+'/sub/…',f.url+'/sub/')+'<span class="muted">'+t(f.from)+'</span>';
 $$('#st [data-pr]').forEach(function(x){x.innerHTML=+x.dataset.pr==f.n?kBadge(t('In use'),'g'):x.dataset.set=='1'?kBadge(t('Set'),''):kBadge(t('Not set'),'')})}
function prio(n,title,hint,body,set){return '<section class="prio"><div class="prio-h"><i>'+n+'</i><b>'+title+'</b><span data-pr="'+n+'" data-set="'+(set?1:0)+'"></span></div><p class="hint">'+hint+'</p>'+body+'</section>'}
function stNet(s){var r=ST.iran||{},c=ST.cdn||{},ir=(r.agents||[]).filter(function(a){return a.loc=='iran'||a.id==r.server});
 return kPanel(t('Panel and VPN address'),'<div class="setf in"><div class="wide"><span class="f">'+t('Panel address')+'</span>'+kCopy(stAddr(s)+'/admin')+'</div>'+
    inField('st_ep',t('Public VPN address (domain or IP)'),{k:'endpoint',val:s.endpoint,ph:s.domain||'vpn.example.com',hint:t('Written inside every user config. Empty = the panel domain.'),wide:1})+'</div>'+
    (s.endpoint_stale?'<div class="warnbox">'+t('This address points to an IP that is not one of your servers (an old server?). Fix it or empty it.')+'</div>':'')+
    swField('st_all',t('Put this VPN address on every server too'),false,t('When you save, servers with an address of their own lose it and use the VPN address above. Leave it off when each server has its own domain.')))+
  kPanel(t('Subscription link of the users'),'<div class="kfinal" id="st_final"></div>'+
   prio(1,t('From an Iran server'),t('For ISPs that block the panel: the subscription opens from an Iran server through a tunnel.'),
    r.error&&!r.agents?'<p class="ferr">'+esc(r.error)+'</p>':'<div class="setf in"><div><label class="f" for="si_srv">'+t('Iran server')+'</label><k-select id="si_srv"><option value="">'+t('Off')+'</option>'+ir.map(function(a){return '<option value="'+esc(a.id)+'" data-cc="IR" data-sub="'+esc(a.ip||'')+'"'+(a.id==r.server?' selected':'')+'>'+esc(a.name)+'</option>'}).join('')+'</k-select>'+(ir.length?'':'<small class="hint">'+t('Add a server inside Iran first (Servers).')+'</small>')+'</div>'+
     '<div class="si-on setf in">'+inField('si_dom',t('Domain'),{val:r.domain,ph:'sub.example.com'})+inField('si_port',t('Port'),{val:r.port||2053,num:1})+'</div></div><small class="hint" id="si_ip"></small>'+siState(r)+siWay(r),!!r.server)+
   prio(2,t('A separate domain'),t('Only the subscription pages open on it; the panel\'s address stays hidden. SSL comes by itself.'),
    '<div class="setf in">'+inField('sd_in',t('Domain'),{val:s.sub_domain,ph:'sub.example.ir'})+'<div class="kbot"><button type="button" class="b2" id="sd_go">'+ic('lock',15)+'<span>'+t('Get SSL and use it')+'</span></button>'+(s.sub_domain?'<button type="button" class="b2 bd" id="sd_rm">'+t('Remove')+'</button>':'')+'</div></div><small class="hint" id="sd_msg" aria-live="polite"></small>',!!s.sub_domain)+
   prio(3,t('Base address of the links'),t('For example a CDN domain in front of the panel.'),'<div class="setf in">'+inField('st_base','URL',{k:'sub_base',val:s.sub_base,ph:'https://sub.example.com',wide:1})+'</div>',!!s.sub_base)+
   prio(4,t('The address of the panel'),t('Used when none of the three above is set.'),'<p class="u-m0">'+kTech(stAddr(s))+'</p>',true),{sub:t('The first one that is set and works makes the link, from top to bottom.')})+
  kPanel(t('Panel CDN domain (for the servers)'),(c.error&&c.domain===undefined?'<p class="ferr">'+esc(c.error)+'</p>':'<div class="setf in">'+inField('pc_dom',t('Domain'),{val:c.domain,ph:'cdn.example.com',hint:t('Empty = off'),wide:1})+'</div>'+
    (c.url?'<p>'+kBadge(t('In use'),'g')+' '+kTech(c.url)+'</p><span class="f">'+t('On a server that cannot reach the panel now, run this once over SSH:')+'</span><pre class="cmd ltr" id="pc_cmd">'+esc(cdnCmd(c.url))+'</pre><button type="button" class="b2 sm" onclick="copy(cdnCmd(ST.cdn.url))">'+ic('copy',14)+'<span>'+t('Copy')+'</span></button>':'')),
   {sub:t('If the IP of the panel is filtered in Iran, the servers reach it through this domain. In Cloudflare: the proxy (orange cloud) on, SSL on Full.')})+
  stDir()+
  kPanel(t('Web server of the panel'),'<dl class="kv"><div><dt>'+t('Bind address')+'</dt><dd>'+kTech(s.web_bind)+'</dd></div><div><dt>'+t('Web port')+'</dt><dd>'+kTech(s.web_port)+'</dd></div><div><dt>'+t('Settings file')+'</dt><dd>'+kCopy('/etc/kanki/kanki.env')+'</dd></div></dl>',{sub:t('To change these, edit the file below and restart the panel.')})}
function cdnCmd(url){return "sed -i 's#^PANEL_URL=.*#PANEL_URL="+url+"#' /etc/kanki/tunnel.env && systemctl restart kanki-tunnel"}
// the names users reach each server on directly (AmneziaWG and the app); one record per server at the DNS
function stDir(){var d=ST.dir||{},l=d.servers||[],st=function(r){return !r.host?kBadge(t('Country not known yet')):r.ok?kBadge(t('Points at this server'),'g'):(r.points_to||[]).length?kBadge(t('Points elsewhere'),'y')+' '+kTech(r.points_to.join(', ')):kBadge(t('Not set yet'))};
 return kPanel(t('Direct domains of the servers'),l.map(function(r){return kRow(flagOf(r.cc)+' <bdi>'+esc(r.name)+'</bdi>',kTech(r.host)+' <i class="tn-ar" aria-hidden="true">'+ic('arrow',13)+'</i> '+kTech(r.ip),st(r))}).join('')||(d.error?'<p class="ferr pnl-e">'+esc(d.error)+'</p>':kEmpty('globe',t('No server yet'))),
  {open:1,id:'st_dir',sub:t('Point each name at the IP of its server (an A record, without a proxy). Until then the app gets the IP.')+' '+t('Base domain')+': '+kTech(d.base),act:'<button type="button" class="b2 sm" onclick="stDirBase()">'+ic('edit',14)+'<span>'+t('Change the base domain')+'</span></button>'})}
window.stDirBase=function(){kPrompt(t('Change the base domain'),{label:t('Base domain'),value:(ST.dir&&ST.dir.base)||'',ph:'example.com',hint:t('Empty = the panel domain without its first part')}).then(function(v){if(v===null)return;
 return api('PUT','/api/servers/direct',{base:v}).then(function(d){ST.dir=d;$('#st_dir').outerHTML=stDir();toast(t('Saved'))})}).catch(fail)};
function stNetWire(s){var sv=$('#si_srv'),way=sv?siWayWire(ST.iran||{}):null,on=function(){if(!sv)return;$('.si-on').hidden=$('#si_way').hidden=!sv.value;var a=((ST.iran||{}).agents||[]).filter(function(x){return x.id==sv.value})[0];$('#si_ip').innerHTML=a?t('The domain\'s A record must point to this server\'s IP')+(a.ip?': '+kTech(a.ip):''):'';way.draw()};
 if(sv)sv.onchange=on;on();stFinalDraw();$('#st_base').addEventListener('input',stFinalDraw);
 $('#sd_go').onclick=function(){var d=$('#sd_in').value.trim();if(!d)return toast(t('Write the domain first'),1);stSub(d)};if($('#sd_rm'))$('#sd_rm').onclick=function(){confirmDo(function(){stSub('')},t('Links on {d} stop opening.').replace('{d}',s.sub_domain))};
 if($('#si_re'))$('#si_re').onclick=function(){var b=this;b.disabled=true;api('POST','/api/tunnels/servers/'+encodeURIComponent(ST.iran.server)+'/ssl-retry').then(function(){toast(t('Sent: the server tries SSL again within a minute'))}).catch(function(e){b.disabled=false;fail(e)})};
 var si=function(){return sv?[sv.value,sv.value?$('#si_dom').value.trim():'',sv.value?+$('#si_port').value||0:0,sv.value?way.read():null]:null},pc=function(){var e=$('#pc_dom');return e?e.value.trim():null},si0=JSON.stringify(si()),pc0=pc();
 saveBar({read:function(){return [stRead(),$('#st_all').checked,si(),pc()]},undo:function(){stDraw('net')},
  save:function(){var v=si(),d=pc();if(v&&v[0]&&!v[1])throw new Error(t('Write the domain of the Iran server'));if(v&&v[0]&&!(v[2]>=1&&v[2]<=65535))throw new Error(t('Port')+': 1-65535');if(v&&v[3]&&!(v[3].port>=0&&v[3].port<=65535))throw new Error(t('Tunnel port')+': 1-65535');
   return stPut(stDiff()).then(function(){return $('#st_all').checked?api('POST','/api/settings/apply-endpoint'):null})
    .then(function(){return JSON.stringify(v)!==si0?api('PUT','/api/sub-iran',v[0]?{server:v[0],domain:v[1],port:v[2],way:v[3]}:{server:'',domain:''}):null})
    .then(function(){return d!==pc0?api('POST','/api/panel-cdn',{domain:d}):null})
    .then(function(x){toast(t(x&&x.through_cdn===false?'Saved, but it does not answer yet: check the DNS record and SSL «Full» in Cloudflare.':'Saved'),x&&x.through_cdn===false?'i':0);return stAgain()})}})}
function stSub(d){var g=$('#sd_go'),m=$('#sd_msg');g.disabled=true;m.textContent=d?t('Getting the SSL certificate… this can take up to one minute'):'…';
 api('POST','/api/sub-domain',{domain:d}).then(function(){toast(t('Done'));return stAgain()}).catch(function(e){if(g.isConnected){g.disabled=false;m.textContent=t(e.message||'')}fail(e)})}
// the state of the link through the Iran server, and what keeps it from working
function siState(r){if(!r.server)return '';var st=r.status||{},cdays=st.cert_end?Math.floor((st.cert_end*1000-Date.now())/864e5):null,
  // an expired (or soon ending) certificate counts as an SSL problem: the apps cannot read the subscription
  cbad=cdays!==null&&cdays<7,err=st.error||(cbad?(cdays<0?t('The SSL certificate has expired: the apps cannot read the subscription from this link.'):t('The SSL certificate ends in {n} days and was not renewed yet.').replace('{n}',cdays))+(st.renew_error?' '+st.renew_error:''):''),
  ok=r.ready&&st.active!==false&&!cbad,rows=[];
 if(ok)rows.push(kBadge(t('Working'),'g')+(cdays!==null?' <span class="muted">'+t('SSL ends in {n} days').replace('{n}',cdays)+'</span>':''));
 else rows.push(err?kBadge(t('SSL problem'),'r')+' <span class="ferr">'+esc(t(err))+'</span>':kBadge(t('Waiting'),'y')+' '+t('Waiting for the server: getting SSL and starting the listener…'));
 if(r.mode)rows.push(t('Relay mode')+': '+t({passthrough:'TLS passthrough (the Iran server sees nothing)',acme:'Taking the certificate on the panel…',terminate:'TLS on the Iran server (update its agent for passthrough)'}[r.mode]||'Waiting'));
 if(r.tunnel)rows.push(t('Tunnel to the panel')+': '+siTunnel(r));
 return '<div class="si-st">'+rows.map(function(x){return '<div>'+x+'</div>'}).join('')+'</div>'+(err?kFold(t('Why SSL is not taken'),'<ul class="klist">'+
   ['The domain\'s A record must point to this Iran server\'s IP, without a CDN.','Port 80 of the server must be open from abroad, in the data center\'s firewall too.','Port 80 busy: the error names the program. If a tunnel carries port 80, take it out of it.','It tries again by itself; after fixing the cause press «Try SSL again».'].map(function(x){return '<li>'+esc(t(x))+'</li>'}).join('')+
   '</ul><button class="b2 sm" type="button" id="si_re">'+ic('refresh',14)+'<span>'+t('Try SSL again')+'</span></button>',{open:1}):'')}
// the tunnel the link goes through. «Up» alone says little: on some lines it stands and loses everything it carries
function siTunnel(r){if(r.tunnel!='up')return kBadge(t(r.tunnel=='missing'?'not made yet':'down'),'r')+siWhy(r);
 var l=Math.round(r.loss||0),no=l>=50,hint=function(x){return '<small class="hint">'+x+'</small>'};
 return kBadge(t(no?'up, but data does not get through':'up'),no?'r':l>=3?'y':'g')+(l>=3?' '+t('Loss')+' '+kTech(l+'%'):'')+(no?hint(t('Choose another protocol below, or let the other server connect.')):r.loss==null?hint(t('Whether data gets through is measured within a minute; open this page again then.')):'')+
  (r.tunnel_error?hint(t('The tunnel controller did not take the last change')+' ('+kTech(r.tunnel_error)+')'):'')}
// how it goes: what the admin picks here is kept as it is
function siWay(r){var w=r.way||{};return '<div id="si_way">'+kFold(t('How the tunnel to the panel goes'),'<div class="setf in">'+
   selField('si_tr',t('Transport'),w.transport,TN_TR.map(function(z){return [z[0],z[1],{sub:t(z[2])}]}))+
   inField('si_tp',t('Tunnel port'),{num:1,val:w.port||'',ph:t('automatic')+(r.tunnel_port?' ('+r.tunnel_port+')':''),hint:t('Empty = the panel picks a free one')})+
   selField('si_md',t('Who connects'),w.mode,[['direct',t('The Iran server connects to the panel server'),{sub:t('Direct')}],['reverse',t('The panel server connects to the Iran server'),{sub:t('Reverse')}]],{wide:1})+
   '<fieldset class="wide via"><legend class="f">'+t('The address the other server connects to')+'</legend><div id="si_via" class="kchips"></div><small class="hint" id="si_vh"></small></fieldset></div><p class="hint">'+t('The links of the users stay the same, whatever you choose here. The link stops for a few seconds while the tunnel changes.')+'</p>',{open:r.tunnel!='up'||r.loss>=50})+'</div>'}
function siWayWire(r){var via=(r.way||{}).via||'main',draw=function(){var tr=$('#si_tr').value,dir=$('#si_md').value=='direct',a=(r.agents||[]).filter(function(x){return x.id==$('#si_srv').value})[0]||{},p=r.panel||{},cdn=dir?p.cdn:a.cdn,ok=tr=='wss'&&!!cdn;
   if(via=='cdn'&&!ok)via='main';
   $('#si_via').innerHTML=viaChips('si_v',via,[['main','Main address',dir?p.main:$('#si_dom').value.trim(),true],['cdn','CDN address',cdn,ok]]);$('#si_vh').textContent=viaHint(tr,cdn)};
 $('#si_tr').onchange=$('#si_md').onchange=draw;$('#si_dom').addEventListener('input',draw);// a port the CDN does not pass gives way to one the panel picks
 $('#si_via').onchange=function(e){via=e.target.value;var p=$('#si_tp');if(via=='cdn'&&[443,2053,2083,2087,2096,8443].indexOf(+unN(p.value))<0)p.value=''};
 return {draw:draw,read:function(){return {transport:$('#si_tr').value,mode:$('#si_md').value,via:via,port:parseInt(unN($('#si_tp').value),10)||0}}}}
// what keeps the tunnel from working, from the controller's side first, then each end's own report
function siWhy(r){var td=r.tunnel_detail||{},w=r.way||{},ia=td.iran_agent,pa=td.panel_agent,er=function(x){return x?' ('+kTech(x)+')':''},dir=w.mode=='direct',
  // the end that listens and the one that connects to it
  ls=(dir?td.panel:td.iran)||{},ds=(dir?td.iran:td.panel)||{},fill=function(s){return t(s).replace('{a}',kTech(td.dial)).replace('{p}',kTech(td.port+'/'+(td.udp?'UDP':'TCP')))},
  why=!td.configured?t('Tunnels run on the kanki-tunnel controller. Set its address and key first.'):td.controller?t('The tunnel controller does not answer')+er(td.controller):r.tunnel_error?t('The tunnel controller did not take the last change')+er(r.tunnel_error):
   !ia||!ia.enrolled?t('Install the kanki-tunnel agent on the Iran server (Tunnels › Tunnel agents).'):!pa||!pa.enrolled?t('Install the kanki-tunnel agent on the panel server (Tunnels › Tunnel agents).'):
   !ia.online?t('The Iran server\'s tunnel agent does not answer.'):!pa.online?t('The panel server\'s tunnel agent is not talking to the controller.'):
   r.tunnel=='missing'?t('The panel is making the tunnel on the controller (a few seconds).'):
   /^cannot listen/.test(ls.error||'')?fill(dir?'The panel server cannot listen on port {p}: another program holds it.':'The Iran server cannot listen on port {p}: another program holds it.')+er(ls.error):
   !ds.links?fill(w.via=='cdn'?'{a} is not reached through the CDN: in Cloudflare the proxy (orange cloud) must be on, and SSL on Full.':dir?'The Iran server cannot reach {a}: open port {p} in the firewall of the panel server\'s data center.':'The panel cannot reach {a}: open port {p} in the Iran data center\'s firewall.')+er(ds.error):ls.error?esc(ls.error):'';
 return why?'<small class="hint">'+t('Why')+': '+why+'</small>':''}
