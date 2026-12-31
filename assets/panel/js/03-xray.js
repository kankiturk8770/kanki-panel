// ==================================================================== Xray
// The Xray page: its state, Xray on each server, the second configs through a tunnel, the inbounds, the outbounds, the
// routing, DNS and the settings. Every user with Xray ticked is a client of every inbound (or of the inbounds that list
// them). The tabs whose changes wait for «Save changes» keep a copy of their own (XR.rules, XR.outs, XR.bals, XR.dnsl).
var XR={d:null,q:'',srv:'',tab:'status'};
var XTABS=[['status','Status'],['servers','Servers'],['tunnel','Tunnel'],['inbounds','Inbounds'],['outbounds','Outbounds'],['routing','Routing'],['dns','DNS'],['settings','Settings']];
var XR_LIVE=['status','servers','inbounds'];
function p_xray(){KAcc.open.xr='';var k=xrTabOf(S.sub);if(k!=S.sub){location.replace('#xray/'+k);return}XR.tab=k;
 corePage('xray','xr','xray','Xray',t('Every user with Xray gets the link of every inbound.'),XTABS);
 xrLoad();srvLoad(true).then(function(){if(S.page=='xray'&&XR.d&&(XR.tab=='servers'||XR.tab=='tunnel'))xrDraw(XR.d,1)});autoRefresh(function(){if(XR_LIVE.indexOf(XR.tab)>=0)xrLoad(true)})}
// the tabs of 3.20 and before: overview was the servers, online clients are on the status tab now
function xrTabOf(sub){sub=sub||'status';if(sub=='overview')return 'servers';if(sub=='clients')return 'status';return XTABS.some(function(x){return x[0]==sub})?sub:'status'}
function tab_xray(sub){var k=xrTabOf(sub);if(k!=sub){location.replace('#xray/'+k);return}XR.tab=k;if(XR.d)xrDraw(XR.d);else xrLoad()}
function xrTabs(d){var el=$('#xr_tabs');if(el)el.innerHTML=kuTabs('xray',XTABS,XR.tab,{servers:d.servers.length,inbounds:d.inbounds.length,outbounds:(d.outs||[]).length,routing:(d.rule_list||[]).length})}
function xrLoad(quiet){return api('GET','/api/xray').then(function(d){XR.d=d;if(S.page=='xray'&&!(quiet&&saveDirty()))xrDraw(d,quiet);return d}).catch(fail)}
function xrName(id){return (((XR.d&&XR.d.agents)||[]).filter(function(a){return a.id==id})[0]||{name:id}).name}
function xrSv(id){return ((SV.d&&SV.d.servers)||[]).filter(function(s){return srvTunId(s)==id})[0]||null}
// quiet: a refresh; only the lists are drawn again, never a field someone types in
function xrDraw(d,quiet){var el=$('#xr');if(!el)return;xrTabs(d);
 if(quiet&&XR.tab=='inbounds'&&$('#xr_ib')){$('#xr_ib').innerHTML=xrInbounds(d);return}
 if(quiet&&XR.tab=='servers'&&accBusy('xr'))return;
 ({status:xrStatus,servers:xrSrvTab,tunnel:xrTunTab,inbounds:xrIbTab,outbounds:xrOutTab,routing:xrRouting,dns:xrDnsTab,settings:xrSettings})[XR.tab](d,el)}
// one save for every tab (Xray tries the settings out first), then the page is read again
function xrPut(b){return api('PUT','/api/xray',b).then(function(r){toast(t(r&&r.checked===false?'Saved. Xray could not check it yet.':'Saved'));return xrLoad()})}
var XR_NOTE='Changes reach the servers within a few seconds of saving';

// ---- status: Xray on or off, the numbers and who is online
function xrStats(d){var act=d.inbounds.filter(function(x){return x.enabled&&!x.state}).length,run=d.servers.filter(function(x){return x.status&&x.status.active}).length,used=d.inbounds.reduce(function(a,b){return a+(+b.traffic||0)},0);
 return kuStats([[t('Running servers'),kTech(N(run)+' / '+N(d.servers.length)),run<d.servers.length?'y':''],[t('Working inbounds'),kTech(N(act)+' / '+N(d.inbounds.length))],[t('Users with Xray'),N(d.users)],[t('Total traffic'),kTech(bytes(used))]])}
