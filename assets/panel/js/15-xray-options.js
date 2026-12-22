// ==================================================================== Xray: every option of inbounds, outbounds, balancers and DNS
// One small form from a list of fields: [key, kind, label, hint, extra]. Kinds: t text, n number, c switch, s choice
// (extra = its choices), a lines, j a JSON object (extra = the placeholder of the others). p = what the ids begin with.
function xfEl(p,k){return document.getElementById(p+'_'+k)}
function xf(p,spec,o){o=o||{};return '<div class="setf in">'+spec.map(function(x){
 var id=p+'_'+x[0],v=o[x[0]],hint=x[3]?'<small class="hint">'+t(x[3])+'</small>':'',lb='<label class="f" for="'+id+'">'+t(x[2])+'</label>';
 if(x[1]=='c')return '<label class="ku-sw wide" for="'+id+'"><span class="ku-swt"><b>'+t(x[2])+'</b>'+(x[3]?'<small>'+t(x[3])+'</small>':'')+'</span><span class="sw"><input type="checkbox" id="'+id+'"'+(v?' checked':'')+'><span></span></span></label>';
 if(x[1]=='s')return '<div>'+lb+'<select id="'+id+'">'+x[4].map(function(c){c=[].concat(c);return '<option value="'+esc(c[0])+'"'+(String(v==null?'':v)==c[0]?' selected':'')+'>'+esc(c.length>1?t(c[1]):c[0])+'</option>'}).join('')+'</select>'+hint+'</div>';
 if(x[1]=='a'||x[1]=='j')return '<div class="wide">'+lb+'<textarea id="'+id+'" rows="3" class="ltr" spellcheck="false" placeholder="'+esc(x[4]||'')+'">'+esc(x[1]=='j'?(v&&Object.keys(v).length?JSON.stringify(v,null,1):''):v||'')+'</textarea>'+hint+'</div>';
 return '<div>'+lb+'<input id="'+id+'" class="ltr"'+(x[1]=='n'?' inputmode="numeric"':'')+' autocomplete="off" spellcheck="false" value="'+esc(v==null||v===0?'':v)+'" placeholder="'+esc(x[4]||'')+'">'+hint+'</div>'}).join('')+'</div>'}
// the values of a form; one that does not read is an error that names its field
function xfRead(p,spec){var o={};spec.forEach(function(x){var e=xfEl(p,x[0]);if(!e)return;var v=x[1]=='c'?e.checked:unN(e.value).trim();
  if(x[1]=='n')v=+v||0;
  if(x[1]=='j'){var j={};if(v)try{j=JSON.parse(v)}catch(er){j=null}if(!j||typeof j!='object'||Array.isArray(j))throw new Error(t(x[2])+': '+t('this is not a JSON object'));v=j}
  o[x[0]]=v});return o}
// an object of Xray's own names: what is empty is not in it, and names without a field are on its JSON line
var XF_REST=['_','j','Other options of it (JSON, by Xray\'s names)',''];
function xfPart(p,spec,o,ph){o=o||{};var rest=Object.assign({},o);spec.forEach(function(x){delete rest[x[0]]});return xf(p,spec.concat([XF_REST.concat([ph||'{}'])]),Object.assign({},o,{_:rest}))}
function xfPartRead(p,spec){var r=xfRead(p,spec.concat([XF_REST])),o=r._||{};delete r._;
 Object.keys(r).forEach(function(k){var v=r[k];if(v!==''&&v!==0&&v!==false)o[k]=typeof v=='string'&&/^\d+$/.test(v)?+v:v});return o}
function xfMore(title,body,key,open){return '<details class="secc u-mt3"'+(key?' data-xm="'+key+'"':'')+(open?' open':'')+'><summary>'+t(title)+'<span class="chev">'+ic('chev',14)+'</span></summary><div class="bd2">'+body+'</div></details>'}

