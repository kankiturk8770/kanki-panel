// ==================================================================== Xray: the window of an inbound
// Its form (tabs that share one head and one foot), the port book it takes a free port from, and the links of its users.

// ---- presets, only for a new inbound: they fill the form and never overwrite one that runs
// the four recommended ones: key, name, what it is, the fields it sets
var XR_PRESETS=[
 ['rd','Direct REALITY','VLESS · TCP · REALITY · Vision',{protocol:'vless',network:'tcp',security:'reality',flow:'xtls-rprx-vision',fp:'chrome',port:443}],
 ['cdn','For CDN','VLESS · XHTTP · TLS',{protocol:'vless',network:'xhttp',security:'tls',mode:'auto',fp:'chrome',alpn:['h2','http/1.1'],port:443,cdn:true}],
 ['irt','For the Iran tunnel','VLESS · XHTTP · no TLS (the tunnel encrypts)',{protocol:'vless',network:'xhttp',security:'none',mode:'auto',port:8080}],
 ['tp','Pro direct (Trojan)','Trojan · gRPC · TLS · Fragment',{protocol:'trojan',network:'grpc',security:'tls',fp:'chrome',alpn:['h2'],port:2083,fragment:true}]];
// the shorter ones: key, name, [protocol, transport, security, flow, port]
var XR_QUICK=[['vr','VLESS + REALITY',['vless','tcp','reality','xtls-rprx-vision',443]],['vx','VLESS + XHTTP + REALITY',['vless','xhttp','reality','',443]],['vw','VLESS + WS (CDN)',['vless','ws','none','',8080]],['vg','VLESS + gRPC + REALITY',['vless','grpc','reality','',443]],
 ['gc','VLESS + gRPC + TLS (CDN)',['vless','grpc','tls','',443]],['tt','Trojan + TLS',['trojan','tcp','tls','',443]],['ss','Shadowsocks 2022',['shadowsocks','tcp','none','',8388]]];
var XI_TABS=[['b','Basic'],['tr','Transport'],['sec','Security'],['sn','Sniffing'],['lk','Link and CDN'],['lim','Limits and users'],['fb','Fallbacks']];
var XI_SS=['2022-blake3-aes-128-gcm','2022-blake3-aes-256-gcm','2022-blake3-chacha20-poly1305','chacha20-ietf-poly1305','aes-256-gcm','aes-128-gcm'];
function xiTab(k){$$('#xi_tabs [data-ft]').forEach(function(x){var on=x.dataset.ft==k;x.classList.toggle('on',on);x.setAttribute('aria-selected',on)});$$('#mbox .fsec').forEach(function(s){s.classList.toggle('on',s.dataset.fs==k)});$('#modal .mbody').scrollTop=0}
// opens tab `tab` of the form and marks the fields the admin still has to fill (the first gets the focus)
function xrMark(ids,tab){xrUnmark();xiTab(tab);ids.forEach(function(i,n){var e=$(i);if(!e)return;e.classList.remove('xmark');void e.offsetWidth;e.classList.add('xmark');if(!n)e.focus()})}
function xrUnmark(){$$('.xmark').forEach(function(e){e.classList.remove('xmark')})}
document.addEventListener('input',function(e){if(e.target&&e.target.classList)e.target.classList.remove('xmark')});
/** why an inbound cannot go through a CDN ('' = it can); the same rules as `cdn_unfit` on the panel */
function xrCdnWhy(ib,cdn){var tls=ib.security=='tls',h=(ib.host||'').trim().toLowerCase();
 if(ib.protocol=='shadowsocks')return 'Shadowsocks cannot go through a CDN';
 if(ib.security=='reality')return 'REALITY cannot go through a CDN';
 if(['ws','httpupgrade','xhttp','grpc'].indexOf(ib.network)<0)return 'only WS, HTTPUpgrade, XHTTP and gRPC go through a CDN';
 if(tls&&[443,2053,2083,2087,2096,8443].indexOf(+ib.port)<0)return 'with TLS the CDN only passes ports 443, 2053, 2083, 2087, 2096 and 8443';
 if(!tls&&[80,8080,8880,2052,2082,2086,2095].indexOf(+ib.port)<0)return 'without TLS the CDN only passes ports 80, 8080, 8880, 2052, 2082, 2086 and 2095';
 if(ib.network!='grpc'&&h&&h!=(cdn||'').toLowerCase())return 'the Host of this inbound must be empty (the CDN sends its own domain)';
 return ''}
function xrInbound(id){var d=XR.d;if(!d)return xrLoad().then(function(){if(XR.d)return xrInbound(id)});
 if(!d.servers.length){toast(t('Add an Xray server first'),1);location.hash='#vpn';return}
 return pbLoad().then(function(){xrInForm(id,d)})}