function xrStatus(d,el){var on=d.online||[];
 el.innerHTML=(d.on?'':'<div class="warnbox">'+t('Xray is off: nothing runs on the servers and no links go to the users.')+'</div>')+xrStats(d)+
  kPanel(t('Xray on every server'),kuSwitch(t('Xray is on'),d.on,'xrOn(this.checked,this)',t('Off: Xray stops on every server and the links leave the subscriptions')))+
  kPanel(t('Online now'),on.length?'<div class="ugrid2">'+on.map(function(u){return kRow('<bdi class="ltr">'+esc(u.name)+'</bdi>',esc(u.server),kBadge(t('Online'),'g'))}).join('')+'</div>':kEmpty('users',t('Nobody is online right now')),{open:1,act:on.length?'<small class="muted">'+N(on.length)+'</small>':''})+
  coreAll('xray')+kFold(t('How it works'),'<p>'+t('Add a server, make inbounds on it, then tick Xray for the users.')+'</p>')}
function xrOn(on,box){(on?Promise.resolve(true):kAsk(t('It stops on every server, the links leave the subscriptions and who is connected with it is cut off.'),t('Turn Xray off?'),t('Turn off'),1)).then(function(ok){if(!ok){box.checked=true;return}
 return api('PUT','/api/xray',{on:on}).then(function(){toast(t('Saved'));return xrLoad()})}).catch(function(e){box.checked=!on;fail(e)})}

// ---- servers and tunnel (the rows are in 16-vpn-services.js, the way through a tunnel in 07-cores.js)
function xrSrvTab(d,el){el.innerHTML=kPanel(t('Servers with Xray'),'<div id="xr_srv">'+xrServers(d)+'</div>',{open:1,act:'<a class="b2 sm" href="#vpn">'+ic('plus',15)+'<span>'+t('Add Xray to a server')+'</span></a>'})}
function xrTunTab(d,el){el.innerHTML=SV.d?coreTunTab('xray',xrSrvList(d).map(function(r){return r.s}).filter(function(s){return s.node||s.agent||s.local})):skel()}

// ---- inbounds
function xrState(ib){if(!ib.enabled)return ['','Off'];if(ib.state=='depleted')return ['y','Traffic used up'];if(ib.state=='expired')return ['y','Expired'];if(ib.state=='nocert')return [ib.cert_err?'r':'y',ib.cert_err?'Certificate error':'Waiting for the certificate'];
 var s=((XR.d&&XR.d.servers)||[]).filter(function(x){return x.server==ib.server})[0];return s&&s.status&&s.status.active?['g','Running']:['y','Waiting for the server…']}
function xrIbTab(d,el){
 el.innerHTML='<div class="ku-tools"><label class="srch">'+ic('search',16)+'<input id="xr_q" type="search" autocomplete="off" placeholder="'+esc(t('Search'))+'" aria-label="'+esc(t('Search'))+'" value="'+esc(XR.q)+'"></label>'+
  '<k-select id="xr_sf" aria-label="'+esc(t('Server'))+'">'+optList([['',t('All servers')]].concat(d.servers.map(function(x){var s=xrSv(x.server);return [x.server,x.name||x.server,{cc:s?s.cc:''}]})),XR.srv)+'</k-select><button type="button" class="btn" onclick="xrInbound()">'+ic('plus',15)+'<span>'+t('New inbound')+'</span></button></div><div id="xr_ib" class="ibl">'+xrInbounds(d)+'</div>';
 $('#xr_q').oninput=function(){XR.q=this.value;$('#xr_ib').innerHTML=xrInbounds(XR.d)};$('#xr_sf').onchange=function(){XR.srv=this.value;$('#xr_ib').innerHTML=xrInbounds(XR.d)}}