// ---------------------------------------------------------------- inbounds
var XI={
 tls:[['tls_max','s','Highest TLS version','',[['','Default'],['1.2'],['1.3']]],['ciphers','t','Cipher suites (TLS 1.2)','','TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256'],['curves','t','Key exchange (curves)','','X25519MLKEM768, X25519'],
  ['ech','t','Encrypted Client Hello: the name others see','The real name is hidden. The apps get the key with their link. Empty = off.','www.example.com']],
 reality:[['max_client','t','Newest client version let in','','26.11.9'],['free_mb','n','Strangers: MB of the target at full speed','','1'],['then_kb','n','Strangers: then KB a second','','32'],
  ['mldsa','c','Second signature (ML-DSA-65)','Safe from quantum computers. The links get long, and old apps do not read them.']],
 xhttp:[['scMaxEachPostBytes','t','Largest piece of an upload (bytes)','','1000000'],['scMinPostsIntervalMs','t','Least time between uploads (ms)','','30'],['scMaxBufferedPosts','t','Uploads that may wait','','30'],['scStreamUpServerSecs','t','Sign of life of stream-up (seconds)','','20-80'],
  ['noSSEHeader','c','Without the SSE header',''],['noGRPCHeader','c','Without the gRPC header',''],['xPaddingObfsMode','c','Hide the padding','']],
 kcp:[['kcp_cwnd','n','Window multiplier','','1'],['kcp_window','n','Largest sending window (bytes)','','2097152']],
 sock:[['tcpCongestion','s','Congestion control','',[['','Of the server'],['bbr'],['cubic'],['reno']]],['tcpKeepAliveIdle','t','Quiet connection: first sign of life after (seconds)','','45'],['tcpKeepAliveInterval','t','… then every (seconds)','','45'],['tcpMaxSeg','t','Largest TCP segment (bytes)','','1360'],['tcpWindowClamp','t','Largest TCP window (bytes)','','600']],
 all:[['headers','a','Headers of its own (one per line, Name: value)','','X-Powered-By: PHP/8.3']],
 mask:[['mask','j','How the packets look (finalmask, JSON)','Both sides need it: the links carry it, and only apps with a new Xray read it.','{"tcp":[{"type":"fragment","settings":{"packets":"tlshello","length":"100-200","delay":"10-20"}}]}']],
 json:[['json','j','Anything else of the inbound (JSON, by Xray\'s names)','Laid over the finished inbound. Not the users, the port or the protocol.','{"sniffing":{"routeOnly":true}}']],
 sniff:[['sniff_skip','a','Not for these names (one per line)','','courier.push.apple.com'],['sniff_skip_ip','a','Not for these addresses (one per line)','','1.1.1.1/32']],
 reset:[['reset','s','Start again from zero','',[['','Never'],['day','Every day'],['week','Every week'],['month','Every month']]]],
 tunnel:[['to','t','Send everything to (address)','','example.com'],['to_port','n','… and port','','443'],['nets','s','Network','',[['tcp,udp','TCP + UDP'],['tcp','TCP'],['udp','UDP']]]],
 mixed:[['user','t','Username','','auto'],['pass','t','Password','','auto']]};
var XI_EXT=[['name','t','Name in the link','','Relay'],['host','t','Address','','relay.example.com'],['port','n','Port','','443'],['tls','s','TLS','',[['','As the inbound'],['tls','On'],['none','Off']]],['sni','t','SNI','',''],['fp','s','Fingerprint','',[['','As the inbound'],['chrome'],['firefox'],['safari'],['ios'],['android'],['edge'],['random']]],['alpn','t','ALPN','','h2,http/1.1']];
// protocols that carry no users of the panel
function xiOwn(pr){return pr=='tunnel'||pr=='mixed'}
// the options of one tab of the inbound's form
function xiMore(tab,ib){var m=ib.more||{},lines=Object.assign({},m,{headers:Object.keys(m.headers||{}).map(function(k){return k+': '+m.headers[k]}).join('\n')});
 if(tab=='b')return '<div data-xm="tunnel">'+xf('xm',XI.tunnel,Object.assign({nets:'tcp,udp'},m,m.nets?{}:{nets:'tcp,udp'}))+'</div><div data-xm="mixed">'+xf('xm',XI.mixed,Object.assign({},m,{pass:m.pass=='set'?'':m.pass}))+'<p class="hint">'+t('A SOCKS5 and HTTP proxy for you alone, with one account. Empty = made by the panel.')+(m.pass=='set'?' '+t('Password')+': '+t('unchanged'):'')+'</p></div>';
 if(tab=='tr')return xfMore('XHTTP: more options',xfPart('xmx',XI.xhttp,m.xhttp,'{"xmux":{"maxConcurrency":"16-32"}}'),'xhttp')+xfMore('mKCP: more options',xf('xm',XI.kcp,m),'kcp')+xfMore('Headers',xf('xm',XI.all,lines),'headers')+
  xfMore('Connection (socket)',xfPart('xms',XI.sock,m.sock,'{"mark":255}'),'sock')+xfMore('Disguise and raw JSON',xf('xm',XI.mask.concat(XI.json),m),'raw');
 if(tab=='sec')return xfMore('TLS: more options',xf('xm',XI.tls,m),'tls')+xfMore('REALITY: more options',xf('xm',XI.reality,m),'reality');
 if(tab=='sn')return xfMore('Exceptions',xf('xm',XI.sniff,m),'sniff');
 if(tab=='lk')return '<div class="u-mt3"><b>'+t('Other addresses of this inbound')+'</b><p class="muted u-mb2">'+t('Each one gives every user one more link: a relay, a second name, a clean IP.')+'</p><div id="xm_ext"></div><button type="button" class="b2" id="xm_exta">'+ic('plus',14)+' '+t('Add address')+'</button></div>';
 return '<div class="u-mt3">'+xf('xm',XI.reset,m)+'</div>'}
