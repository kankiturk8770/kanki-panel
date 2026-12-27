// ==================================================================== Xray: every option of inbounds, outbounds, balancers and DNS
// One small form from a list of fields: [key, kind, label, hint, extra]. Kinds: t text, n number, c switch, s choice
// (extra = its choices), a lines, j a JSON object (extra = the placeholder of the others). p = what the ids begin with.
function xfEl(p,k){return document.getElementById(p+'_'+k)}
function xf(p,spec,o){o=o||{};return '<div class="setf in">'+spec.map(function(x){
 var id=p+'_'+x[0],v=o[x[0]],hint=x[3]?t(x[3]):'';
 if(x[1]=='c')return swField(id,t(x[2]),v,hint).replace('class="ku-sw"','class="ku-sw wide"');
 if(x[1]=='s')return selField(id,t(x[2]),v,x[4].map(function(c){c=[].concat(c);return [c[0],c.length>1?t(c[1]):c[0]]}),{hint:hint});
 if(x[1]=='a'||x[1]=='j')return '<div class="wide"><label class="f" for="'+id+'">'+t(x[2])+'</label><textarea id="'+id+'" rows="3" class="ltr" spellcheck="false" placeholder="'+esc(x[4]||'')+'">'+esc(x[1]=='j'?(v&&Object.keys(v).length?JSON.stringify(v,null,1):''):v||'')+'</textarea>'+(hint?'<small class="hint">'+hint+'</small>':'')+'</div>';
 return inField(id,t(x[2]),{num:x[1]=='n',val:v===0?'':v,ph:x[4],hint:hint})}).join('')+'</div>'}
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
function xfMore(title,body,key){return kFold(t(title),body,{key:key})}