// the address users connect to: the inbound's own link address, else its server's public address
function xrPublic(d,ib){var s=d.servers.filter(function(x){return x.server==ib.server})[0]||{};return (ib.cdn_address||ib.link_host||s.effective||s.address||'?')+':'+(ib.link_port||ib.port)}
function xrIbWhat(ib){return [ib.protocol.toUpperCase(),ib.security!='none'?ib.security.toUpperCase():'',ib.network.toUpperCase(),ib.flow?'Vision':''].filter(Boolean).join(' · ')}
function xrInbounds(d){var q=(XR.q||'').toLowerCase(),list=d.inbounds.filter(function(ib){return (!XR.srv||ib.server==XR.srv)&&(!q||[ib.remark,ib.protocol,ib.network,ib.security,String(ib.port),ib.server_name].join(' ').toLowerCase().indexOf(q)>=0)});
 if(!d.inbounds.length)return kPanel(t('Inbounds'),kEmpty('ports',t('No inbound yet.'),t('An inbound is the port and the protocol the users connect with.')),{open:1});
 if(!list.length)return kPanel(t('Inbounds'),kEmpty('search',t('Nothing found')),{open:1});
 return list.map(function(ib){var st=xrState(ib),lim=+ib.total_gb||0,used=+ib.traffic||0,id=jsa(ib.id),own=xiOwn(ib.protocol),name=esc(ib.remark||ib.protocol),
   tags=(ib.enabled&&st[1]!='Running'?kBadge(t(st[1]),st[0]):'')+(ib.cdn_live?kuTag('CDN','g'):ib.cdn?kuTag(t('CDN not ready'),'y'):ib.link_tls||ib.link_host?kuTag('CDN'):'')+((ib.only||[]).length?kuTag(N(ib.only.length)+' '+t('users only'),'y'):'')+(ib.relay?kuTag(t('Open to strangers'),'r'):''),
   fact=function(k,v){return '<div><small>'+t(k)+'</small><b>'+v+'</b></div>'};
  return '<article class="ibc'+(ib.enabled?'':' off')+'"><div class="ibc-h"><span class="dot '+st[0]+'"></span><span class="ibc-n"><b><bdi>'+name+'</bdi></b><small class="tech">'+esc(xrIbWhat(ib))+'</small></span>'+
   '<label class="sw"><input type="checkbox"'+(ib.enabled?' checked':'')+' aria-label="'+esc(t('On')+' · '+(ib.remark||ib.protocol))+'" onchange="xrToggle(\''+id+'\',this)"><span></span></label>'+
   '<button type="button" class="ib" aria-haspopup="menu" aria-label="'+esc(t('More')+' · '+(ib.remark||ib.protocol))+'" onclick="xrIbMenu(\''+id+'\',this)">'+ic('dots',18)+'</button></div>'+
   '<div class="ibc-a">'+kTech(xrPublic(d,ib))+'<small>'+esc(ib.server_name||ib.server)+'</small></div>'+(tags?'<div class="ktags">'+tags+'</div>':'')+
   (ib.refused?'<p class="srv-why y">'+ic('warn',15)+'<span>'+esc(t(ib.refused))+'</span></p>':'')+(ib.relay?'<p class="srv-why r">'+ic('warn',15)+'<span>'+t('Strangers can use it: its REALITY target is on a shared CDN. Choose another target.')+'</span></p>':'')+
   '<div class="ibc-f">'+fact('Traffic',kTech(bytes(used)+(lim>0?' / '+N(lim)+' GB':'')))+(own?'':fact('Clients',N(ib.clients)))+(ib.expire?fact('Stops on',kTech(jdate(ib.expire))+' <small>'+leftTxt(ib.expire)+'</small>'):'')+
   (own?'':'<button type="button" class="b2 sm" onclick="xrClients(\''+id+'\')">'+ic('link',15)+'<span>'+t('Links')+'</span></button>')+'</div></article>'}).join('')}
function xrIb(id){return ((XR.d&&XR.d.inbounds)||[]).filter(function(x){return x.id==id})[0]||null}
function xrIbMenu(id,b){var ib=xrIb(id);if(!ib)return;
 kMenu(b,ib.remark||ib.protocol,[[t('Edit'),function(){xrInbound(id)},'','edit'],[t('Make a copy'),function(){xrClone(id)},'','copy'],['JSON',function(){xrIbJson(id)},'','braces'],[t('Reset traffic'),function(){xrReset(id)},'warn','reset'],[t('Delete inbound'),function(){xrIbDel(id)},'danger','trash']])}