// what the form shows for this protocol, transport and security
function xiShow(pr,nw,sc){var on={tunnel:pr=='tunnel',mixed:pr=='mixed',xhttp:nw=='xhttp',kcp:nw=='kcp',headers:['ws','httpupgrade','xhttp'].indexOf(nw)>=0,sock:nw!='kcp',raw:true,tls:sc=='tls',reality:sc=='reality',sniff:true};
 $$('#mbox [data-xm]').forEach(function(e){e.style.display=on[e.dataset.xm]?'':'none'});
 ['sec','lk'].forEach(function(k){var b=$('#xi_tabs [data-ft="'+k+'"]');if(b)b.style.display=xiOwn(pr)?'none':''})}
var XIEXT=[];
function xiExtDraw(){var el=$('#xm_ext');if(!el)return;el.innerHTML=XIEXT.map(function(x,i){return '<div class="box u-mb2">'+xf('xe'+i,XI_EXT,x)+'<button type="button" class="b2 bd u-mt2" data-xd="'+i+'">'+ic('trash',14)+' '+t('Delete')+'</button></div>'}).join('');
 $$('#xm_ext [data-xd]').forEach(function(b){b.onclick=function(){XIEXT=xiExtRead();XIEXT.splice(+b.dataset.xd,1);xiExtDraw()}})}
function xiExtRead(){return XIEXT.map(function(x,i){return Object.assign({},x,xfRead('xe'+i,XI_EXT))})}
function xiBind(ib){XIEXT=JSON.parse(JSON.stringify((ib.more||{}).ext||[]));xiExtDraw();$('#xm_exta').onclick=function(){XIEXT=xiExtRead();XIEXT.push({name:'',host:'',port:0,tls:'',sni:'',fp:'',alpn:''});xiExtDraw()}}
// all of it for the save; a field that does not read throws
function xiMoreRead(ib,pr){var m=Object.assign({},ib.more||{});
 [XI.tls,XI.reality,XI.kcp,XI.mask,XI.json,XI.sniff,XI.reset].forEach(function(s){Object.assign(m,xfRead('xm',s))});
 if(pr=='tunnel')Object.assign(m,xfRead('xm',XI.tunnel));
 if(pr=='mixed'){var a=xfRead('xm',XI.mixed);m.user=a.user;m.pass=a.pass||(m.pass=='set'?'set':'')}
 m.xhttp=xfPartRead('xmx',XI.xhttp);m.sock=xfPartRead('xms',XI.sock);m.headers={};
 xfRead('xm',XI.all).headers.split('\n').forEach(function(l){l=l.trim();if(!l)return;var i=l.indexOf(':');if(i<1)throw new Error(t('Headers of its own (one per line, Name: value)')+': '+l);m.headers[l.slice(0,i).trim()]=l.slice(i+1).trim()});
 m.ext=xiExtRead().filter(function(x){return x.host});return m}

// ---------------------------------------------------------------- outbounds
var XO_KINDS=[['link','Another server (from its link)'],['warp','Cloudflare WARP (free, made by the panel)'],['wireguard','WireGuard'],['socks','SOCKS5'],['http','HTTP proxy'],['freedom','Direct (freedom)'],['blackhole','Block (blackhole)'],['dns','DNS'],['json','JSON']];
var XO_STRAT=[['','As the settings say'],['AsIs'],['UseIP'],['UseIPv4'],['UseIPv6'],['UseIPv4v6'],['UseIPv6v4'],['ForceIP'],['ForceIPv4'],['ForceIPv6'],['ForceIPv4v6'],['ForceIPv6v4']];
var XO={
 free:[['strategy','s','How names are resolved','',XO_STRAT],['redirect','t','Send everything to one address','','example.com:443']],
 hole:[['reply','c','Answer «forbidden» instead of silence','A web page then says so at once instead of waiting']],
 dns:[['net','s','Ask over','',[['','As it came'],['tcp','TCP'],['udp','UDP']]]],
 wg:[['wg_secret','t','Private key',''],['wg_address','t','Addresses of this side','','172.16.0.2/32, fd00::2/128'],['wg_peer','t','Public key of the other side',''],['wg_endpoint','t','Address of the other side','','host.example.com:51820'],['wg_psk','t','Shared key (optional)',''],['wg_reserved','t','Reserved bytes (WARP)','','1,2,3'],['wg_keepalive','n','Sign of life every (seconds)','','25']],
 mtu:[['wg_mtu','n','MTU','','1280']],
 mux:[['mux','n','Connections that share one (mux)','0 = each its own. Not with Vision.','8'],['xudp','n','The same for UDP','','16'],['xudp443','s','QUIC in shared connections','',[['','Default'],['reject','Refuse (the app uses TCP)'],['allow','Take along'],['skip','Its own way']]]],
 frag:[['frag','t','First packets in pieces','tlshello, or packet numbers like 1-3. Empty = off.','tlshello'],['frag_len','t','Length of a piece (bytes)','','100-200'],['frag_wait','t','Wait between pieces (ms)','','10-20'],['noise','a','Noise before UDP (one per line)','kind, what, milliseconds after it','rand 10-20 10-16']],
 way:[['from','t','Leaves from this address of the server','','1.2.3.4']],
 json:[['json','j','Anything else of the outbound (JSON, by Xray\'s names)','','{"streamSettings":{"sockopt":{"mark":255}}}']]};