// a field with a small button beside it
function xiSide(id,label,v,btn,o){o=o||{};return '<div><label class="f" for="'+id+'">'+t(label)+'</label><span class="pwf"><input id="'+id+'" class="ltr"'+(o.num?' inputmode="numeric"':'')+' autocomplete="off" spellcheck="false" value="'+esc(v==null?'':v)+'" placeholder="'+esc(o.ph||'')+'"><button type="button" class="ib" id="'+btn+'" aria-label="'+esc(t(o.say))+'" title="'+esc(t(o.say))+'">'+ic('dice',17)+'</button></span>'+(o.after||'')+'</div>'}
function xiHtml(id,d,ib){
 var inp=function(i,label,v,ph,num){return inField(i,t(label),{val:v,ph:ph,num:num})},ck=function(i,label,on,sub){return swField(i,t(label),on,sub?t(sub):'')},grid=function(i,h){return '<div class="setf in"'+(i?' id="'+i+'"':'')+'>'+h+'</div>'},sec=function(k,h){return '<div class="fsec'+(k=='b'?' on':'')+'" data-fs="'+k+'" role="tabpanel">'+h+'</div>'},same=function(l){return l.map(function(x){return [x,x]})},
  alpn=(ib.alpn||'').split(',').map(function(x){return x.trim()}).filter(Boolean),keep=t('unchanged'),any=t('random if empty');
 return '<k-tabs class="ftabs mtabs" id="xi_tabs" role="tablist">'+XI_TABS.map(function(x,i){return '<button type="button" role="tab" data-ft="'+x[0]+'" class="'+(i?'':'on')+'" aria-selected="'+!i+'">'+t(x[1])+'</button>'}).join('')+'</k-tabs>'+
  sec('b',(id?'':'<div class="xpre" role="group" aria-label="'+esc(t('Recommended presets'))+'"><span class="f">'+t('Recommended presets')+'</span>'+XR_PRESETS.map(function(x){return '<button type="button" class="xpre-b" data-pre4="'+x[0]+'"><b>'+t(x[1])+'</b><small class="ltr">'+t(x[2])+'</small></button>'}).join('')+'</div>'+
    '<div class="chipset"><span class="muted">'+t('Quick setup')+':</span>'+XR_QUICK.map(function(x){return '<button type="button" class="ltr" data-pre="'+x[0]+'">'+x[1]+'</button>'}).join('')+'</div>')+
   grid('',inp('xi_rm','Remark',ib.remark,'DE-Reality')+selField('xi_sv',t('Agent server'),ib.server,d.servers.map(function(x){var s=xrSv(x.server);return [x.server,x.name||x.server,{cc:s?s.cc:''}]}))+
    selField('xi_pr',t('Protocol'),ib.protocol,[['vless','VLESS'],['vmess','VMess'],['trojan','Trojan'],['shadowsocks','Shadowsocks'],['tunnel',t('Tunnel to one address (dokodemo-door)')],['mixed',t('SOCKS5 and HTTP proxy')]])+
    xiSide('xi_pt','Port',ib.port||'','xi_rp',{num:1,say:'Random free port',after:'<small class="ferr" id="xi_pte" role="alert"></small>'})+inp('xi_ls0','Listen address',ib.listen,'0.0.0.0'))+
   grid('xi_ss',selField('xi_sm',t('Method'),ib.ss_method,XI_SS,{wide:1}))+xiMore('b',ib))+
  sec('tr',grid('',selField('xi_nw',t('Transport'),ib.network,[['tcp','TCP (RAW)'],['ws','WebSocket'],['grpc','gRPC'],['httpupgrade','HTTPUpgrade'],['xhttp','XHTTP'],['kcp','mKCP']],{wide:1}))+
   grid('xi_tp',inp('xi_pa','Path',ib.path,any)+inp('xi_ho','Host',ib.host))+grid('xi_wsx',inp('xi_hb','Heartbeat (seconds, 0 = off)',ib.heartbeat||'','0',1))+
   grid('xi_xm',selField('xi_md',t('Mode'),ib.mode||'auto',['auto','packet-up','stream-up','stream-one'])+inp('xi_xp','Padding (bytes)',ib.x_padding,'100-1000'))+
   '<div id="xi_gr">'+grid('',inp('xi_svn','Service name',ib.service,any)+inp('xi_au','Authority (in the link)',ib.authority))+ck('xi_mm','Multi mode (in the link)',ib.multi_mode)+'</div>'+
   '<div id="xi_th">'+ck('xi_hh','HTTP header camouflage',ib.header=='http','The TCP stream starts like a plain HTTP request (path and Host above)')+'</div>'+
   grid('xi_kc',inp('xi_km','MTU',ib.kcp_mtu||'','1350',1)+inp('xi_kt','TTI (ms)',ib.kcp_tti||'','50',1)+inp('xi_ku','Uplink (MB/s)',ib.kcp_up||'','5',1)+inp('xi_kd','Downlink (MB/s)',ib.kcp_down||'','20',1))+
   '<div id="xi_ppw">'+ck('xi_pp','Accept PROXY protocol',ib.proxy_protocol,'Only when nginx / HAProxy in front sends it')+'</div>'+
   '<div id="xi_so_w">'+ck('xi_tfo','TCP Fast Open',ib.tfo,'One round trip less for a new connection; some networks drop it')+ck('xi_mpt','Multipath TCP',ib.mptcp,'A phone keeps its connection between Wi-Fi and mobile data, when its app supports it')+grid('',inp('xi_ut','Drop a dead connection after (ms, 0 = system)',ib.user_timeout||'','0',1))+'</div>'+xiMore('tr',ib))+
  sec('sec','<div id="xi_secw" class="setf in">'+selField('xi_sc',t('Security'),ib.security,[['none',t('None')],['tls','TLS'],['reality','REALITY']])+'<div id="xi_fl">'+selField('xi_flw',t('Flow'),ib.flow||'',[['',t('none')],['xtls-rprx-vision','xtls-rprx-vision']])+'</div>'+
    // (4.1) VLESS's own encryption (post-quantum key exchange): the bytes stay unreadable even where TLS ends early
    '<div id="xi_ve">'+selField('xi_ven',t('VLESS encryption'),ib.vless_enc||'',[['',t('off')],['native','native'],['xorpub','xorpub'],['random','random']],{hint:t('Only for apps with a recent Xray core, such as v2rayNG.')})+'</div></div>'+
   '<div id="xi_tls">'+grid('',inp('xi_sni','SNI',ib.sni,'example.com')+selField('xi_tm',t('Lowest TLS version'),ib.tls_min||'',[['',t('Default')],['1.2','1.2'],['1.3','1.3']]))+'<span class="f">ALPN</span>'+xrTicks('xi_al',same(['h3','h2','http/1.1']),alpn.length?alpn:['h2','http/1.1'])+
    ck('xi_rs','Refuse unknown SNI',ib.reject_sni,'Only connections for the name above are answered')+ck('xi_fg','TLS Fragment (client side)',ib.fragment,'The app sends its first packet in pieces, so a filter cannot read the SNI')+
    '<span class="f">'+t('Certificate')+'</span><div class="segl wide" id="xi_cm" role="group" aria-label="'+esc(t('Certificate'))+'">'+[['auto','Automatic (Let\'s Encrypt)'],['pem','Paste (PEM)'],['file','Files on the server']].map(function(x){return '<button type="button" data-cm="'+x[0]+'">'+t(x[1])+'</button>'}).join('')+'</div>'+
    '<div id="xi_cauto">'+xrCertAuto(ib)+'</div><div id="xi_cpem"><label class="f" for="xi_ce">'+t('Certificate')+'</label><textarea id="xi_ce" rows="3" class="ltr" spellcheck="false" placeholder="-----BEGIN CERTIFICATE-----">'+esc(ib.cert||'')+'</textarea><label class="f" for="xi_ke">'+t('Private key')+'</label><textarea id="xi_ke" rows="3" class="ltr" spellcheck="false" placeholder="'+(ib.key=='set'?keep:'-----BEGIN PRIVATE KEY-----')+'"></textarea></div>'+
    grid('xi_cfile',inp('xi_cf','Certificate file',ib.cert_file,'/etc/letsencrypt/live/x/fullchain.pem')+inp('xi_kf','Key file',ib.key_file,'/etc/letsencrypt/live/x/privkey.pem'))+'</div>'+
   '<div id="xi_rl">'+grid('',inField('xi_de',t('Target (dest)'),{val:ib.dest,ph:t('a site you trust')+' :443'})+selField('xi_dp',t('Suggestions'),'',[['',t('Choose…')]].concat(same(d.targets||[])))+
     '<div class="wide"><button type="button" class="b2 sm" id="kd_rt">'+t('Test the sites')+'</button><div id="kd_rtl" class="kd-rtl"></div></div>'+
     inp('xi_na','Server names',ib.names,t('a site you trust'))+xiSide('xi_si','Short IDs',ib.short_ids,'xi_sig',{say:'New'})+inp('xi_pk','Private key',ib.private=='set'?'':ib.private,ib.private=='set'?keep:'')+inp('xi_pb','Public key',ib.public)+
     '<div class="wide"><button type="button" class="b2 sm" id="xi_kg">'+ic('refresh',15)+'<span>'+t('New keys')+'</span></button></div>'+inp('xi_sx','spiderX',ib.spx,'/')+selField('xi_xv','xver',ib.xver||0,[0,1,2])+inp('xi_mt','Largest clock difference (ms, 0 = off)',ib.max_time_diff||'','0',1)+inp('xi_mc','Oldest client version let in',ib.min_client,'1.8.0'))+'</div>'+
   grid('xi_fpw',selField('xi_fp',t('Fingerprint'),ib.fp||'chrome',['chrome','firefox','safari','ios','android','edge','360','qq','random','randomized'],{wide:1}))+'<p class="hint" id="xi_fph">'+t('REALITY only lets in Chrome, Firefox and Safari of today; Chrome works in every app.')+'</p>'+
   '<p class="hint" id="xi_ssn">'+t('Shadowsocks has no TLS or REALITY: its own encryption is enough.')+'</p>'+xiMore('sec',ib))+
  sec('sn',ck('xi_sn','Read the name of the site',ib.sniffing,'Read the site name from the traffic (needed for domain rules)')+'<div id="xi_snw"><span class="f">'+t('Look at')+'</span>'+xrTicks('xi_sd',same(['http','tls','quic','fakedns']),ib.sniff_dest&&ib.sniff_dest.length?ib.sniff_dest:['http','tls','quic'])+
   ck('xi_so','Use it for the destination too',ib.sniff_override,'Off = only for routing (recommended)')+ck('xi_sm2','Metadata only',ib.sniff_meta,'Do not read the content, only the connection details')+xiMore('sn',ib)+'</div>')+
  sec('lk','<div class="xnote">'+t('The links are made from the address of the server. Change something here only when a CDN or another address stands in front of it. A tunnel needs nothing here: its second link is made by itself.')+'</div>'+
   '<div id="xi_cdnw"><h4 class="uf-h">CDN</h4>'+ck('xi_cdn','Also a link through the CDN',ib.cdn,'Users get one more link with this server\'s CDN domain, beside the direct one')+'<p class="hint" id="xi_cdnst"></p></div>'+
   // (3.64) the explicit CDN address: filled, every link and client config of this inbound goes through the CDN
   '<div id="xi_cdaw">'+inField('xi_cda',t('CDN address (to route the traffic through a CDN)'),{val:ib.cdn_address,ph:t('domain behind the CDN, or a clean CDN IP')})+'<p class="hint" id="xi_cdah"></p>'+
   // (3.85) only the CDN reaches the port; only then is the user's address taken from the CDN's header
   ck('xi_cdo','Only through the CDN',!!ib.cdn_only,'The port takes connections from the CDN only; a tunnel to it stops working.')+'</div>'+
   '<h4 class="uf-h">'+t('What the links say')+'</h4>'+grid('',inp('xi_lh','Link address',ib.link_host,t('automatic'))+inp('xi_lp','Link port',ib.link_port||'',String(ib.port||''),1)+inField('xi_ls',t('Link SNI'),{val:ib.link_sni,wide:1}))+
   ck('xi_lt','TLS at the CDN',ib.link_tls,'The CDN has the certificate; the server itself speaks plain WS / gRPC / XHTTP')+xiMore('lk',ib))+
  sec('lim',grid('',inp('xi_tg','Total traffic of the inbound (GB, 0 = unlimited)',ib.total_gb||'','0').replace('<input ','<input inputmode="decimal" ')+inField('xi_ex',t('Stops on (empty = never)'),{val:ib.expire?jdate(ib.expire):'',ph:S.lang=='fa'?'1405/01/01':'2026-01-31'}))+'<p class="hint">'+t('The inbound stops by itself when either is reached.')+'</p>'+xiMore('lim',ib)+
   '<div id="xi_ulw"><span class="f">'+t('Only these users (empty = everyone with Xray)')+'</span>'+((d.user_list||[]).length?'<div class="xi-uq"><input id="xi_uq" type="search" placeholder="'+esc(t('Search'))+'" aria-label="'+esc(t('Search'))+'"><button type="button" class="b2 sm" id="xi_ua">'+t('All')+'</button><button type="button" class="b2 sm" id="xi_un">'+t('None')+'</button></div><div id="xi_ul">'+
     xrTicks('xi_u',d.user_list.map(function(u){return [String(u.id),u.name,u.name.toLowerCase()]}),(ib.only||[]).map(String),1)+'</div>':'<p class="muted">'+t('No users with Xray yet: tick Xray in a user\'s form')+'</p>')+'</div>')+
  sec('fb','<p class="hint">'+t('Traffic that is not ours goes to these destinations (VLESS / Trojan over TCP with TLS).')+'</p><div id="xi_fbl"></div><button type="button" class="b2" id="xi_fba">'+ic('plus',15)+'<span>'+t('Add fallback')+'</span></button>')}