function xrToggle(id,box){var ib=xrIb(id),on=box.checked;if(!ib)return;box.disabled=true;api('POST','/api/xray/inbounds',Object.assign({},ib,{enabled:on})).then(function(){return xrLoad(true)}).catch(function(e){box.checked=!on;box.disabled=false;fail(e)})}
function xrClone(id){api('POST','/api/xray/inbounds/'+encodeURIComponent(id)+'/clone').then(function(){toast(t('A copy was made (off until you check it)'));return xrLoad(true)}).catch(fail)}
function xrReset(id){var ib=xrIb(id)||{};kAsk(t('Its counted traffic starts again from zero.'),t('Reset the traffic of {n}?').replace('{n}',ib.remark||ib.protocol),t('Reset traffic'),0,{warn:1}).then(function(ok){if(ok)return api('POST','/api/xray/inbounds/'+encodeURIComponent(id)+'/reset').then(function(){toast(t('Done'));return xrLoad(true)})}).catch(fail)}
function xrIbDel(id){var ib=xrIb(id)||{};kAsk(t('Its links stop working for every user.'),t('Delete the inbound {n}?').replace('{n}',ib.remark||ib.protocol),t('Delete inbound'),1).then(function(ok){if(ok)return api('DELETE','/api/xray/inbounds/'+encodeURIComponent(id)).then(function(){toast(t('Done'));return xrLoad(true)})}).catch(fail)}
function xrIbJson(id){api('GET','/api/xray/inbounds/'+encodeURIComponent(id)+'/json').then(function(v){xrJsonModal('JSON',v)}).catch(fail)}
function xrJsonModal(title,v){var tx=JSON.stringify(v,null,2);modal(mhead(title)+'<pre class="cmd ltr">'+esc(tx)+'</pre>'+mfoot('xj_cp',ic('copy',16)+' '+t('Copy'),{no:'Close'}),'wide');$('#xj_cp').onclick=function(){copy(tx)}}

// ---- one line of a list that can be changed: what it is and its state on the first line, where it goes and its buttons on the second
// o: {n: a number | dot: a colour, name, sub, end, to, acts: [[icon, label, js, class, off]], off}
function xrRow(o){var l=o.acts||[];return '<div class="rl'+(o.off?' off':'')+'"><div class="rl-1">'+(o.n?'<span class="rl-n">'+N(o.n)+'</span>':'<span class="dot '+(o.dot||'')+'"></span>')+'<span class="rl-t"><b><bdi>'+o.name+'</bdi></b>'+(o.sub?'<span class="rl-s">'+o.sub+'</span>':'')+'</span>'+(o.end||'')+'</div>'+
 (o.to||l.length?'<div class="rl-2">'+(o.to?'<span class="rl-to">'+ic('arrow',15)+kTech(o.to)+'</span>':'')+'<span class="sp"></span>'+l.map(function(a){return '<button type="button" class="ib'+(a[3]?' '+a[3]:'')+'" aria-label="'+esc(t(a[1])+' · '+(o.say||''))+'" title="'+esc(t(a[1]))+'" onclick="'+a[2]+'"'+(a[4]?' disabled':'')+'>'+ic(a[0],16)+'</button>'}).join('')+'</div>':'')+'</div>'}