function xrTags(){return ['direct','block'].concat(XR.outs.map(function(o){return o.tag}))}
// everything a rule may send to: the outbounds and the balancers
function xrWays(){return xrTags().concat(XR.bals.map(function(b){return b.tag}))}
// the page's own copy of what the tabs change; saved by their buttons
function xrTake(d){var c=function(x){return JSON.parse(JSON.stringify(x))};XR.rules=c(d.rule_list||[]);XR.outs=c(d.outs||[]);XR.bals=c(d.balancers||[]);XR.dns=c(d.dns_more||{});XR.dns.servers=XR.dns.servers||[]}
function xrOutTab(d,el){xrTake(d);
 el.innerHTML='<div class="card"><div class="nh"><div><h3>'+ic('tunnel',16)+' '+t('Outbounds')+'</h3><p class="sub u-m0">'+t('Where traffic leaves the server: directly, or on to another server (chain)')+'</p></div><button class="b2" onclick="xrOutEdit(-1)">'+ic('plus',14)+' '+t('Add outbound')+'</button></div><div class="u-mt3" id="xr_outs"></div>'+
  '<label class="f">'+t('Default outbound (what no rule catches)')+'</label><select id="xs_def"></select></div>'+
  '<div class="card"><div class="nh"><div><h3>'+ic('traffic',16)+' '+t('Balancers')+'</h3><p class="sub u-m0">'+t('Several outbounds share the load, or the best of them is taken. A rule sends to a balancer as to an outbound.')+'</p></div><button class="b2" onclick="xrBalEdit(-1)">'+ic('plus',14)+' '+t('Add balancer')+'</button></div><div class="u-mt3" id="xr_bals"></div>'+
  xf('xb',XB_PROBE(d),d)+'</div>'+
  '<details class="secc"><summary>'+ic('term',16)+' '+t('Advanced: raw JSON')+'<span class="chev">'+ic('chev',14)+'</span></summary><div class="bd2"><label class="f">'+t('Advanced: extra outbounds (JSON array, the first one becomes the default)')+'</label><textarea id="xs_o" rows="5" class="ltr" placeholder="[]">'+esc(d.outbounds)+'</textarea></div></details>'+
  '<div class="sbar"><span class="muted">'+t('Changes reach the servers within a few seconds of saving')+'</span><button class="btn" id="xs_ogo">'+t('Save outbounds')+'</button></div>';
 xrOutsDraw();
 $('#xs_ogo').onclick=function(){xrPut(this,Object.assign({outs:xrOutsOut(),balancers:XR.bals,dns_more:XR.dns,default_out:$('#xs_def').value,outbounds:$('#xs_o').value,rule_list:XR.rules},xfRead('xb',XB_PROBE(d))))}}
function xrOutsOut(){return XR.outs.map(function(o){var c=Object.assign({},o);delete c.error;return c})}
// one save for every tab: the button rests meanwhile (Xray tries the settings out first), and the page is read again
function xrPut(btn,b){btn.disabled=true;return api('PUT','/api/xray',b).then(function(r){toast(t(r&&r.checked===false?'Saved. Xray could not check it yet.':'Saved'));XR.d=null;return xrLoad()}).catch(fail).then(function(){btn.disabled=false})}
function xrOutDesc(o){var m=o.more||{},x='';if(o.kind=='socks'||o.kind=='http')x=o.kind.toUpperCase()+' '+o.address+':'+o.port;
 else if(o.kind=='link')x=(o.link||'').split('://')[0].toUpperCase()+' · '+((o.link||'').split('@')[1]||'').split('?')[0].split('#')[0];
 else if(o.kind=='wireguard')x='WireGuard · '+(m.wg_endpoint||'');else if(o.kind=='warp')x='Cloudflare WARP';else if(o.kind=='dns')x='DNS '+(o.address||'');else if(o.kind=='json')x='JSON';else x=t(o.kind=='blackhole'?'Block':'Direct');
 return x+(m.via?' · '+t('through')+' '+m.via:'')+(m.mux>0?' · mux '+m.mux:'')+(m.frag?' · '+t('in pieces'):'')}