// ---------------------------------------------------------------- inbounds
var XI={
 tls:[['tls_max','s','Highest TLS version','',[['','Default'],['1.2'],['1.3']]],['ciphers','t','Cipher suites (TLS 1.2)','','TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256'],['curves','t','Key exchange (curves)','','X25519MLKEM768, X25519'],
  ['ech','t','Encrypted Client Hello: the name others see','The real name is hidden. The apps get the key with their link. Empty = off.','www.example.com']],
 reality:[['max_client','t','Newest client version let in','','26.12.22'],['free_mb','n','Strangers: MB of the target at full speed','','1'],['then_kb','n','Strangers: then KB a second','','32'],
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
 if(tab=='lk')return '<div><h4 class="uf-h">'+t('Other addresses of this inbound')+'</h4><p class="hint">'+t('Each one gives every user one more link: a relay, a second name, a clean IP.')+'</p><div id="xm_ext"></div><button type="button" class="b2" id="xm_exta">'+ic('plus',15)+'<span>'+t('Add address')+'</span></button></div>';
 return xf('xm',XI.reset,m)}
// what the form shows for this protocol, transport and security
function xiShow(pr,nw,sc){var on={tunnel:pr=='tunnel',mixed:pr=='mixed',xhttp:nw=='xhttp',kcp:nw=='kcp',headers:['ws','httpupgrade','xhttp'].indexOf(nw)>=0,sock:nw!='kcp',raw:true,tls:sc=='tls',reality:sc=='reality',sniff:true};
 $$('#mbox [data-xm]').forEach(function(e){e.hidden=!on[e.dataset.xm]});
 ['sec','lk'].forEach(function(k){var b=$('#xi_tabs [data-ft="'+k+'"]');if(b)b.hidden=xiOwn(pr)})}
var XIEXT=[];
function xiExtDraw(){var el=$('#xm_ext');if(!el)return;el.innerHTML=XIEXT.map(function(x,i){return '<div class="box">'+xf('xe'+i,XI_EXT,x)+'<button type="button" class="b2 sm bd" data-xd="'+i+'">'+ic('trash',15)+'<span>'+t('Delete')+'</span></button></div>'}).join('');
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
 mux:[['mux','n','Connections that share one (mux)','0 = each its own. Only for VLESS and VMess, not with Vision.','8'],['xudp','n','The same for UDP','','16'],['xudp443','s','QUIC in shared connections','',[['','Default'],['reject','Refuse (the app uses TCP)'],['allow','Take along'],['skip','Its own way']]]],
 frag:[['frag','t','First packets in pieces','tlshello, or packet numbers like 1-3. Empty = off.','tlshello'],['frag_len','t','Length of a piece (bytes)','','100-200'],['frag_wait','t','Wait between pieces (ms)','','10-20'],['noise','a','Noise before UDP (one per line)','kind, what, milliseconds after it','rand 10-20 10-16']],
 way:[['from','t','Leaves from this address of the server','','1.2.3.4']],
 json:[['json','j','Anything else of the outbound (JSON, by Xray\'s names)','','{"streamSettings":{"sockopt":{"mark":255}}}']]};
function xrTags(){return ['direct','block'].concat(XR.outs.map(function(o){return o.tag}))}
// everything a rule may send to: the outbounds and the balancers
function xrWays(){return xrTags().concat(XR.bals.map(function(b){return b.tag}))}
// the page's own copy of what the tabs change; saved by their buttons
function xrTake(d){var c=function(x){return JSON.parse(JSON.stringify(x))};XR.rules=c(d.rule_list||[]);XR.outs=c(d.outs||[]);XR.bals=c(d.balancers||[]);XR.dns=c(d.dns_more||{});XR.dns.servers=XR.dns.servers||[]}
function xrOutTab(d,el){xrTake(d);var add=function(js,label){return '<button type="button" class="b2 sm" onclick="'+js+'(-1)">'+ic('plus',15)+'<span>'+t(label)+'</span></button>'};
 el.innerHTML=kPanel(t('Outbounds'),'<div id="xr_outs"></div>',{open:1,sub:t('Where traffic leaves the server: directly, or on to another server (chain)'),act:add('xrOutEdit','Add outbound')})+
  kPanel(t('What no rule catches'),'<div class="setf in">'+selField('xs_def',t('Default outbound (what no rule catches)'),'',[],{wide:1})+'</div>')+
  kPanel(t('Balancers'),'<div id="xr_bals"></div><div id="xr_probe" class="pnl-b" hidden>'+xf('xb',XB_PROBE(d),d)+'</div>',{open:1,sub:t('Several outbounds share the load, or the best of them is taken. A rule sends to a balancer as to an outbound.'),act:add('xrBalEdit','Add balancer')})+
  kFold(t('Advanced: raw JSON'),'<label class="f" for="xs_o">'+t('Advanced: extra outbounds (JSON array, the first one becomes the default)')+'</label><textarea id="xs_o" rows="5" class="ltr" spellcheck="false" placeholder="[]">'+esc(d.outbounds)+'</textarea>');
 xrOutsDraw();
 var read=function(){return Object.assign({outs:xrOutsOut(),balancers:XR.bals,dns_more:XR.dns,default_out:$('#xs_def').value,outbounds:$('#xs_o').value,rule_list:XR.rules},xfRead('xb',XB_PROBE(d)))};
 saveBar({note:XR_NOTE,read:read,save:function(){return xrPut(read())},undo:function(){xrDraw(XR.d)}})}
function xrOutsOut(){return XR.outs.map(function(o){var c=Object.assign({},o);delete c.error;return c})}
function xrOutDesc(o){var m=o.more||{},x='';if(o.kind=='socks'||o.kind=='http')x=o.kind.toUpperCase()+' '+o.address+':'+o.port;
 else if(o.kind=='link')x=(o.link||'').split('://')[0].toUpperCase()+' · '+((o.link||'').split('@')[1]||'').split('?')[0].split('#')[0];
 else if(o.kind=='wireguard')x='WireGuard · '+(m.wg_endpoint||'');else if(o.kind=='warp')x='Cloudflare WARP';else if(o.kind=='dns')x='DNS '+(o.address||'');else if(o.kind=='json')x='JSON';else x=t(o.kind=='blackhole'?'Block':'Direct');
 return x+(m.via?' · '+t('through')+' '+m.via:'')+(m.mux>0?' · mux '+m.mux:'')+(m.frag?' · '+t('in pieces'):'')}
function xrOutsDraw(){var d=XR.d,def=$('#xs_def'),own=kuTag(t('built in'));if(!$('#xr_outs'))return;
 $('#xr_outs').innerHTML=xrRow({dot:'g',name:'direct',sub:t('Straight to the internet from this server'),end:own})+xrRow({dot:'r',name:'block',sub:t('Dropped'),end:own})+
  XR.outs.map(function(o,i){return xrRow({dot:o.error?'r':'g',name:esc(o.tag),say:o.tag,sub:kTech(xrOutDesc(o))+(o.error?'<span class="c-r">'+esc(t(o.error))+'</span>':''),acts:[['edit','Edit','xrOutEdit('+i+')'],['trash','Delete','xrOutDel('+i+')','bd']]})}).join('');
 $('#xr_bals').innerHTML=XR.bals.length?XR.bals.map(function(b,i){return xrRow({dot:'g',name:esc(b.tag),say:b.tag,sub:esc(t((XB_HOW.filter(function(x){return x[0]==(b.how||'random')})[0]||XB_HOW[0])[1]))+' · '+kTech(b.members.join(', ')),acts:[['edit','Edit','xrBalEdit('+i+')'],['trash','Delete','xrBalDel('+i+')','bd']]})}).join(''):kEmpty('traffic',t('No balancer yet'));
 // the page they are measured with counts only for a balancer that measures
 $('#xr_probe').hidden=!XR.bals.some(function(b){return b.how=='leastPing'||b.how=='leastLoad'});
 var cur=def.options.length?def.value:d.default_out||'';def.innerHTML=optList([['','direct']].concat(xrWays().filter(function(x){return x!='direct'})),cur);saveCheck()}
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
 modal(mhead(t(i>=0?'Edit outbound':'Add outbound'),o.tag)+
  '<div class="setf in">'+inField('xo_tag',t('Tag (name)'),{val:o.tag,ph:'germany'})+selField('xo_k',t('Type'),o.kind,XO_KINDS.map(function(k){return [k[0],t(k[1])]}))+'</div>'+
  '<div data-ok="link"><label class="f" for="xo_l">'+t('Link of the other server (vless, vmess, trojan or ss)')+'</label><textarea id="xo_l" rows="3" class="ltr" spellcheck="false" placeholder="vless://…">'+esc(o.link)+'</textarea></div>'+
  '<div data-ok="socks http dns" class="setf in">'+inField('xo_a',t('Address'),{val:o.address})+inField('xo_p',t('Port'),{num:1,val:o.port||''})+'</div>'+
  '<div data-ok="socks http" class="setf in">'+inField('xo_u',t('Username (optional)'),{val:o.user})+pwField('xo_pw',t('Password'))+'</div>'+
  '<div data-ok="json"><label class="f" for="xo_j">'+t('The whole outbound (JSON object)')+'</label><textarea id="xo_j" rows="6" class="ltr" spellcheck="false" placeholder=\'{"protocol":"freedom"}\'>'+esc(o.json)+'</textarea></div>'+
  '<p class="hint" data-ok="warp">'+t('The panel makes a free account at Cloudflare for each server by itself. Useful for sites that do not like the address of the server.')+'</p>'+
  '<p class="hint" data-ok="dns">'+t('Answers the DNS questions sent to it with Xray\'s own DNS. The address is optional.')+'</p>'+
  '<div data-ok="wireguard">'+xf('xo',XO.wg,m)+'</div><div data-ok="freedom">'+xf('xo',XO.free,m)+'</div><div data-ok="blackhole">'+xf('xo',XO.hole,m)+'</div><div data-ok="dns">'+xf('xo',XO.dns,m)+'</div>'+
  '<div data-ok="link socks http freedom wireguard warp dns json">'+xfMore('More options',
   '<div data-ok="wireguard warp">'+xf('xo',XO.mtu,m)+'</div><div data-ok="link">'+xf('xo',XO.mux,m)+'</div><div data-ok="link socks http freedom wireguard warp">'+xf('xo',XO.frag,m)+'</div>'+
   xf('xo',[['via','s','Goes out through','',via]].concat(XO.way),m)+'<h4 class="uf-h">'+t('Connection (socket)')+'</h4>'+xfPart('xos',XI.sock,m.sock,'{"mark":255}')+xf('xoo',XO.json,m))+'</div>'+
  '<div class="kbtns"><button type="button" class="b2" id="xo_t">'+ic('play',15)+'<span>'+t('Try it')+'</span></button><button type="button" class="b2" id="xo_s">'+ic('braces',15)+'<span>JSON</span></button></div><p id="xo_say" class="hint" role="status"></p><pre id="xo_out" class="cmd ltr" hidden></pre>'+
  mfoot('xo_go',t(i>=0?'Apply':'Add outbound')),'wide');$('#xo_pw').value=o.pass||'';
 var ui=function(){var k=$('#xo_k').value;$$('#mbox [data-ok]').forEach(function(e){e.hidden=e.dataset.ok.split(' ').indexOf(k)<0})};$('#xo_k').onchange=ui;ui();
 var read=function(){var k=$('#xo_k').value,on=function(l){return l.indexOf(k)>=0},n={warp:m.warp||[]},add=function(p,s){Object.assign(n,xfRead(p,s))};
  if(k=='wireguard')add('xo',XO.wg);if(k=='freedom')add('xo',XO.free);if(k=='blackhole')add('xo',XO.hole);if(k=='dns')add('xo',XO.dns);if(on(['wireguard','warp']))add('xo',XO.mtu);if(k=='link')add('xo',XO.mux);if(on(['link','socks','http','freedom','wireguard','warp']))add('xo',XO.frag);
  if(k!='blackhole'){add('xo',[['via','s'],['from','t']]);n.sock=xfPartRead('xos',XI.sock);add('xoo',XO.json)}
  return {tag:$('#xo_tag').value.trim(),kind:k,address:$('#xo_a').value.trim(),port:+unN($('#xo_p').value)||0,user:$('#xo_u').value,pass:$('#xo_pw').value,link:$('#xo_l').value.trim(),json:$('#xo_j').value,more:n}};
 // asks the panel: builds it (and, with `really`, opens a page through it)
 var ask=function(btn,really){var b;try{b=read()}catch(e){return Promise.reject(e)}var x=Object.assign({},b,{tag:b.tag||'test'});if(really){x['try']=true;x.outs=xrOutsOut()}btn.disabled=true;
  return api('POST','/api/xray/outs/check',x).then(function(v){btn.disabled=false;return [b,v]},function(e){btn.disabled=false;throw e})};
 var say=function(c,s){var e=$('#xo_say');e.className='hint '+c;e.textContent=s};
 $('#xo_t').onclick=function(){say('',t('Opening a page through it…'));ask(this,true).then(function(r){var v=r[1];say(v.ok?'c-g':'c-r',v.ok?t('It works')+': '+v.ms+' ms':t('It does not work')+': '+v.error)}).catch(function(e){say('','');fail(e)})};
 $('#xo_s').onclick=function(){ask(this).then(function(r){var p=$('#xo_out');p.hidden=false;p.textContent=JSON.stringify(r[1],null,2)}).catch(fail)};
 $('#xo_go').onclick=function(){var why=xrTagOk($('#xo_tag').value.trim(),o.tag);if(why)return toast(t(why),1);
  ask(this).then(function(r){var b=r[0],old=o.tag;if(i>=0)XR.outs[i]=b;else XR.outs.push(b);if(old&&old!=b.tag)xrRenamed(old,b.tag);closeModal();xrOutsDraw()}).catch(fail)}}