// ---- routing
var XR_GEO=[['','The ones that come with Xray'],['iran','Iranian lists (Chocolate4U): ads, malware, phishing'],['loyalsoldier','Loyalsoldier: large, for the whole world']];
var XR_DS=[['IPIfNonMatch','resolve when no name rule matched'],['IPOnDemand','always resolve for IP rules']];
function xrRouting(d,el){xrTake(d);var pre=function(id,on,name,sub){return swField(id,t(name),on,t(sub))};
 el.innerHTML=kPanel(t('Ready-made rules'),pre('xs_bp',d.block_private,'Block private addresses','Users cannot reach the server\'s own network (10.x, 192.168.x …)')+pre('xs_bt',d.block_bt,'Block BitTorrent','Torrent traffic gets abuse reports to your servers')+
   pre('xs_ba',d.block_ads,'Block ads','Ad and tracker domains (geosite:category-ads-all)')+pre('xs_bm',d.block_malware,'Block malware and phishing','Known bad sites, phishing and miners. Needs the Iranian lists below.')+
   pre('xs_bi',d.block_ir,'Block Iranian sites','The server refuses .ir names and Iranian addresses. To open them without the VPN, set them to «direct» in the app.')+
   '<div class="setf in">'+selField('xs_geo',t('Lists of sites and countries (geosite, geoip)'),d.geo||'',XR_GEO.map(function(o){return [o[0],t(o[1])]}),{wide:1,hint:t('Other lists are renewed once a week by themselves. Changing them restarts Xray once.')})+'</div>')+
  kPanel(t('Routing rules'),'<div id="xr_rules"></div>',{open:1,sub:t('Checked from top to bottom; the first rule that matches decides'),act:'<button type="button" class="b2 sm" onclick="xrRuleEdit(-1)">'+ic('plus',15)+'<span>'+t('Add rule')+'</span></button>'})+
  kPanel(t('Names and addresses'),'<div class="setf in">'+selField('xs_ds',t('Domain strategy'),d.domain_strategy=='IPOnDemand'?'IPOnDemand':'IPIfNonMatch',XR_DS.map(function(o){return [o[0],o[0],{sub:t(o[1])}]}),{wide:1})+'</div>')+
  kFold(t('Advanced: raw JSON'),'<label class="f" for="xs_r">'+t('Advanced: extra routing rules (JSON array)')+'</label><textarea id="xs_r" rows="5" class="ltr" spellcheck="false" placeholder="[]">'+esc(d.rules)+'</textarea>');
 xrRoutingDraw();
 $('#xs_geo').onchange=function(){if(this.value!='iran')$('#xs_bm').checked=false};$('#xs_bm').onchange=function(){if(this.checked)$('#xs_geo').value='iran'};
 var read=function(){return {block_private:$('#xs_bp').checked,block_bt:$('#xs_bt').checked,block_ads:$('#xs_ba').checked,block_malware:$('#xs_bm').checked,geo:$('#xs_geo').value,block_ir:$('#xs_bi').checked,rule_list:XR.rules,domain_strategy:$('#xs_ds').value,rules:$('#xs_r').value}};
 saveBar({note:XR_NOTE,read:read,save:function(){return xrPut(read())},undo:function(){xrDraw(XR.d)}})}
// what a rule looks for, every condition in sight (a long list ends with how many more there are)
function xrCond(r){var l=[],many=function(v,pre){var a=v.split(/[\n,]/).map(function(x){return x.trim()}).filter(Boolean);a.slice(0,6).forEach(function(x){l.push(kTech((pre||'')+x))});if(a.length>6)l.push('+'+N(a.length-6))};
 if(r.domain)many(r.domain);if(r.ip)many(r.ip);if(r.source)many(r.source,'src ');if(r.port)l.push(t('port')+' '+kTech(r.port));if(r.source_port)l.push(t('Their ports')+' '+kTech(r.source_port));if(r.network)l.push(kTech(r.network.toUpperCase()));if(r.protocol)many(r.protocol);
 if((r.inbound||[]).length)l.push(N(r.inbound.length)+' '+t('inbounds'));if((r.users||[]).length)l.push(N(r.users.length)+' '+t('users'));return l.map(function(x){return kuTag(x)}).join('')||'—'}
function xrRoutingDraw(){var el=$('#xr_rules');if(!el)return;saveCheck();
 el.innerHTML=XR.rules.length?XR.rules.map(function(r,i){var nm=r.name||t('Rule')+' '+N(i+1);return xrRow({n:i+1,off:r.off,name:esc(nm),say:nm,sub:xrCond(r),to:r.outbound||'direct',
   end:'<label class="sw"><input type="checkbox"'+(r.off?'':' checked')+' aria-label="'+esc(nm)+'" onchange="XR.rules['+i+'].off=!this.checked;xrRoutingDraw()"><span></span></label>',
   acts:[['up','Up','xrRuleMove('+i+')','',!i],['edit','Edit','xrRuleEdit('+i+')'],['trash','Delete','xrRuleDel('+i+')','bd']]})}).join(''):kEmpty('ports',t('No rules yet: everything goes to the default outbound.'))}