function xrOutsDraw(){var d=XR.d,def=$('#xs_def');
 if($('#xr_outs'))$('#xr_outs').innerHTML='<div class="rl"><span class="dot g"></span><div class="nm"><b><bdi>direct</bdi></b><small>'+t('Straight to the internet from this server')+'</small></div><span class="chipx">'+t('built in')+'</span></div>'+
  '<div class="rl"><span class="dot r"></span><div class="nm"><b><bdi>block</bdi></b><small>'+t('Dropped')+'</small></div><span class="chipx">'+t('built in')+'</span></div>'+
  XR.outs.map(function(o,i){return '<div class="rl"><span class="dot '+(o.error?'r':'g')+'"></span><div class="nm"><b><bdi>'+esc(o.tag)+'</bdi></b><small><bdi>'+esc(xrOutDesc(o))+'</bdi></small>'+(o.error?'<small style="color:var(--bad)">'+esc(t(o.error))+'</small>':'')+'</div>'+
   '<button class="ib" aria-label="'+esc(t('Edit'))+'" onclick="xrOutEdit('+i+')">'+ic('edit',15)+'</button><button class="ib bd" aria-label="'+esc(t('Delete'))+'" onclick="xrOutDel('+i+')">'+ic('trash',15)+'</button></div>'}).join('');
 if($('#xr_bals'))$('#xr_bals').innerHTML=XR.bals.length?XR.bals.map(function(b,i){return '<div class="rl"><span class="dot g"></span><div class="nm"><b><bdi>'+esc(b.tag)+'</bdi></b><small>'+esc(t((XB_HOW.filter(function(x){return x[0]==(b.how||'random')})[0]||XB_HOW[0])[1]))+' · <bdi>'+esc(b.members.join(', '))+'</bdi></small></div>'+
   '<button class="ib" aria-label="'+esc(t('Edit'))+'" onclick="xrBalEdit('+i+')">'+ic('edit',15)+'</button><button class="ib bd" aria-label="'+esc(t('Delete'))+'" onclick="xrBalDel('+i+')">'+ic('trash',15)+'</button></div>'}).join(''):'<p class="muted">'+t('No balancer yet')+'</p>';
 if(def){var cur=def.options.length?def.value:d.default_out||'';def.innerHTML='<option value="">direct</option>'+xrWays().filter(function(x){return x!='direct'}).map(function(x){return '<option'+(cur==x?' selected':'')+'>'+esc(x)+'</option>'}).join('')}}
// what still points at an outbound or a balancer
function xrUsed(tag){if(XR.rules.some(function(r){return r.outbound==tag}))return 'A rule still sends traffic there';if(XR.bals.some(function(b){return b.tag!=tag&&(b.members.indexOf(tag)>=0||b.fallback==tag)}))return 'A balancer still uses it';
 if(XR.outs.some(function(o){return (o.more||{}).via==tag}))return 'Another outbound goes through it';if(XR.dns.servers.some(function(s){return s.out==tag}))return 'A DNS server is asked through it';return ''}
function xrRenamed(old,tag){var f=function(x,k){if(x[k]==old)x[k]=tag};XR.rules.forEach(function(r){f(r,'outbound')});XR.dns.servers.forEach(function(s){f(s,'out')});XR.outs.forEach(function(o){if(o.more)f(o.more,'via')});
 XR.bals.forEach(function(b){f(b,'fallback');b.members=b.members.map(function(m){return m==old?tag:m})})}
function xrTagOk(tag,old){if(!/^[A-Za-z0-9_-]{1,64}$/.test(tag))return 'the name is English letters, digits, - and _';
 if(['direct','block','api','proxy','fragment','dns-out'].indexOf(tag.toLowerCase())>=0||/^in-/.test(tag)||xrWays().some(function(x){return x.toLowerCase()==tag.toLowerCase()&&x!=old}))return 'This tag is already used';return ''}