// ---------------------------------------------------------------- balancers
var XB_HOW=[['random','By chance'],['roundRobin','One after the other'],['leastPing','The quickest one'],['leastLoad','The steadiest one']];
function XB_PROBE(d){return [['probe_url','t','Page they are measured with','',d.probe_default],['probe_every','n','Measured every (seconds)','','60']]}
function xrBalDel(i){var why=xrUsed(XR.bals[i].tag);if(why)return toast(t(why),1);XR.bals.splice(i,1);xrOutsDraw()}
function xrBalEdit(i){var b=i>=0?XR.bals[i]:{tag:'',members:[],how:'leastPing',fallback:''},outs=['direct'].concat(XR.outs.map(function(o){return o.tag}));
 modal(mhead(t(i>=0?'Edit balancer':'Add balancer'),b.tag)+'<div class="setf in">'+inField('xb_tag',t('Tag (name)'),{val:b.tag,ph:'best'})+selField('xb_how',t('Which one is taken'),b.how||'random',XB_HOW.map(function(x){return [x[0],t(x[1])]}))+
  '<div class="wide"><span class="f">'+t('Outbounds in it')+'</span>'+xrTicks('xb_m',outs.map(function(x){return [x,x]}),b.members)+'</div>'+selField('xb_fb',t('While none of them answers'),b.fallback,[['',t('Default')]].concat(xrTags()),{wide:1})+'</div>'+mfoot('xb_go',t(i>=0?'Apply':'Add balancer')));
 $('#xb_go').onclick=function(){var n={tag:$('#xb_tag').value.trim(),how:$('#xb_how').value,members:xrTicked('xb_m'),fallback:$('#xb_fb').value},why=xrTagOk(n.tag,b.tag);
  if(why)return toast(t(why),1);if(!n.members.length)return toast(t('Pick at least one outbound'),1);
  var old=b.tag;if(i>=0)XR.bals[i]=n;else XR.bals.push(n);if(old&&old!=n.tag)xrRenamed(old,n.tag);closeModal();xrOutsDraw()}}