function xrRuleMove(i){if(i<1)return;var x=XR.rules[i];XR.rules[i]=XR.rules[i-1];XR.rules[i-1]=x;xrRoutingDraw()}
function xrRuleDel(i){XR.rules.splice(i,1);xrRoutingDraw()}
var RULE_PRESETS={domain:['geosite:openai','geosite:google','geosite:youtube','geosite:netflix','geosite:spotify','geosite:telegram','geosite:category-ir','geosite:category-ads-all','domain:ir','regexp:\\.ir$'],ip:['geoip:ir','geoip:private','geoip:us','geoip:de','geoip:cn']};
// a list of things to tick; cls: the class of its boxes. rows: [value, label]; two: names in two columns (the users)
function xrTicks(cls,rows,on,two){return '<div class="ckrow'+(two?' two':'')+'">'+rows.map(function(x){return '<label class="chk"'+(x[2]?' data-un="'+esc(x[2])+'"':'')+'><input type="checkbox" class="'+cls+'" value="'+esc(x[0])+'"'+(on.indexOf(x[0])>=0?' checked':'')+'><bdi>'+esc(x[1])+'</bdi></label>'}).join('')+'</div>'}
function xrTicked(cls){return $$('.'+cls).filter(function(c){return c.checked}).map(function(c){return c.value})}
function xrRuleEdit(i){var d=XR.d,r=i>=0?Object.assign({},XR.rules[i]):{name:'',domain:'',ip:'',port:'',network:'',protocol:'',inbound:[],users:[],outbound:'direct'},
  chips=function(k){return '<div class="chipset">'+RULE_PRESETS[k].map(function(x){return '<button type="button" class="ltr" data-add="'+k+'" data-v="'+esc(x)+'">+ '+esc(x)+'</button>'}).join('')+'</div>'},area=function(id,label,v,ph){return '<label class="f" for="'+id+'">'+t(label)+'</label><textarea id="'+id+'" rows="3" class="ltr" spellcheck="false" placeholder="'+ph+'">'+esc(v)+'</textarea>'};
 modal(mhead(t(i>=0?'Edit rule':'Add rule'),r.name)+'<div class="setf in">'+inField('xu_n',t('Name'),{val:r.name,wide:1,ph:t('like: AI sites through Germany')}).replace('class="ltr"','dir="auto"')+selField('xu_o',t('Send to'),r.outbound||'direct',xrWays(),{wide:1})+'</div>'+
  area('xu_d','Domains (one per line)',r.domain,'geosite:openai&#10;domain:example.com')+chips('domain')+area('xu_i','IP addresses and ranges (one per line)',r.ip,'geoip:ir&#10;1.2.3.0/24')+chips('ip')+
  '<div class="setf in">'+inField('xu_p',t('Ports'),{val:r.port,ph:'443, 1000-2000'})+selField('xu_net',t('Network'),r.network,[['',t('Any')],['tcp','TCP'],['udp','UDP'],['tcp,udp','TCP + UDP']])+'</div>'+
  '<span class="f">'+t('Sniffed protocol')+'</span>'+xrTicks('xu_pr',['http','tls','quic','bittorrent'].map(function(p){return [p,p]}),(r.protocol||'').split(','))+
  (d.inbounds.length?'<span class="f">'+t('Only from these inbounds')+'</span>'+xrTicks('xu_ib',d.inbounds.map(function(ib){return [ib.id,ib.remark||ib.id]}),r.inbound||[]):'')+
  ((d.user_list||[]).length?kFold(t('Only for these users'),xrTicks('xu_u',d.user_list.map(function(u){return [String(u.id),u.name]}),(r.users||[]).map(String),1),{open:(r.users||[]).length}):'')+
  kFold(t('Only from these addresses'),'<div class="setf in">'+inField('xu_s',t('Networks of the users (comma between them)'),{val:r.source,ph:'1.2.3.0/24'})+inField('xu_sp',t('Their ports'),{val:r.source_port,ph:'1000-2000'})+'</div>',{open:r.source||r.source_port})+
  mfoot('xu_go',t(i>=0?'Apply':'Add rule')));
 $$('#mbox [data-add]').forEach(function(b){b.onclick=function(){var ta=$(b.dataset.add=='domain'?'#xu_d':'#xu_i'),v=ta.value.trim();if(v.split(/\n/).indexOf(b.dataset.v)<0)ta.value=(v?v+'\n':'')+b.dataset.v}});
 $('#xu_go').onclick=function(){var v=function(x){return $(x).value.trim()},nr={name:v('#xu_n'),off:!!r.off,domain:v('#xu_d'),ip:v('#xu_i'),port:unN(v('#xu_p')),network:$('#xu_net').value,source:unN(v('#xu_s')),source_port:unN(v('#xu_sp')),protocol:xrTicked('xu_pr').join(','),inbound:xrTicked('xu_ib'),users:xrTicked('xu_u').map(Number),outbound:$('#xu_o').value};
  if(!nr.domain&&!nr.ip&&!nr.source&&!nr.source_port&&!nr.port&&!nr.network&&!nr.protocol&&!nr.inbound.length&&!nr.users.length)return toast(t('Give the rule at least one condition'),1);
  if(i>=0)XR.rules[i]=nr;else XR.rules.push(nr);closeModal();xrRoutingDraw()}}