function xrInForm(id,d){
 var ib=d.inbounds.filter(function(x){return x.id==id})[0]||{enabled:true,protocol:'vless',network:'tcp',security:'reality',port:xrFreePort(d.servers[0].server),server:d.servers[0].server,flow:'xtls-rprx-vision',dest:'',names:'',fp:'chrome',sniffing:true,ss_method:'2022-blake3-aes-128-gcm',only:[],fallbacks:[],sniff_dest:[]};
 var st=id?xrState(ib):null,FB=JSON.parse(JSON.stringify(ib.fallbacks||[]));
 modal(mhead(t(id?'Edit inbound':'New inbound'),id?ib.remark||ib.protocol:'Xray',st?kBadge(t(st[1]),st[0]):'')+xiHtml(id,d,ib)+mfoot('xi_go',t(id?'Save changes':'Create inbound')),'wide');
 $('#xi_tabs').onclick=function(e){var b=e.target.closest('[data-ft]');if(b)xiTab(b.dataset.ft)};
 var fbDraw=function(){$('#xi_fbl').innerHTML=FB.map(function(f,i){return '<div class="box"><div class="setf in">'+[['dest','Destination (port or address:port)'],['path','Path'],['alpn','ALPN'],['name','SNI (name)']].map(function(k){return inField('xf_'+k[0]+i,t(k[1]),{val:f[k[0]]}).replace('<input ','<input data-i="'+i+'" data-fk="'+k[0]+'" ')}).join('')+
   selField('xf_x'+i,'xver',f.xver||0,[0,1,2]).replace('<k-select ','<k-select data-i="'+i+'" data-fk="xver" ')+'</div><button type="button" class="b2 sm bd" data-fd="'+i+'">'+ic('trash',15)+'<span>'+t('Delete')+'</span></button></div>'}).join('')||'<p class="muted">'+t('No fallbacks')+'</p>'};
 $('#xi_fbl').oninput=$('#xi_fbl').onchange=function(e){var x=e.target;if(x.dataset.fk)FB[+x.dataset.i][x.dataset.fk]=x.dataset.fk=='xver'?+x.value:x.value};
 $('#xi_fbl').onclick=function(e){var b=e.target.closest('[data-fd]');if(b){FB.splice(+b.dataset.fd,1);fbDraw()}};
 xiBind(ib);fbDraw();$('#xi_fba').onclick=function(){FB.push({dest:'',path:'',alpn:'',name:'',xver:0});fbDraw()};
 var srv=function(){return d.servers.filter(function(z){return z.server==$('#xi_sv').value})[0]||{}},cm=ib.acme?'auto':ib.cert_file?'file':(id?'pem':(srv().domain?'auto':'pem'));
 var show=function(i,on){var e=$(i);if(e)e.hidden=!on},warn=function(txt){return '<span class="c-y">'+txt+'</span>'};
 var ui=function(){var pr=$('#xi_pr').value,nw=$('#xi_nw').value,ss=pr=='shadowsocks',own=xiOwn(pr),dm=srv().domain||'';if(ss||own){$('#xi_nw').value='tcp';nw='tcp'}
  if($('#xi_sc').value=='reality'&&(['vless','trojan'].indexOf(pr)<0||['tcp','grpc','xhttp'].indexOf(nw)<0))$('#xi_sc').value='tls';
  var sc=ss||own?'none':$('#xi_sc').value;xiShow(pr,nw,sc);
  show('#xi_secw',!ss);show('#xi_ssn',ss);show('#xi_ss',ss);show('#xi_tp',['ws','httpupgrade','xhttp'].indexOf(nw)>=0||nw=='tcp'&&sc=='none'&&!ss&&$('#xi_hh').checked);show('#xi_wsx',nw=='ws');show('#xi_xm',nw=='xhttp');show('#xi_gr',nw=='grpc');show('#xi_th',nw=='tcp'&&sc=='none'&&!ss);show('#xi_kc',nw=='kcp');show('#xi_ppw',nw!='kcp');show('#xi_so_w',nw!='kcp');
  show('#xi_fl',pr=='vless'&&nw=='tcp'&&sc!='none');show('#xi_ve',pr=='vless');show('#xi_snw',$('#xi_sn').checked);
  var ho=(id&&$('#xi_sv').value==ib.server&&+unN($('#xi_pt').value)==ib.port)?null:pbHolder($('#xi_sv').value,unN($('#xi_pt').value),nw=='kcp',id);$('#xi_pte').textContent=ho?t('This port is used by')+' '+ho.name:'';show('#xi_tls',sc=='tls');show('#xi_rl',sc=='reality');show('#xi_fpw',sc!='none'||$('#xi_lt').checked);show('#xi_fph',sc=='reality');
  $('#xi_fp').options.forEach(function(o){o.disabled=sc=='reality'&&['chrome','firefox','safari'].indexOf(o.value)<0});if(sc=='reality'&&['chrome','firefox','safari'].indexOf($('#xi_fp').value)<0)$('#xi_fp').value='chrome';
  $('#xi_nw').disabled=ss||own;show('#xi_cdnw',!own);show('#xi_ulw',!own);
  show('#xi_cpem',cm=='pem');show('#xi_cfile',cm=='file');show('#xi_cauto',cm=='auto');$$('#xi_cm [data-cm]').forEach(function(x){x.classList.toggle('on',x.dataset.cm==cm)});
  $('#xi_sni').placeholder=cm=='auto'&&dm?dm:'example.com';$('#xi_cdom').innerHTML=dm?t('Empty SNI = the server\'s domain and certificate')+': '+kTech(dm):t('This server has no domain: write one in SNI, or give the server a domain (Edit server).');
  $('#xi_tabs [data-ft="fb"]').hidden=!((pr=='vless'||pr=='trojan')&&nw=='tcp'&&sc!='reality');
  $('#xi_sc').options.forEach(function(o){if(o.value=='reality')o.disabled=['vless','trojan'].indexOf(pr)<0||['tcp','grpc','xhttp'].indexOf(nw)<0});
  var cdn=srv().cdn||'',me={protocol:pr,network:nw,security:sc,port:+unN($('#xi_pt').value)||0},why=xrCdnWhy(Object.assign({host:$('#xi_ho').value},me),cdn),
   // the CDN address only for an inbound a CDN can carry (never REALITY, Shadowsocks or plain TCP / mKCP)
   hard=xrCdnWhy(Object.assign({host:''},me),''),cda=$('#xi_cda'),ok=!hard||/^with(out)? TLS/.test(hard);
  cda.disabled=!ok;show('#xi_cdaw',ok&&!own);if(!ok)cda.value='';show('#xi_cdo',true);
  $('#xi_cdah').innerHTML=ok&&hard?warn(t(hard)):t('Filled in: users connect through this address. Empty: straight to the server.');
  $('#xi_cdnst').innerHTML=why?warn(t('Does not go through a CDN')+': '+t(why)):'<span class="c-g">'+t('Goes through a CDN')+'</span>'+(cdn?' · '+kTech(cdn)+($('#xi_cdn').checked?'':' · '+t('switch it on to give users the CDN link')):' · '+t('write the CDN address of this server first (Servers)'))};
 ['#xi_pr','#xi_nw','#xi_sc','#xi_lt','#xi_hh','#xi_sv','#xi_cdn','#xi_sn'].forEach(function(s){$(s).onchange=ui});['#xi_pt','#xi_ho'].forEach(function(s){$(s).addEventListener('input',ui)});
 $('#xi_cm').onclick=function(e){var b=e.target.closest('[data-cm]');if(b){cm=b.dataset.cm;ui()}};ui();
 $('#xi_dp').onchange=function(){if(!this.value)return;xiTarget(this.value);this.value=''};$('#kd_rt').onclick=xiTest;
 $('#xi_sig').onclick=function(){var b=this;b.disabled=true;api('POST','/api/xray/keys').then(function(k){b.disabled=false;$('#xi_si').value=(k.short_ids||[k.short_id]).join(',')}).catch(function(e){b.disabled=false;fail(e)})};
 $('#xi_rp').onclick=function(){$('#xi_pt').value=xrFreePort($('#xi_sv').value,true);ui()};
 $('#xi_kg').onclick=function(){api('POST','/api/xray/keys').then(function(k){$('#xi_pk').value=k.private;$('#xi_pb').value=k.public;if(!$('#xi_si').value)$('#xi_si').value=(k.short_ids||[k.short_id]).join(',')}).catch(fail)};
 if($('#xi_uq')){$('#xi_uq').oninput=function(){var q=this.value.toLowerCase();$$('#xi_ul [data-un]').forEach(function(l){l.hidden=!!q&&l.dataset.un.indexOf(q)<0})};
  $('#xi_ua').onclick=function(){$$('.xi_u').forEach(function(c){if(!c.parentNode.hidden)c.checked=true})};$('#xi_un').onclick=function(){$$('.xi_u').forEach(function(c){c.checked=false})}}
 var set=function(i,v){$(i).value=v},portFor=function(p){return pbHolder($('#xi_sv').value,p,null,id)?xrFreePort($('#xi_sv').value,true):p};
 $$('#mbox [data-pre]').forEach(function(b){b.onclick=function(){var k=b.dataset.pre,x=XR_QUICK.filter(function(z){return z[0]==k})[0],P=x[2];
  set('#xi_pr',P[0]);set('#xi_nw',P[1]);set('#xi_sc',P[2]);set('#xi_flw',P[3]);if(!$('#xi_rm').value)set('#xi_rm',x[1].replace(/\s+/g,'').replace(/\+/g,'-'));
  set('#xi_pt',portFor(P[4]));if(k=='vw')$('#xi_lt').checked=false;if(k=='vw'||k=='gc')$('#xi_cdn').checked=true;ui();if(P[2]=='reality'&&!$('#xi_de').value)xrMark(['#xi_de','#xi_na'],'sec');toast(t('Filled in: check the Security tab'))}});
 // the four recommended presets (3.65): every field they need, nothing the admin must choose (a REALITY
 // target, a CDN address) is made up; those fields are marked instead
 $$('#mbox [data-pre4]').forEach(function(b){b.onclick=function(){var P=XR_PRESETS.filter(function(x){return x[0]==b.dataset.pre4})[0],c=P[3];xrUnmark();
  set('#xi_pr',c.protocol);set('#xi_nw',c.network);set('#xi_sc',c.security);set('#xi_flw',c.flow||'');set('#xi_fp',c.fp||'chrome');if(c.mode)set('#xi_md',c.mode);
  if(c.alpn)$$('.xi_al').forEach(function(x){x.checked=c.alpn.indexOf(x.value)>=0});
  $('#xi_fg').checked=!!c.fragment;$('#xi_cdn').checked=false;$('#xi_lt').checked=false;if(c.network!='tcp')$('#xi_hh').checked=false;if(!c.cdn)set('#xi_cda','');
  // TLS: the server's own certificate (Let's Encrypt) when it has a domain
  if(c.security=='tls'&&srv().domain)cm='auto';
  // the name: the preset's, unless the admin wrote one (another preset's name is replaced)
  var rm=$('#xi_rm').value.trim();if(!rm||XR_PRESETS.some(function(x){return t(x[1])==rm}))set('#xi_rm',t(P[1]));
  set('#xi_pt',portFor(c.port));ui();
  if(c.security=='reality'&&(!$('#xi_de').value||!$('#xi_na').value))xrMark(['#xi_de','#xi_na'],'sec');
  else if(c.cdn)xrMark(['#xi_cda'],'lk');
  else if(c.security=='tls'&&!srv().domain&&!$('#xi_sni').value)xrMark(['#xi_sni'],'sec');
  toast(t('Filled in')+': '+t(P[1]))}});
 $('#xi_go').onclick=function(){var me=this,v=function(i){return $(i).value.trim()},n=function(i){return +unN(v(i))||0},on=function(i){return $(i).checked},pr=$('#xi_pr').value,cda=$('#xi_cda').disabled?'':v('#xi_cda'),ex=v('#xi_ex'),expire=ib.expire&&ex==jdate(ib.expire)?ib.expire:dateTs(ex,'23:59');
  if(isNaN(expire)){xrMark(['#xi_ex'],'lim');return toast(t('Invalid date'),1)}
  var b={id:id||'',enabled:ib.enabled!==false,remark:v('#xi_rm'),server:$('#xi_sv').value,protocol:pr,port:n('#xi_pt'),listen:v('#xi_ls0'),network:$('#xi_nw').value,security:pr=='shadowsocks'||xiOwn(pr)?'none':$('#xi_sc').value,
   path:v('#xi_pa'),host:v('#xi_ho'),mode:$('#xi_md').value,service:v('#xi_svn'),header:on('#xi_hh')?'http':'',flow:$('#xi_flw').value,vless_enc:pr=='vless'?$('#xi_ven').value:'',ss_method:$('#xi_sm').value,ss_key:ib.ss_key||'',
   heartbeat:n('#xi_hb'),x_padding:v('#xi_xp'),authority:v('#xi_au'),multi_mode:on('#xi_mm'),kcp_mtu:n('#xi_km'),kcp_tti:n('#xi_kt'),kcp_up:n('#xi_ku'),kcp_down:n('#xi_kd'),proxy_protocol:on('#xi_pp'),
   sni:v('#xi_sni'),alpn:xrTicked('xi_al').join(','),tls_min:$('#xi_tm').value,reject_sni:on('#xi_rs'),
   acme:cm=='auto',cert:cm=='pem'?v('#xi_ce'):'',key:cm=='pem'?(v('#xi_ke')||(ib.key=='set'?'set':'')):'',cert_file:cm=='file'?v('#xi_cf'):'',key_file:cm=='file'?v('#xi_kf'):'',fp:$('#xi_fp').value,fragment:pr!='shadowsocks'&&$('#xi_sc').value=='tls'&&on('#xi_fg'),
   dest:v('#xi_de'),names:v('#xi_na'),private:v('#xi_pk')||(ib.private=='set'?'set':''),public:v('#xi_pb'),short_ids:v('#xi_si'),spx:v('#xi_sx'),xver:+$('#xi_xv').value||0,max_time_diff:n('#xi_mt'),min_client:v('#xi_mc'),tfo:on('#xi_tfo'),mptcp:on('#xi_mpt'),user_timeout:n('#xi_ut'),
   sniffing:on('#xi_sn'),sniff_dest:xrTicked('xi_sd'),sniff_override:on('#xi_so'),sniff_meta:on('#xi_sm2'),
   cdn:on('#xi_cdn'),cdn_address:cda,cdn_only:!!cda&&on('#xi_cdo'),link_host:v('#xi_lh'),link_port:n('#xi_lp'),link_tls:on('#xi_lt'),link_sni:v('#xi_ls'),total_gb:n('#xi_tg'),expire:expire,
   only:xrTicked('xi_u').map(Number),fallbacks:FB.filter(function(f){return String(f.dest).trim()})};
  try{b.more=xiMoreRead(ib,b.protocol)}catch(e){return fail(e)}
  // the HTTP camouflage exists only on plain TCP (no TLS, REALITY or Shadowsocks): hidden there, never sent
  if(b.network!='tcp'||b.security!='none'||b.protocol=='shadowsocks')b.header='';
  if(b.private&&b.private!='set'&&!b.public){xrMark(['#xi_pb'],'sec');return toast(t('Public key'),1)}
  if(!b.port){xrMark(['#xi_pt'],'b');return toast(t('the port is required'),1)}
  if(b.acme&&b.security=='tls'&&!b.sni&&!srv().domain){xrMark(['#xi_sni'],'sec');return toast(t('Write the domain in SNI'),1)}
  me.disabled=true;api('POST','/api/xray/inbounds',b).then(function(r){closeModal();toast(t(r&&r.refused?r.refused:'Saved'),r&&r.refused?1:0);return xrLoad()}).catch(function(e){me.disabled=false;fail(e)})}}