// ---------------------------------------------------------------- DNS
// a server that is only an address is kept in the short list of before (`dns`), so its config stays the same to the byte
var XD_SRV=function(){return [['address','t','Address','1.1.1.1 · https://1.1.1.1/dns-query · localhost','1.1.1.1'],['port','n','Port','','53'],['domains','a','Only for these names (one per line)','','geosite:category-ir'],['expect','a','Only answers in these networks count (one per line)','','geoip:ir'],
  ['strategy','s','Addresses asked for','',[['','As the others'],['UseIP','IPv4 + IPv6'],['UseIPv4','IPv4'],['UseIPv6','IPv6']]],['out','s','Asked through','',[['','As the rules say']].concat(XR.outs.map(function(o){return [o.tag]}).concat([['direct']]))],['skip','c','Only for its own names','Other names are never asked here']]};
var XD_ALL=[['hosts','a','Fixed addresses (one per line: name address)','','panel.example.com 1.2.3.4'],['strategy','s','Addresses asked for','',[['','Automatic'],['UseIP','IPv4 + IPv6'],['UseIPv4','IPv4'],['UseIPv6','IPv6']]],['client_ip','t','Address the DNS servers are told','','1.2.3.4'],
 ['no_cache','c','Turn off the DNS cache','Every question is asked again'],['stale','c','Use the cached answer until it is renewed',''],['parallel','c','Ask all the DNS servers at the same time',''],['no_fallback','c','Do not send the names with a server of their own to the other DNS servers','']];