function xrOutDel(i){var why=xrUsed(XR.outs[i].tag);if(why)return toast(t(why),1);XR.outs.splice(i,1);xrOutsDraw()}
function xrOutEdit(i){var o=i>=0?Object.assign({},XR.outs[i]):{tag:'',kind:'link',address:'',port:0,user:'',pass:'',link:'',json:''},m=o.more||{};
 var via=[['','Straight out']].concat(XR.outs.filter(function(x){return x.tag!=o.tag}).map(function(x){return [x.tag]}));
 modal(mhead(t(i>=0?'Edit outbound':'Add outbound'))+
  '<div class="g2"><div><label class="f" for="xo_tag">'+t('Tag (name)')+'</label><input id="xo_tag" class="ltr" placeholder="germany" value="'+esc(o.tag)+'"></div><div><label class="f" for="xo_k">'+t('Type')+'</label><select id="xo_k">'+XO_KINDS.map(function(k){return '<option value="'+k[0]+'"'+(o.kind==k[0]?' selected':'')+'>'+esc(t(k[1]))+'</option>'}).join('')+'</select></div></div>'+
  '<div data-ok="link"><label class="f" for="xo_l">'+t('Link of the other server (vless, vmess, trojan or ss)')+'</label><textarea id="xo_l" rows="3" class="ltr" placeholder="vless://…">'+esc(o.link)+'</textarea></div>'+
  '<div data-ok="socks http dns" class="g2"><div><label class="f" for="xo_a">'+t('Address')+'</label><input id="xo_a" class="ltr" value="'+esc(o.address)+'"></div><div><label class="f" for="xo_p">'+t('Port')+'</label><input id="xo_p" inputmode="numeric" class="ltr" value="'+(o.port||'')+'"></div></div>'+
  '<div data-ok="socks http" class="g2"><div><label class="f" for="xo_u">'+t('Username (optional)')+'</label><input id="xo_u" class="ltr" value="'+esc(o.user)+'"></div><div><label class="f" for="xo_pw">'+t('Password')+'</label><input id="xo_pw" class="ltr" value="'+esc(o.pass)+'"></div></div>'+
  '<div data-ok="json"><label class="f" for="xo_j">'+t('The whole outbound (JSON object)')+'</label><textarea id="xo_j" rows="6" class="ltr" placeholder=\'{"protocol":"freedom"}\'>'+esc(o.json)+'</textarea></div>'+
  '<p class="hint" data-ok="warp">'+t('The panel makes a free account at Cloudflare for each server by itself. Useful for sites that do not like the address of the server.')+'</p>'+
  '<p class="hint" data-ok="dns">'+t('Answers the DNS questions sent to it with Xray\'s own DNS. The address is optional.')+'</p>'+
  '<div data-ok="wireguard">'+xf('xo',XO.wg,m)+'</div><div data-ok="freedom">'+xf('xo',XO.free,m)+'</div><div data-ok="blackhole">'+xf('xo',XO.hole,m)+'</div><div data-ok="dns">'+xf('xo',XO.dns,m)+'</div>'+
  '<div data-ok="link socks http freedom wireguard warp dns json">'+xfMore('More options',
   '<div data-ok="wireguard warp">'+xf('xo',XO.mtu,m)+'</div><div data-ok="link socks http">'+xf('xo',XO.mux,m)+'</div><div data-ok="link socks http freedom wireguard warp">'+xf('xo',XO.frag,m)+'</div>'+
   xf('xo',[['via','s','Goes out through','',via]].concat(XO.way),m)+'<p class="u-mt3"><b>'+t('Connection (socket)')+'</b></p>'+xfPart('xos',XI.sock,m.sock,'{"mark":255}')+xf('xoo',XO.json,m))+'</div>'+
  '<p id="xo_say" class="hint" role="status"></p><div class="row u-mt3 u-g2"><button class="b2 u-f1" id="xo_t">'+t('Try it')+'</button><button class="b2 u-f1" id="xo_s">{ } JSON</button><button class="btn u-f2" id="xo_go">'+t('OK')+'</button></div><pre id="xo_out" class="hide" style="max-height:220px;overflow:auto;margin-top:10px"></pre>','wide');
 var ui=function(){var k=$('#xo_k').value;$$('#mbox [data-ok]').forEach(function(e){e.style.display=e.dataset.ok.split(' ').indexOf(k)>=0?'':'none'})};$('#xo_k').onchange=ui;ui();
 var read=function(){var k=$('#xo_k').value,on=function(l){return l.indexOf(k)>=0},n={warp:m.warp||[]},add=function(p,s){Object.assign(n,xfRead(p,s))};
  if(k=='wireguard')add('xo',XO.wg);if(k=='freedom')add('xo',XO.free);if(k=='blackhole')add('xo',XO.hole);if(k=='dns')add('xo',XO.dns);if(on(['wireguard','warp']))add('xo',XO.mtu);if(on(['link','socks','http']))add('xo',XO.mux);if(on(['link','socks','http','freedom','wireguard','warp']))add('xo',XO.frag);
  if(k!='blackhole'){add('xo',[['via','s'],['from','t']]);n.sock=xfPartRead('xos',XI.sock);add('xoo',XO.json)}
  return {tag:$('#xo_tag').value.trim(),kind:k,address:$('#xo_a').value.trim(),port:+unN($('#xo_p').value)||0,user:$('#xo_u').value,pass:$('#xo_pw').value,link:$('#xo_l').value.trim(),json:$('#xo_j').value,more:n}};
 // asks the panel: builds it (and, with `really`, opens a page through it)
 var ask=function(btn,really){var b;try{b=read()}catch(e){return Promise.reject(e)}var x=Object.assign({},b,{tag:b.tag||'test'});if(really){x['try']=true;x.outs=xrOutsOut()}btn.disabled=true;
  return api('POST','/api/xray/outs/check',x).then(function(v){btn.disabled=false;return [b,v]},function(e){btn.disabled=false;throw e})};
 var say=function(c,s){var e=$('#xo_say');e.className='hint '+c;e.textContent=s};
 $('#xo_t').onclick=function(){say('',t('Opening a page through it…'));ask(this,true).then(function(r){var v=r[1];say(v.ok?'c-g':'c-r',v.ok?t('It works')+': '+v.ms+' ms':t('It does not work')+': '+v.error)}).catch(function(e){say('','');fail(e)})};
 $('#xo_s').onclick=function(){ask(this).then(function(r){var p=$('#xo_out');p.classList.remove('hide');p.textContent=JSON.stringify(r[1],null,2)}).catch(fail)};
 $('#xo_go').onclick=function(){var why=xrTagOk($('#xo_tag').value.trim(),o.tag);if(why)return toast(t(why),1);
  ask(this).then(function(r){var b=r[0],old=o.tag;if(i>=0)XR.outs[i]=b;else XR.outs.push(b);if(old&&old!=b.tag)xrRenamed(old,b.tag);closeModal();xrOutsDraw();toast(t('Press Save outbounds to apply'))}).catch(fail)}}