function xrCertAuto(ib){return '<p class="hint" id="xi_cdom"></p><p class="hint">'+t('The server takes the certificate and renews it. The domain must point to the server.')+'</p>'+
 (!ib.acme?'':ib.state=='nocert'?kRow(t(ib.cert_err?'Certificate error':'Waiting for the certificate'),ib.cert_err?kTech(ib.cert_err):'',kBadge(t(ib.cert_err?'error':'waiting'),ib.cert_err?'r':'y')):kRow('SSL',t('renewed by itself'),kBadge(t('Active'),'g')))}
// ---- REALITY: the suggested targets tried from the panel's server; one that works is taken with a tap
function xiTarget(x){$('#xi_de').value=x;$('#xi_na').value=x.split(':')[0]}
function xiTest(){var b=$('#kd_rt'),box=$('#kd_rtl');b.disabled=true;b.textContent=t('Testing…');box.innerHTML='';
 api('POST','/api/xray/reality/test',{targets:(XR.d&&XR.d.targets)||[]}).then(function(r){if(!b.isConnected)return;b.disabled=false;b.textContent=t('Test again');
  var res=(r.results||[]).sort(function(a,c){return (c.ok-a.ok)||((a.ms||9e9)-(c.ms||9e9))});
  box.innerHTML='<small class="hint">'+t('Tested from the panel server: TLS 1.3, a valid certificate and HTTP/2. Tap one to use it.')+'</small><div class="kd-rtg">'+res.map(function(x){return '<button type="button" class="kd-rt" data-t="'+esc(x.target)+'" title="'+esc(x.cdn?t('Behind a shared CDN: strangers could use your server through it'):x.error||'')+'"><span class="dot '+(x.ok?'g':x.tls13?'y':'r')+'"></span>'+kTech(x.target.split(':')[0])+(x.ms?'<small class="tech">'+N(x.ms)+' ms</small>':'')+(x.cdn?kuTag('CDN','y'):'')+'</button>'}).join('')+'</div>';
  box.onclick=function(e){var c=e.target.closest('.kd-rt');if(!c)return;xiTarget(c.dataset.t);$$('.kd-rt',box).forEach(function(z){z.classList.toggle('on',z==c)})}}).catch(function(e){if(b.isConnected){b.disabled=false;b.textContent=t('Test the sites')}fail(e)})}