function xrDnsTab(d,el){xrTake(d);XR.dnsl=XR.dns.servers.length?XR.dns.servers:(d.dns||'').split(/\s*,\s*/).filter(Boolean).map(function(a){return {address:a}});
 el.innerHTML=kPanel(t('DNS servers'),'<div id="xd_l"></div><div class="pnl-b"><div class="chipset"><span class="muted">'+t('Quick setup')+':</span>'+[['1.1.1.1','Cloudflare'],['8.8.8.8','Google'],['9.9.9.9','Quad9'],['94.140.14.14','AdGuard'],['https://1.1.1.1/dns-query','DoH Cloudflare'],['https://8.8.8.8/dns-query','DoH Google']].map(function(x){return '<button type="button" class="ltr" data-dq="'+x[0]+'">+ '+x[1]+'</button>'}).join('')+'</div></div>',
   {open:1,sub:t('Asked from top to bottom. None = the server\'s own.'),act:'<button type="button" class="b2 sm" onclick="xrDnsEdit(-1)">'+ic('plus',15)+'<span>'+t('Add DNS server')+'</span></button>'})+
  kPanel(t('Rules of DNS'),xf('xd',[['ipv4','c','IPv4 only','For servers whose IPv6 does not work well']],d)+xf('xd',XD_ALL,XR.dns));
 xrDnsDraw();$$('#xr [data-dq]').forEach(function(b){b.onclick=function(){if(!XR.dnsl.some(function(s){return s.address==b.dataset.dq}))XR.dnsl.push({address:b.dataset.dq});xrDnsDraw()}});
 var read=function(){var a=xfRead('xd',XD_ALL.concat([['ipv4','c']])),v4=a.ipv4,plain=XR.dnsl.every(xrDnsPlain);delete a.ipv4;
  return {ipv4:v4,dns:plain?XR.dnsl.map(function(s){return s.address}).join(', '):'',dns_more:Object.assign({},a,{servers:plain?[]:XR.dnsl})}};
 saveBar({note:XR_NOTE,read:read,save:function(){return xrPut(read())},undo:function(){xrDraw(XR.d)}})}