// ---------------------------------------------------------------- balancers
var XB_HOW=[['random','By chance'],['roundRobin','One after the other'],['leastPing','The quickest one'],['leastLoad','The steadiest one']];
function XB_PROBE(d){return [['probe_url','t','Page they are measured with','Only for «the quickest» and «the steadiest»',d.probe_default],['probe_every','n','Measured every (seconds)','','60']]}
function xrBalDel(i){var why=xrUsed(XR.bals[i].tag);if(why)return toast(t(why),1);XR.bals.splice(i,1);xrOutsDraw()}
function xrBalEdit(i){var b=i>=0?XR.bals[i]:{tag:'',members:[],how:'leastPing',fallback:''},outs=['direct'].concat(XR.outs.map(function(o){return o.tag}));
 modal(mhead(t(i>=0?'Edit balancer':'Add balancer'))+'<div class="g2"><div><label class="f" for="xb_tag">'+t('Tag (name)')+'</label><input id="xb_tag" class="ltr" placeholder="best" value="'+esc(b.tag)+'"></div>'+
  '<div><label class="f" for="xb_how">'+t('Which one is taken')+'</label><select id="xb_how">'+XB_HOW.map(function(x){return '<option value="'+x[0]+'"'+((b.how||'random')==x[0]?' selected':'')+'>'+t(x[1])+'</option>'}).join('')+'</select></div></div>'+
  '<label class="f">'+t('Outbounds in it')+'</label><div class="ckrow">'+outs.map(function(x){return '<label class="chk"><input type="checkbox" class="xb_m" value="'+esc(x)+'"'+(b.members.indexOf(x)>=0?' checked':'')+'><span class="ltr">'+esc(x)+'</span></label>'}).join('')+'</div>'+
  '<label class="f" for="xb_fb">'+t('While none of them answers')+'</label><select id="xb_fb"><option value="">'+t('Default')+'</option>'+xrTags().map(function(x){return '<option'+(b.fallback==x?' selected':'')+'>'+esc(x)+'</option>'}).join('')+'</select>'+
  '<button class="btn u-wfull u-mt3" id="xb_go">'+t('OK')+'</button>');
 $('#xb_go').onclick=function(){var n={tag:$('#xb_tag').value.trim(),how:$('#xb_how').value,members:$$('.xb_m').filter(function(c){return c.checked}).map(function(c){return c.value}),fallback:$('#xb_fb').value},why=xrTagOk(n.tag,b.tag);
  if(why)return toast(t(why),1);if(!n.members.length)return toast(t('Pick at least one outbound'),1);
  var old=b.tag;if(i>=0)XR.bals[i]=n;else XR.bals.push(n);if(old&&old!=n.tag)xrRenamed(old,n.tag);closeModal();xrOutsDraw();toast(t('Press Save outbounds to apply'))}}

// ---------------------------------------------------------------- DNS
// a server that is only an address is kept in the short list of before (`dns`), so its config stays the same to the byte
var XD_SRV=function(){return [['address','t','Address','1.1.1.1 · https://1.1.1.1/dns-query · localhost','1.1.1.1'],['port','n','Port','','53'],['domains','a','Only for these names (one per line)','','geosite:category-ir'],['expect','a','Only answers in these networks count (one per line)','','geoip:ir'],
  ['strategy','s','Addresses asked for','',[['','As the others'],['UseIP','IPv4 + IPv6'],['UseIPv4','IPv4'],['UseIPv6','IPv6']]],['out','s','Asked through','',[['','As the rules say']].concat(XR.outs.map(function(o){return [o.tag]}).concat([['direct']]))],['skip','c','Only for its own names','Other names are never asked here']]};