// ---- (4.1) the port book: what every core, inbound, tunnel and program of every server uses (GET /api/ports). A new
// inbound gets a port that nothing uses on any server; 443 only while it is free on its own server
var PB=null;
function pbLoad(){return api('GET','/api/ports').then(function(r){PB=r}).catch(function(e){PB={used:[],free:{}};fail(e)})}
function pbHolder(sid,port,udp,id){return ((PB||{}).used||[]).filter(function(x){return x.server==sid&&x.port==+port&&(udp==null||x.udp==udp)&&x.id!=id})[0]}
function xrFreePort(sid,random){if(!random&&!pbHolder(sid,443,false))return 443;
 var used=((PB||{}).used||[]).map(function(x){return x.port}),bad=[10085,10853,10854];
 for(var i=0;i<200;i++){var p=10000+Math.floor(Math.random()*20000);if(used.indexOf(p)<0&&bad.indexOf(p)<0)return p}return PB.free.xray||''}

// ---- the users of an inbound with their links
function xrClients(id){var ib=xrIb(id)||{};
 modal(mhead(t('Users and links'),ib.remark||ib.protocol)+'<label class="srch">'+ic('search',16)+'<input id="xc_q" type="search" autocomplete="off" placeholder="'+esc(t('Search'))+'" aria-label="'+esc(t('Search'))+'"></label><div id="xc_qr"></div><div id="xc_l" class="ugrid2">'+skel()+'</div>'+mfoot('','',{no:'Close'}),'uedit');
 api('GET','/api/xray/inbounds/'+encodeURIComponent(id)+'/clients').then(function(r){var list=r.clients||[],q=$('#xc_q');if(!q)return;
  var draw=function(){var f=q.value.toLowerCase(),l=list.filter(function(c){return !f||c.name.toLowerCase().indexOf(f)>=0});
   $('#xc_l').innerHTML=l.length?l.map(function(c){var b=function(k,icon,label){return '<button type="button" class="ib" data-do="'+k+'" data-u="'+esc(c.id)+'" aria-label="'+esc(t(label)+' · '+c.name)+'" title="'+esc(t(label))+'">'+ic(icon,16)+'</button>'};
    return '<div class="krow"><span class="dot '+(c.online?'g':c.active?'':'r')+'"></span><span class="krow-t"><b><bdi class="ltr">'+esc(c.name)+'</bdi></b><small>'+kTech(bytes(c.used)+(c.limit_gb>0?' / '+N(c.limit_gb)+' GB':''))+(c.active?'':' · '+t('Inactive'))+'</small></span><span class="krow-e">'+(c.link?b('copy','copy','Copy')+b('qr','qr','QR code')+b('more','dots','More'):'<small class="muted">'+t('No address')+'</small>')+'</span></div>'}).join(''):kEmpty('users',t(list.length?'Nothing found':'No users with Xray yet: tick Xray in a user\'s form'))};
  $('#xc_l').onclick=function(e){var b=e.target.closest('[data-do]');if(!b)return;var c=list.filter(function(x){return String(x.id)==b.dataset.u})[0],k=b.dataset.do;
   if(k=='copy')copy(c.link);
   else if(k=='qr'){$('#xc_qr').innerHTML='<p class="kcenter ltr">'+esc(c.name)+'</p><div id="xc_qi"></div>';qrInto($('#xc_qi'),c.link);$('#modal .mbody').scrollTop=0}
   else kMenu(b,c.name,(c.cdn_link?[[t('Copy the CDN link'),function(){copy(c.cdn_link)},'','cloud']]:[]).concat([[t('Full client config'),function(){xrClientCfg(id,c.id,c.name)},'','braces']]))};
  q.oninput=draw;draw()}).catch(fail)}