function xrDnsPlain(s){return !s.port&&!s.domains&&!s.expect&&!s.skip&&!s.strategy&&!s.out}
function xrDnsDraw(){var el=$('#xd_l');if(!el)return;saveCheck();
 el.innerHTML=XR.dnsl.length?XR.dnsl.map(function(s,i){var x=[];if(s.port)x.push(':'+s.port);if(s.domains)x.push(s.domains.split(/[\n,]/).filter(Boolean).slice(0,3).join(', '));
  return xrRow({n:i+1,name:esc(s.address),say:s.address,sub:x.length?kTech(x.join(' · ')):'',to:s.out,acts:[['up','Up','xrDnsUp('+i+')','',!i],['edit','Edit','xrDnsEdit('+i+')'],['trash','Delete','xrDnsDel('+i+')','bd']]})}).join(''):kEmpty('dns',t('None: the server\'s own DNS answers'))}
function xrDnsDel(i){XR.dnsl.splice(i,1);xrDnsDraw()}
function xrDnsUp(i){var x=XR.dnsl[i];XR.dnsl[i]=XR.dnsl[i-1];XR.dnsl[i-1]=x;xrDnsDraw()}
function xrDnsEdit(i){var s=i>=0?XR.dnsl[i]:{};modal(mhead(t(i>=0?'Edit DNS server':'Add DNS server'),s.address)+xf('xds',XD_SRV(),s)+mfoot('xds_go',t(i>=0?'Apply':'Add DNS server')));
 $('#xds_go').onclick=function(){var n=xfRead('xds',XD_SRV());if(!n.address)return toast(t('Address'),1);if(i>=0)XR.dnsl[i]=n;else XR.dnsl.push(n);closeModal();xrDnsDraw()}}