// ---- settings
var XS_EXTRA=[['extra','j','Other sections of Xray\'s config','dns, fakedns, observatory, burstObservatory, geodata or version: laid over the finished config','{"fakedns":{"ipPool":"198.18.0.0/16","poolSize":65535}}']];
function xrSettings(d,el){var df=d.defaults||{},num=function(id,label,v,ph,hint){return inField(id,t(label),{num:1,val:v||'',ph:String(ph==null?'':ph),hint:hint?t(hint):''})};
 el.innerHTML=kPanel(t('Xray core'),'<div class="setf in">'+inField('xs_v',t('Xray-core version'),{val:d.version,ph:d.pinned,hint:t('Empty = the version tested with this panel')+' ('+kTech(d.pinned)+')'})+selField('xs_ll',t('Log level'),d.log_level||'warning',['none','error','warning','info','debug'])+'</div>'+swField('xs_al',t('Access log'),d.access_log,t('Write every connection to the log (to find a problem; it grows fast)')))+
  kPanel(t('Connections (policy)'),'<div class="setf in">'+num('xs_hs','Handshake',d.handshake,df.handshake)+num('xs_ci','Idle connection',d.conn_idle,df.conn_idle,'Shorter frees the server faster, longer keeps quiet apps connected')+num('xs_uo','After upload ends',d.uplink_only,df.uplink_only)+num('xs_do','After download ends',d.downlink_only,df.downlink_only)+'</div>',{sub:t('In seconds; empty = the value shown in the field')})+
  kFold(t('Advanced: raw JSON'),xf('xs',XS_EXTRA,d));
 var n=function(id){return +unN($('#'+id).value)||0},read=function(){return {version:$('#xs_v').value.trim(),log_level:$('#xs_ll').value,access_log:$('#xs_al').checked,handshake:n('xs_hs'),conn_idle:n('xs_ci'),uplink_only:n('xs_uo'),downlink_only:n('xs_do')}};
 saveBar({note:XR_NOTE,read:function(){return [read(),xfEl('xs','extra').value]},save:function(){return xrPut(Object.assign(xfRead('xs',XS_EXTRA),read()))},undo:function(){xrDraw(XR.d)}})}

// ---- Xray on one server
function xrIsDomain(v){v=(v||'').trim();return /^[a-z0-9-]+(\.[a-z0-9-]+)+$/i.test(v)&&!/^[\d.]+$/.test(v)}
function xrServer(id){return ((XR.d&&XR.d.servers)||[]).filter(function(s){return s.server==id})[0]||null}
// The address and the CDN domain are the server's own (Servers); here only whether Xray takes a certificate for it
function xrSrvEdit(id){var x=xrServer(id);if(!x)return;var ad=x.effective||x.address||'',dom=xrIsDomain(ad);
 modal(mhead(t('Address and SSL'),x.name)+'<div class="us-info"><div><small>'+t('Main address')+'</small><b>'+kTech(ad)+'</b></div><div><small>'+t('CDN address')+'</small><b>'+kTech(x.cdn)+'</b></div></div>'+
  '<p class="hint">'+t('Both are written in the settings of the server.')+' <a href="#nodes" onclick="closeModal()">'+t('Servers')+'</a></p>'+
  swField('xa_ssl',t('SSL for the main address'),x.ssl&&dom,t(dom?'The server takes the certificate and renews it by itself. Port 80 must be open.':'Only for a domain: this server is reached by its IP.')).replace('id="xa_ssl"','id="xa_ssl"'+(dom?'':' disabled'))+mfoot('xe_go',t('Save changes'),{off:!dom}));
 $('#xe_go').onclick=function(){var b=this,ssl=$('#xa_ssl').checked;b.disabled=true;api('POST','/api/xray/servers',{server:id,ssl:ssl}).then(function(){closeModal();toast(t(ssl?'Saved: getting SSL (about a minute)':'Saved'));return xrLoad(true)}).catch(function(e){b.disabled=false;fail(e)})}}