// (3.64) opened from the user's configs in «Users»: the inbounds a user gets (on, and not limited to other users), each with its full config
function xrUserCfgs(uid){var d=XR.d,u=findU(uid);if(!d||!u)return;
 var ibs=d.inbounds.filter(function(ib){return ib.enabled&&(!ib.only||!ib.only.length||ib.only.indexOf(uid)>=0)});
 modal(mhead(t('Xray configs'),u.username)+(ibs.length?ibs.map(function(ib){return '<div class="krow"><span class="dot '+xrState(ib)[0]+'"></span><span class="krow-t"><b><bdi>'+esc(ib.remark||ib.protocol)+'</bdi></b><small class="tech">'+esc(xrIbWhat(ib)+' · '+xrName(ib.server))+'</small></span><span class="krow-e"><button type="button" class="b2 sm" data-cf="'+esc(ib.id)+'">'+t('Full client config')+'</button></span></div>'}).join(''):kEmpty('ports',t('No Xray inbound yet')))+mfoot('','',{no:'Close'}),'wide');
 $$('#mbox [data-cf]').forEach(function(b){b.onclick=function(){xrClientCfg(b.dataset.cf,uid,u.username)}})}
// one inbound, one user: the share link and the complete client config, to copy or download
function xrClientCfg(ibid,uid,name){api('GET','/api/xray/inbounds/'+encodeURIComponent(ibid)+'/client/'+encodeURIComponent(uid)).then(function(r){
  var tx=JSON.stringify(r.config,null,2),safe=function(x){return String(x).replace(/[^A-Za-z0-9_-]/g,'_')};
  modal(mhead(t('Full client config'),name)+'<span class="f">'+t('Share link')+'</span><div class="klink"><bdi class="tech">'+esc(r.link)+'</bdi><button type="button" class="ib" id="xcf_cl" aria-label="'+esc(t('Copy link'))+'" title="'+esc(t('Copy link'))+'">'+ic('copy',16)+'</button></div><pre class="cmd ltr">'+esc(tx)+'</pre>'+
   mfoot('xcf_cp',ic('copy',16)+' '+t('Copy config'),{no:'Close',pre:'<button type="button" class="b2" id="xcf_dl">'+t('Download')+'</button>'}),'wide');
  $('#xcf_cp').onclick=function(){copy(tx)};$('#xcf_cl').onclick=function(){copy(r.link)};
  $('#xcf_dl').onclick=function(){dlText(safe(name||'client')+'-'+safe(ibid)+'.json',tx,'application/json')}}).catch(fail)}
// a text the browser saves as a file
function dlText(fname,text,type){var a=document.createElement('a'),u=URL.createObjectURL(new Blob([text],{type:type||'text/plain'}));
 a.href=u;a.download=fname;document.body.appendChild(a);a.click();document.body.removeChild(a);setTimeout(function(){URL.revokeObjectURL(u)},2000)}