var XD_ALL=[['hosts','a','Fixed addresses (one per line: name address)','','panel.example.com 1.2.3.4'],['strategy','s','Addresses asked for','',[['','As «IPv4 only» says'],['UseIP','IPv4 + IPv6'],['UseIPv4','IPv4'],['UseIPv6','IPv6']]],['client_ip','t','Address the DNS servers are told','','1.2.3.4'],
 ['no_cache','c','Without memory','Every question is asked again'],['stale','c','An old answer while a new one is on its way',''],['parallel','c','Ask all servers at once',''],['no_fallback','c','A name with a server of its own is asked nowhere else','']];
function xrDnsTab(d,el){xrTake(d);XR.dnsl=XR.dns.servers.length?XR.dns.servers:(d.dns||'').split(/\s*,\s*/).filter(Boolean).map(function(a){return {address:a}});
 el.innerHTML='<div class="card"><div class="nh"><div><h3>'+ic('dns',16)+' '+t('DNS servers')+'</h3><p class="sub u-m0">'+t('Asked from top to bottom. None = the server\'s own.')+'</p></div><button class="b2" onclick="xrDnsEdit(-1)">'+ic('plus',14)+' '+t('Add DNS server')+'</button></div><div class="u-mt3" id="xd_l"></div>'+
  '<div class="chipset"><span class="muted">'+t('Quick setup')+':</span>'+[['1.1.1.1','Cloudflare'],['8.8.8.8','Google'],['9.9.9.9','Quad9'],['94.140.14.14','AdGuard'],['https://1.1.1.1/dns-query','DoH Cloudflare'],['https://8.8.8.8/dns-query','DoH Google']].map(function(x){return '<button type="button" data-dq="'+x[0]+'">+ '+x[1]+'</button>'}).join('')+'</div></div>'+
  '<div class="card"><h3>'+ic('settings',16)+' '+t('Rules of DNS')+'</h3>'+xf('xd',[['ipv4','c','IPv4 only','For servers whose IPv6 does not work well']],d)+xf('xd',XD_ALL,XR.dns)+'</div>'+
  '<div class="sbar"><span class="muted">'+t('Changes reach the servers within a few seconds of saving')+'</span><button class="btn" id="xd_go">'+t('Save')+'</button></div>';
 xrDnsDraw();$$('#xr [data-dq]').forEach(function(b){b.onclick=function(){if(!XR.dnsl.some(function(s){return s.address==b.dataset.dq}))XR.dnsl.push({address:b.dataset.dq});xrDnsDraw()}});
 $('#xd_go').onclick=function(){var a,plain=XR.dnsl.every(xrDnsPlain);try{a=xfRead('xd',XD_ALL.concat([['ipv4','c']]))}catch(e){return fail(e)}var v4=a.ipv4;delete a.ipv4;
  xrPut(this,{ipv4:v4,dns:plain?XR.dnsl.map(function(s){return s.address}).join(', '):'',dns_more:Object.assign({},a,{servers:plain?[]:XR.dnsl})})}}
function xrDnsPlain(s){return !s.port&&!s.domains&&!s.expect&&!s.skip&&!s.strategy&&!s.out}
function xrDnsDraw(){var el=$('#xd_l');if(!el)return;el.innerHTML=XR.dnsl.length?XR.dnsl.map(function(s,i){var x=[];if(s.port)x.push(':'+s.port);if(s.domains)x.push(s.domains.split(/[\n,]/).filter(Boolean).slice(0,3).join(', '));if(s.out)x.push(t('through')+' '+s.out);
  return '<div class="rl"><span class="muted u-b">'+(i+1)+'</span><div class="nm"><b><bdi>'+esc(s.address)+'</bdi></b>'+(x.length?'<small><bdi>'+esc(x.join(' · '))+'</bdi></small>':'')+'</div><button class="ib" '+(i?'':'disabled')+' aria-label="'+esc(t('Up'))+'" onclick="xrDnsUp('+i+')">↑</button>'+
   '<button class="ib" aria-label="'+esc(t('Edit'))+'" onclick="xrDnsEdit('+i+')">'+ic('edit',15)+'</button><button class="ib bd" aria-label="'+esc(t('Delete'))+'" onclick="XR.dnsl.splice('+i+',1);xrDnsDraw()">'+ic('trash',15)+'</button></div>'}).join(''):'<p class="muted">'+t('None: the server\'s own DNS answers')+'</p>'}
function xrDnsUp(i){var x=XR.dnsl[i];XR.dnsl[i]=XR.dnsl[i-1];XR.dnsl[i-1]=x;xrDnsDraw()}
function xrDnsEdit(i){var s=i>=0?XR.dnsl[i]:{};modal(mhead(t(i>=0?'Edit DNS server':'Add DNS server'))+xf('xds',XD_SRV(),s)+'<button class="btn u-wfull u-mt3" id="xds_go">'+t('OK')+'</button>');
 $('#xds_go').onclick=function(){var n=xfRead('xds',XD_SRV());if(!n.address)return toast(t('Address'),1);if(i>=0)XR.dnsl[i]=n;else XR.dnsl.push(n);closeModal();xrDnsDraw()}}