/** SSL of a server's domain, as the server reports it (certbot runs there) */
function xrCertErr(x){var st=x.status||{};return x.domain&&st.cert_errors&&st.cert_errors[x.domain]&&!(st.certs||[]).includes(x.domain)?st.cert_errors[x.domain]:''}
function xrCertBadge(x){if(!x.domain)return '—';return ((x.status||{}).certs||[]).includes(x.domain)?kBadge(t('Active'),'g'):xrCertErr(x)?kBadge(t('error'),'r'):kBadge(t('waiting'),'y')}
function xrSrvDel(id){var x=xrServer(id)||{};kAsk(t('Its inbounds are deleted and their links stop working for every user.'),t('Remove Xray from {s}?').replace('{s}',x.name||xrName(id)),t('Remove'),1).then(function(ok){if(ok)return api('DELETE','/api/xray/servers/'+encodeURIComponent(id)).then(function(){toast(t('Done'));return xrLoad()})}).catch(fail)}
function xrPreview(id){api('GET','/api/xray/config/'+encodeURIComponent(id)).then(function(c){xrJsonModal(t('Config')+' · '+xrName(id),c)}).catch(fail)}
// what is known of Xray there, and what can be done about it: repair, SSL again, the ports another program holds
function xrHealth(id){var d=XR.d,x=xrServer(id);if(!x)return;var st=x.status||{},age=x.status_at?Math.max(0,Date.now()/1000-x.status_at):-1,fresh=age>=0&&age<=60,ib=xrIbsOf(d,id),tk=st.taken||[],
  units=tk.filter(function(p){return p.free}).map(function(p){return p.unit}).filter(function(u,i,a){return a.indexOf(u)==i}),q=encodeURIComponent(id);
 healthWin(x.name||id,[[t('Service'),xrSrvBadge(x)],[t('Last report'),age<0?t('never'):ago(x.status_at)]].concat(st.core?[['Xray',kTech(st.core)]]:[],[[t('Inbounds'),kTech(N(ib.filter(function(i){return i.enabled}).length)+' / '+N(ib.length))],[t('Online now'),N((st.online||[]).length)],['SSL',xrCertBadge(x)]],
   tk.map(function(p){return [t('Port taken')+' '+kTech(p.port+'/'+p.proto),kTech(p.prog+(p.unit?' ('+p.unit+')':''))]})),
  [st.deploy_error,st.error].concat(st.errors||[],fresh?[]:[t('The server is not reporting: check that it is on and that its agent runs, then press Repair')],tk.filter(function(p){return !p.free&&p.why}).map(function(p){return t(p.why)})).filter(Boolean),
  mfoot('hl_fix',t('Repair'),{no:'Close',pre:'<button type="button" class="b2" id="hl_ssl">'+t('Try SSL again')+'</button>'+(units.length&&id!='local'?'<button type="button" class="b2 bd" id="hl_free">'+t('Free the ports')+'</button>':'')}));
 $('#hl_fix').onclick=function(){closeModal();toast(t('Checking…'),'i');api('POST','/api/xray/servers/'+q+'/repair').then(function(r){toast(t(r.waiting?'Repair sent: the server has not reported for a while, it is repaired as soon as it is back':'Repair sent: the server restarts it within a few seconds'))}).catch(fail)};
 $('#hl_ssl').onclick=function(){var b=this;b.disabled=true;api('POST','/api/tunnels/servers/'+q+'/ssl-retry').then(function(){toast(t('Sent: the server tries SSL again within a minute'))}).catch(function(e){b.disabled=false;fail(e)})};
 if($('#hl_free'))$('#hl_free').onclick=function(){var sites=[];tk.forEach(function(p){if(p.free)(p.serves||[]).forEach(function(s){if(sites.indexOf(s)<0)sites.push(s)})});
  kAsk((sites.length?t('These sites go down with it')+': '+sites.join(', ')+'\n\n':'')+t('To bring it back')+': systemctl enable --now '+units.join(' '),t('Stop and turn off {u} on this server?').replace('{u}',units.join(', ')),t('Free the ports'),1).then(function(ok){
   if(ok)return api('POST','/api/tunnels/servers/'+q+'/free-ports',{units:units}).then(function(){closeModal();toast(t('Sent: the server frees the ports on its next report (a few seconds)'))})}).catch(fail)}}
