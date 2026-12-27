// ==================================================================== servers: the window of one server, and adding one
// Three tabs that share one head and one foot: its settings, its cores with the VPN, and what can be done on it. What is
// typed or chosen waits for «Save changes»; the switches of the cores work at once and are kept apart from it.
var SROLE={hybrid:'Every core',gaming:'Only WireGuard and AmneziaWG',antifilter:'Only Xray and Hysteria2',panel:'Only the panel: no config is made on it',iran:'Only tunnels: no config is made on it'};
function srvOpen(key,quiet){var s=srvFind(key);if(!s)return;var b=quiet&&$('#modal .mbody'),top=b?b.scrollTop:0,todo=srvTodo(s),ip=srvIp(s),ver=srvVer(s);
 modal('<div class="mh"><div class="mh-t"><b>'+flagOf(s.cc)+' <bdi>'+esc(s.name)+'</bdi></b><small>'+(ip?kTech(ip):'')+(ver?' '+kTech('v'+ver):'')+'</small></div>'+kBadge(todo.length?todo[0][1]:t('Healthy'),todo.length?todo[0][0]:'g')+xBtn()+'</div>'+
  '<k-tabs class="ftabs mtabs" id="srv_tabs" role="tablist">'+[['base','Settings'],['net','Cores and VPN'],['ctl','Control']].map(function(z){return '<button type="button" role="tab" data-t="'+z[0]+'">'+t(z[1])+'</button>'}).join('')+'</k-tabs>'+
  '<div id="srvm" data-key="'+esc(s.key)+'">'+srvState(s)+['base','net','ctl'].map(function(k){return '<div data-p="'+k+'" role="tabpanel" hidden>'+({base:srvBase,net:srvNet,ctl:srvCtl})[k](s)+'</div>'}).join('')+'</div>'+mfoot('srv_save',t('Save changes')),'wide');
 $('#srv_tabs').onclick=function(e){var x=e.target.closest('[data-t]');if(x)srvTab(x.dataset.t)};srvTab(SV.tab);if(quiet)$('#modal .mbody').scrollTop=top;
 $('#srv_save').onclick=function(){srvSave(key,this)};srvWire(s)}
function srvTab(k){SV.tab=k;$$('#srv_tabs [data-t]').forEach(function(x){var on=x.dataset.t==k;x.classList.toggle('on',on);x.setAttribute('aria-selected',on)});$$('#srvm [data-p]').forEach(function(x){x.hidden=x.dataset.p!=k});$('#modal .mbody').scrollTop=0}
// how its parts are doing, in one line that is there from the first moment
function srvVpnState(s){var n=s.node;return isIr(s)||!n?['',t('VPN')+': '+t('not on this server')]:!n.enabled?['',t('VPN')+': '+t('Off')]:!s.local&&!n.online?['r',t('VPN')+': '+t('Not connected')]:['g',t('VPN')+': '+t('On')+' · '+N(n.users||0)+' '+t('users')]}
function srvState(s){var a=s.agent,v=srvVpnState(s),su=s.setup||{},k=jsa(s.key),box=function(txt,btn,tail){return '<div class="warnbox row"><span class="sp">'+txt+'</span>'+btn+(tail?'<pre class="cmd ltr">'+esc(tail)+'</pre>':'')+'</div>'},go=function(js,label){return '<button type="button" class="b2 sm" onclick="'+js+'">'+t(label)+'</button>'};
 return '<div class="srv-st">'+(s.local?kBadge(t('Panel server'),'a'):kBadge(t('Agent')+': '+t(!a?'not installed':a.online?'Connected':'Not connected'),!a?'y':a.online?'g':'r'))+kBadge(v[1],v[0])+(a&&!a.online&&a.last_seen&&!s.local?'<small class="muted">'+t('Last contact')+' '+ago(a.last_seen)+'</small>':'')+'</div>'+
  (a&&s.pending&&!a.last_seen?box(t('Waiting for this server: run its command'),go("srvCmd('"+k+"')",'Show command')):su.state=='running'?'<div class="warnbox row"><span class="spin"></span><span>'+t('Installing…')+'</span></div>':
   su.state=='failed'?box('<b>'+t('The install failed')+'</b>',go("srvComplete('"+k+"')",'Try again'),su.tail):s.node&&!a&&!s.local?box(t('The server agent is not installed here: no tunnel and no Xray'),go("srvComplete('"+k+"')",'Install')):'')+
  srvTodo(s).filter(function(x){return srvUp(s)&&x[2]!=t('The install failed')}).map(function(x){return '<p class="srv-why '+x[0]+'">'+ic('warn',15)+'<span>'+esc(x[2])+'</span></p>'}).join('')}

// ---- settings: its name, where it is and where it is reached
function srvHost(a){try{return new URL(a).hostname.replace(/^\[|\]$/g,'')}catch(e){return ''}}
function srvBase(s){var a=s.agent,n=s.node,adv=n&&!s.local;
 return '<div class="setf in">'+inField('sx_nm',t('Name'),{val:s.name}).replace('class="ltr"','dir="auto" maxlength="40"')+
  '<div><label class="f" for="sx_loc">'+t('Location')+'</label><k-select id="sx_loc"><option value="abroad"'+(isIr(s)?'':' selected')+'>'+t('Abroad')+'</option><option value="iran"'+(isIr(s)?' selected':'')+'>'+t('Iran')+'</option></k-select></div>'+
  (a?inField('sx_ad',t('Main address (domain or IP)'),{val:s.main,ph:a.ip,wide:1,hint:t('Users, tunnels and the other servers reach it here. Tunnels that use the old address follow the new one.')})+
   inField('sx_cdn',t('CDN address (optional)'),{val:s.cdn,ph:'cdn.example.com',wide:1,hint:t('A second domain behind Cloudflare (orange cloud, SSL Full); used only where you choose it.')}):'')+
  (n?inField('sx_no',t('Note'),{val:n.note,wide:1}).replace('class="ltr"','dir="auto"'):'')+'</div>'+
  (s.domain&&!s.local?swField('sx_ssl',t('Get SSL by itself (Let\'s Encrypt)'),s.ssl!==false,t('Used by its install command (Show command).')):'')+
  (adv?kPanel(t('Domain of the VPN part'),'<div class="setf in">'+inField('sx_dom',t('Domain'),{val:srvHost(n.address),ph:'node1.example.com'})+'<div class="kbot"><button type="button" class="b2" id="sx_dgo">'+ic('lock',15)+'<span>'+t('Get SSL and change the domain')+'</span></button></div></div>',{sub:t('Works at once. First point the domain here (A record, no proxy). If anything fails, nothing changes.')})+
   kFold(t('Advanced'),'<div class="setf in">'+inField('sx_api',t('API address'),{val:n.address,wide:1})+inField('sx_tok',t('Node token'),{ph:t('empty = keep it'),wide:1})+'</div>'+swField('sx_ins',t('Self-signed certificate (no domain on the server)'),n.insecure)):'')}

// ---- cores and VPN
function srvNet(s){var n=s.node,sw=s.switches||{},role=sw.role||'hybrid',tn=s.tunnel||{},ir=isIr(s),on=!!(n&&n.enabled),none=role=='panel'||role=='iran',
  roles=n?(s.local?['hybrid','panel','gaming','antifilter']:['hybrid','gaming','antifilter','iran']):[];
 if(ir&&!n)return kEmpty('tunnel',t('This server only carries tunnels'),t('No core is installed on a server inside Iran.'));
 return (n?kPanel(t('VPN for users'),swField('sx_vpn',t('Users get configs of this server'),on,t(none?'With this role no config is made for users here.':on?'Off: its users are taken off it; it keeps its settings and its tunnels.':'It is off: the choices below count once it is on.'))+
    '<fieldset class="'+(on?'':'dim')+'"'+(on?'':' disabled')+'>'+(none?'':'<span class="f">'+t('Subscription tiers served here')+'</span><div class="srv-tiers" role="group">'+TIER_KEYS.map(function(k){return '<label class="uf-srv"><input type="checkbox" class="sx_ti" value="'+k+'"'+(nodeTiers(n).indexOf(k)>=0?' checked':'')+'>'+crown(k,16)+'<b>'+tierName(k)+'</b></label>'}).join('')+'</div>')+
     swField('sx_acc',t('Users on «Auto» get this server too'),n.accept_all,t('Off: only users who have it in their own list.'))+'</fieldset>'):'')+
  kPanel(t('Cores on this server'),(roles.length?'<label class="f" for="sx_role">'+t('Role of the server')+'</label><k-select id="sx_role">'+roles.map(function(r){return '<option value="'+r+'"'+(r==role?' selected':'')+' data-sub="'+esc(t(SROLE[r]))+'">'+t(r)+'</option>'}).join('')+'</k-select>':'')+
   '<div class="core-sw" role="group">'+CORE4.map(function(c){var x=(sw.cores||{})[c[0]]||{},st=cxState(s,c[0]);
    return '<label class="uf-core'+(x.on?' on':'')+(x.can||x.on?'':' out')+'" style="--pc:'+PCOL[c[0]]+'"><span class="nm"><b class="ltr">'+c[1]+'</b><small class="'+(st.c?'c-'+st.c:'')+'">'+(x.can||x.on?cxShort(st):esc(t(x.why||'Not available')))+'</small></span>'+
     '<span class="sw"><input type="checkbox" data-csw="'+c[0]+'"'+(x.on?' checked':'')+(x.can||x.on?'':' disabled')+' aria-label="'+esc(c[1])+'"><span></span></span></label>'}).join('')+'</div>',{sub:t('A core switch works at once: on installs and starts the core, off stops the service and keeps its settings.')})+
  (s.tunnel&&!ir&&(n||(s.jobs&&s.jobs.xray))?srvTun(s,tn):'')}
// the second configs of its users: each port a tunnel carries gets the Iran server of that tunnel, found by itself
function srvTun(s,tn){var rows=(tn.ports||[]).map(function(p){var end=(p.tcp?'TCP':'UDP')+' '+p.port;return kRow(kTech(p.proto),p.carried===false?t('No tunnel carries this port'):kTech(p.host+':'+p.via)+' <i class="tn-ar">'+ic('arrow',12)+'</i> '+kTech(end),kBadge(t(p.carried===false?'No tunnel':'Through a tunnel'),p.carried===false?'':'g'))}).join('');
 return kPanel(t('Configs through the tunnel'),'<div class="setf in">'+inField('sx_tn',t('Name of these configs in the app (optional)'),{val:tn.name,ph:s.name+' ('+t('tunnel')+')',wide:1}).replace('class="ltr"','dir="auto" maxlength="40"')+'</div>'+(tn.main_via=='tunnel'?'<div class="warnbox">'+t('The main configs go through Iran too. For direct ones set this server\'s own address.')+'</div>':'')+rows,
  {sub:t('A core whose port a tunnel carries gets a second config through Iran by itself.')})}

// ---- control: harmless first, then what restarts a service, then what can cut people off or lose something
function srvCtl(s){var k=jsa(s.key),n=s.node,a=s.agent&&!s.local?s.agent:null,ni=n?jsa(n.id):'',x=statsOf(s),os=(x&&x.os)||null,jb=os?(os.jobs||{}).os||{}:{},
  bt=function(js,icon,label,c,txt){return '<button type="button" class="b2 '+(c||'')+'" onclick="'+js+'">'+ic(icon,16)+'<span>'+(txt||t(label))+'</span></button>'},grp=function(title,sub,l,after){return l.length||after?kPanel(t(title),'<div class="kbtns">'+l.join('')+'</div>'+(after||''),{sub:sub}):''},
  check=[],svcs=[],hard=[];
 if(n)check.push(bt("nHealth('"+ni+"')",'health','Health check'),bt("nAct('"+ni+"','sync')",'refresh','Sync'));
 if(a)check.push(bt("agHealth('"+jsa(a.id)+"')",'health','Check the agent'));if(!s.local)check.push(bt("srvCmd('"+k+"')",'term','Show the install command'));
 if(n&&n.enabled)svcs.push(bt("nAsk('"+ni+"','repair')",'reset','Restart the VPN services','wn'));
 if(a)svcs.push(bt("srvUpdate('"+k+"')",'up','',a.can_update?'on':'',t(a.can_update?'Update the agent':'Install the agent again')));
 if(n&&!s.local)svcs.push(bt("nAsk('"+ni+"','update')",'up','Update the VPN part'));
 if(os)hard.push(bt("srvUpkeep('"+k+"','os')",'up','Update the system','wn'),bt("srvUpkeep('"+k+"','reboot')",'reset','Restart the server','bd'));
 if(n&&n.enabled)hard.push(bt("nAssign('"+ni+"',1)",'plus','Add to all users','wn'));if(n&&!s.local)hard.push(bt("nAssign('"+ni+"',0)",'minus','Remove from all users','bd'));
 hard.push(s.local?bt("closeModal();S.toMove=1;location.hash='#backup'",'move','Move the panel to a new server or IP','wn'):a?bt("srvReplace('"+k+"')",'move','Replace the machine','wn'):'');
 if(!s.local){if(n&&s.agent)hard.push(bt("srvDropVpn('"+k+"')",'trash','Remove the VPN from this server','bd'));hard.push(bt("srvDel('"+k+"')",'trash','Delete the server','bd'))}
 return grp('Check and sync',t('These change nothing for the users.'),check)+grp('Services',t('A restart cuts the connected users off for a few seconds.'),svcs,s.local?'<div id="svcs">'+skel()+'</div>':'')+
  grp('Sensitive actions',os?t('Operating system')+': '+(jb.state=='running'?t('Updating…'):jb.state=='failed'?t('The last update failed'):os.reboot?t('a restart is needed to apply the updates'):os.updates?N(os.updates)+' '+t('updates')+(os.security?' · '+N(os.security)+' '+t('for security'):''):t('up to date')):'',hard.filter(Boolean))}
// the services of the panel's own machine; the panel, its web server and the agent are only restarted, never stopped
var SVN={wireguard:'WireGuard',amneziawg:'AmneziaWG',hysteria2:'Hysteria2',web:'Web (Caddy)',panel:'Kanki Panel',node:'Node agent'};
function svcLoad(){return api('GET','/api/system').then(function(s){var el=$('#svcs'),core=['web','panel','node'];if(!el)return;
  el.innerHTML=(s.services||[]).filter(function(x){return x.active||core.indexOf(x.key)>=0}).map(function(x){var b=function(act,label,c){return '<button type="button" class="b2 sm '+c+'" data-svc="'+esc(x.key)+'" data-act="'+act+'">'+t(label)+'</button>'};
   return kRow('<bdi class="ltr">'+esc(SVN[x.key]||x.key)+'</bdi>','',kBadge(t(x.active?'Running':'Stopped'),x.active?'g':'r')+(core.indexOf(x.key)>=0?'':b('stop','Stop','bd'))+b('restart','Restart','wn'))}).join('')})
 .catch(function(e){var el=$('#svcs');if(el)el.innerHTML='<p class="ferr">'+esc(t(e.message||'Could not load'))+'</p>'})}
function svcDo(k,act){var nm=SVN[k]||k;kAsk(t(act=='stop'?'Its users are cut off until it is started again.':k=='panel'?'The panel does not answer for a few seconds; the users stay connected.':'It is away for a few seconds.'),t(act=='stop'?'Stop {n}?':'Restart {n}?').replace('{n}',nm),t(act=='stop'?'Stop':'Restart'),act=='stop',{warn:1}).then(function(ok){if(!ok)return;toast(t('Checking…'),'i');
 return api('POST','/api/services/'+encodeURIComponent(k)+'/'+act).then(function(r){toast(t(r.ok===false?'Failed':'Done'),r.ok===false);if($('#svcs'))return svcLoad()})}).catch(fail)}
function srvWire(s){if($('#svcs')){svcLoad();$('#svcs').onclick=function(e){var b=e.target.closest('[data-svc]');if(b)svcDo(b.dataset.svc,b.dataset.act)}}
 $$('#srvm [data-csw]').forEach(function(x){x.oninput=function(e){e.stopPropagation()};x.onchange=function(){coreSwitch(s.key,x.dataset.csw,x.checked,x)}});
 var dg=$('#sx_dgo');if(dg)dg.onclick=function(){srvDomain(s.key,dg)}}

// ---- saving: only what was changed is sent, one after the other (several of them write the address of the server)
function srvSave(key,btn){var s=srvFind(key);if(!s)return;var n=s.node,jobs=[],id=encodeURIComponent(key),v=function(x){var e=$(x);return e?(e.type=='checkbox'?e.checked:e.value.trim()):undefined},put=function(m,u,b){jobs.push(function(){return api(m,u,b)})},
  b={name:v('#sx_nm'),loc:v('#sx_loc')},diff=b.name!=s.name||b.loc!=(isIr(s)?'iran':'abroad');
 if(!b.name)return toast(t('Write a name'),1);
 if(v('#sx_ad')!==undefined&&v('#sx_ad')!=(s.main||'')){b.addr=v('#sx_ad');diff=true}if(v('#sx_cdn')!==undefined){b.cdn=v('#sx_cdn');diff=diff||b.cdn!=(s.cdn||'')}
 if(v('#sx_ssl')!==undefined){b.ssl=v('#sx_ssl');diff=diff||b.ssl!=(s.ssl!==false)}if(v('#sx_tn')!==undefined){b.tunnel={name:v('#sx_tn')};diff=diff||b.tunnel.name!=((s.tunnel||{}).name||'')}
 if(diff)put('PUT','/api/servers/'+id,b);
 if(n){var nb={note:v('#sx_no'),accept_all:v('#sx_acc')},nd=nb.note!=(n.note||'')||nb.accept_all!=!!n.accept_all;
  if(v('#sx_api')!==undefined){if(v('#sx_api'))nb.address=v('#sx_api');if(v('#sx_tok'))nb.token=v('#sx_tok');nb.insecure=v('#sx_ins');nd=nd||(nb.address&&nb.address!=n.address)||!!nb.token||nb.insecure!=!!n.insecure}
  if(nd)put('PUT','/api/nodes/'+encodeURIComponent(n.id),nb);
  var ti=$$('.sx_ti').filter(function(x){return x.checked}).map(function(x){return x.value});if($('.sx_ti')&&ti.join()!=nodeTiers(n).join()){if(!ti.length)return toast(t('Choose at least one subscription tier'),1);put('POST','/api/servers/'+id+'/tiers',{tiers:ti})}
  if(v('#sx_role')!==undefined&&v('#sx_role')!=((s.switches||{}).role||'hybrid'))put('POST','/api/servers/'+id+'/role',{role:v('#sx_role')});
  if(v('#sx_vpn')!=!!n.enabled)put('POST','/api/servers/'+id+'/vpn',{on:v('#sx_vpn')})}
 if(!jobs.length)return toast(t('Nothing was changed'),'i');
 (n&&n.enabled&&!v('#sx_vpn')?kAsk(t('Its users are taken off this server; it keeps carrying tunnels.'),t('Switch the VPN off on this server?'),t('Switch off'),1):Promise.resolve(true)).then(function(ok){if(!ok)return;btn.disabled=true;
  return jobs.reduce(function(p,f){return p.then(f)},Promise.resolve()).then(function(){toast(t('Saved'));closeModal();return srvLoad(true)}).catch(function(e){btn.disabled=false;fail(e);return srvLoad(true)})})}
// a new domain for the VPN part: the server takes SSL for it first (it may take a few minutes), then the panel moves
function srvDomain(key,btn){var d=$('#sx_dom').value.trim().toLowerCase();if(!d)return toast(t('Enter the new domain'),1);
 kAsk(t('Users get the new address in their configs at their next update.'),t('Move this server to')+' '+d+'?',t('Change domain'),0,{warn:1}).then(function(ok){if(!ok)return;btn.disabled=true;toast(t('The server is getting SSL for the new domain; this can take a few minutes…'),'i');
  return api('POST','/api/servers/'+encodeURIComponent(key)+'/domain',{domain:d}).then(function(){toast(t('Domain changed'));closeModal();return srvLoad(true)}).catch(function(e){btn.disabled=false;fail(e)})})}

// ---- actions
function nAct(id,a){toast(t('Checking…'),'i');return api('POST','/api/nodes/'+encodeURIComponent(id)+'/'+a).then(function(r){toast(r.ok===false?t((r.result&&r.result.error)||'Failed'):t('Done'),r.ok===false);return loadNodes()}).catch(fail)}
function nodeName(id){var s=((SV.d&&SV.d.servers)||[]).filter(function(x){return x.node&&x.node.id==id})[0];return s?s.name:''}
function nAsk(id,a){kAsk(t('The connected users are cut off for a few seconds and come back by themselves.'),t(a=='update'?'Update the VPN part of {n}?':'Restart the VPN services of {n}?').replace('{n}',nodeName(id)),t(a=='update'?'Update':'Restart'),0,{warn:1}).then(function(ok){if(ok)return nAct(id,a)})}
function nAssign(id,add){kAsk(t(add?'Every user gets the configs of this server.':'Every user loses the configs of this server, and who is connected to it is cut off.'),t(add?'Add {n} to all users?':'Remove {n} from all users?').replace('{n}',nodeName(id)),t(add?'Add to all users':'Remove from all users'),!add,{warn:1}).then(function(ok){if(!ok)return;toast(t('Checking…'),'i');
 return api('POST','/api/nodes/'+encodeURIComponent(id)+'/'+(add?'assign-all':'unassign-all')).then(function(){toast(t('Done'));return loadNodes()})}).catch(fail)}
// what a check found: rows of [name, value], then what is wrong
// foot: buttons of its own in the place of «Close»
function healthWin(name,rows,bad,foot){modal(mhead(t('Health'),name)+'<div class="krows">'+rows.map(function(r){return kRow(r[0],'',r[1])}).join('')+'</div>'+(bad.length?'<div class="warnbox">'+bad.map(function(x){return '<p>'+esc(x)+'</p>'}).join('')+'</div>':'<p class="okline">'+ic('check',16)+t('Everything looks fine')+'</p>')+(foot||mfoot('','',{no:'Close'})))}
function nHealth(id){toast(t('Checking…'),'i');api('POST','/api/nodes/'+encodeURIComponent(id)+'/health').then(function(r){var down=(r.services||[]).filter(function(s){return !s.active});
 healthWin(nodeName(id),[[t('Connection'),kBadge(t(r.ok?'Connected':'Not connected'),r.ok?'g':'r')],[t('Response time'),kTech(N(r.ms)+' ms')]].concat(r.version?[[t('Version'),kTech('v'+r.version)]]:[],r.load?[[t('Load'),kTech(r.load)]]:[],(r.services||[]).map(function(s){return ['<bdi class="ltr">'+esc(SVN[s.key]||s.key)+'</bdi>',kBadge(t(s.active?'Running':'Stopped'),s.active?'g':'r')]})),
  (r.ok?[]:[t('Not reachable: check the server, its agent and the firewall')]).concat(down.map(function(s){return t('Service stopped')+': '+(SVN[s.key]||s.key)+' ('+s.state+')'})))}).catch(fail)}
// the agent of a server: what it said last, and its tunnels
function agHealth(id){toast(t('Checking…'),'i');api('GET','/api/tunnels/servers/'+encodeURIComponent(id)+'/health').then(function(r){var s=((SV.d&&SV.d.servers)||[]).filter(function(x){return x.agent&&x.agent.id==id})[0]||{},st=r.stats||{};
 healthWin(s.name||id,[[t('Agent'),kBadge(t(r.online?'Connected':'Not connected'),r.online?'g':'r')]].concat(r.seen?[[t('Last report'),ago(Date.now()/1000-r.age)],[t('Version'),kTech('v'+(r.version||'?'))]]:[],st.cpu!=null?[['CPU',kTech(N(Math.round(st.cpu))+'%')],['RAM',kTech(N(Math.round(pc(st.mem_used,st.mem_total)))+'%')]]:[],
  (r.tunnels||[]).map(function(x){return ['<bdi>'+esc(x.name)+'</bdi> · '+kTech(tunShort(x)),kBadge(t(!x.enabled?'Off':x.up?'Connected':'Not connected')+(x.enabled&&x.up&&x.ping?' · '+N(x.ping)+' ms':''),!x.enabled?'':x.up?'g':'r')]})),r.issues||[])}).catch(fail)}
// one server takes the panel's program (an Iran server too; it never needs GitHub)
function srvUpdate(k){api('POST','/api/servers/'+encodeURIComponent(k)+'/update').then(function(r){toast(t('The server takes the new version in a minute')+' (v'+r.version+')')}).catch(fail)}
// the operating system of a server: its updates, or a restart
function srvUpkeep(key,what){var s=srvFind(key)||{},os=what=='os';kAsk(t(os?'It runs in the background; the services may restart for a moment.':'Its users and tunnels are cut off for about a minute.'),t(os?'Update the operating system of {s}?':'Restart {s}?').replace('{s}',s.name||''),t(os?'Update the system':'Restart the server'),!os,{warn:1}).then(function(ok){if(!ok)return;
 return api('POST','/api/servers/'+encodeURIComponent(key)+'/upkeep',{what:what}).then(function(){toast(t('Sent: the server does it within a few seconds'))})}).catch(fail)}
function srvDropVpn(key){kAsk(t('WireGuard, AmneziaWG and Hysteria2 are removed from it and its users lose their configs there. Its tunnels and Xray stay.'),t('Remove the VPN from this server?'),t('Remove'),1).then(function(ok){if(!ok)return;
 return api('POST','/api/servers/'+encodeURIComponent(key)+'/drop-vpn').then(function(r){if(r.removal)kdFollowRemoval(r.removal);closeModal();return srvLoad(true)})}).catch(fail)}
// the whole server, and every tunnel that starts or ends on it (the other side stops them and closes their ports)
function srvDel(key){var s=srvFind(key)||{},sid=s.agent?s.agent.id:'',tl=((TN.d&&TN.d.tunnels)||[]).filter(function(x){return sid&&(x.entry==sid||x.exit==sid)});
 kAsk(t('Everything Kanki put on it is removed there and here: its cores, settings, logs and numbers.')+(tl.length?'\n'+t('These tunnels go with it: {l}. The other server stops them and closes their ports.').replace('{l}',tl.map(function(x){return x.name}).join('، ')):''),t('Delete {s}?').replace('{s}',s.name||''),t('Delete the server'),1,{tick:t('I know that this cannot be undone')}).then(function(ok){if(!ok)return;
  toast(t('Removing…'),'i');return api('DELETE','/api/servers/'+encodeURIComponent(key)+'?tunnels=1').then(function(){toast(t('Removed'));closeModal();return srvLoad(true)})}).catch(fail)}
// what is missing on a server: its agent (beside its VPN), or its VPN part
function srvComplete(key){var s=srvFind(key)||{},u='/api/servers/'+encodeURIComponent(key)+'/complete';
 if(String(key).indexOf('node:')==0)return kAsk(t('It starts next to its VPN within seconds, and brings tunnels and Xray.'),t('Install the server agent?'),t('Install')).then(function(ok){if(!ok)return;toast(t('Checking…'),'i');return api('POST',u).then(function(){toast(t('Done'));closeModal();return srvLoad(true)})}).catch(fail);
 modal(mhead(t('Install the VPN part'),s.name)+'<p class="kask">'+t('It runs by itself on the server and takes a few minutes.')+'</p>'+swField('sc_vpn',t('Serve users once installed'),true)+'<div class="setf in">'+inField('sc_dm',t('Domain (optional, for a real SSL certificate)'),{val:s.domain,ph:'de1.example.com',wide:1})+'</div>'+mfoot('sc_go',t('Install')));
 $('#sc_go').onclick=function(){var me=this;me.disabled=true;api('POST',u,{vpn:$('#sc_vpn').checked,domain:$('#sc_dm').value.trim()}).then(function(){closeModal();toast(t('Installing the VPN part…'));return srvLoad(true)}).catch(function(e){me.disabled=false;fail(e)})}}

// ---- adding a server: one command
function srvAdd(loc){var core=CORE4.map(function(c){return '<label class="uf-core" style="--pc:'+PCOL[c[0]]+'"><span class="nm"><b class="ltr">'+c[1]+'</b></span><span class="sw"><input type="checkbox" data-core="'+c[0]+'" aria-label="'+esc(c[1])+'"><span></span></span></label>'}).join('');
 modal(mhead(t('Add server'),t('One command on the new server does the rest'))+'<div class="setf in">'+inField('sa_nm',t('Name'),{ph:'Germany-1'}).replace('class="ltr"','dir="auto" maxlength="40"')+
   '<div><label class="f" for="sa_loc">'+t('Location')+'</label><k-select id="sa_loc"><option value="abroad">'+t('Abroad')+'</option><option value="iran"'+(loc=='iran'?' selected':'')+'>'+t('Iran')+'</option></k-select></div></div>'+
  '<p class="hint" id="sa_ir">'+t('A server inside Iran only carries tunnels: no core is installed on it.')+'</p>'+
  '<div id="sa_ab"><span class="f">'+t('Cores to install')+'</span><div class="core-sw">'+core+'</div><p class="hint">'+t('Only the chosen cores are installed. You can add the others later.')+'</p>'+
   '<div class="setf in">'+inField('sa_dm',t('Domain (optional, for a real SSL certificate)'),{ph:'de1.example.com',wide:1,hint:t('It must point straight at the server, with port 80 open. Empty = a certificate of its own.')})+'</div></div>'+
  swField('sa_fw',t('Turn the firewall on'),true,t('SSH, the panel and the ports of tunnels and cores stay open; everything else is closed.'))+mfoot('sa_go',t('Make the command')),'wide');
 var sel=$('#sa_loc'),mark=function(){var ir=sel.value=='iran';$('#sa_ab').hidden=ir;$('#sa_ir').hidden=!ir};sel.onchange=mark;mark();
 $$('#sa_ab [data-core]').forEach(function(x){x.onchange=function(){x.closest('.uf-core').classList.toggle('on',x.checked)}});
 $('#sa_go').onclick=function(){var me=this,ir=sel.value=='iran',cores=ir?[]:$$('#sa_ab [data-core]').filter(function(x){return x.checked}).map(function(x){return x.dataset.core}),dom=ir?'':$('#sa_dm').value.trim(),nm=$('#sa_nm').value.trim();
  if(!ir&&!cores.length)return toast(t('Choose at least one core'),1);me.disabled=true;
  api('POST','/api/servers',{name:nm,loc:sel.value,domain:dom,ssl:!!dom,vpn:cores.some(function(c){return c!='xray'}),agent_only:ir,cores:cores,firewall:$('#sa_fw').checked}).then(function(r){srvShowCmd(nm,r.command,cores.length?r.ports:null,r.id);return srvLoad(true)}).catch(function(e){me.disabled=false;fail(e)})}}
// the command, and what the server has done of it so far
function srvShowCmd(name,cmd,ports,id){modal(mhead(t('Install command'),name)+'<p class="kask">'+t('Run this on the new server, as root (Ubuntu / Debian)')+'</p><pre class="cmd ltr" id="sa_cmd">'+esc(cmd)+'</pre>'+
  (ports&&ports.length==3?'<span class="f">'+t('Ports given to this server (no other server uses them)')+'</span><div class="kchips">'+['WireGuard','AmneziaWG','Hysteria2'].map(function(x,i){return kTech(x+' '+ports[i])}).join('')+'</div>':'')+
  '<div class="ksteps" id="sa_steps"></div><p class="hint">'+t('Valid for 6 hours. Run it once; it can be run again on the same server.')+'</p>'+mfoot('sa_cp',ic('copy',16)+'<span>'+t('Copy the command')+'</span>',{no:'Close'}),'wide');
 $('#sa_cp').onclick=function(){copy(cmd)};SV.wait=id||null;srvWait()}
function srvWait(){var el=$('#sa_steps'),s=SV.wait&&srvFind(SV.wait);if(!el||!s)return;var a=s.agent||{},n=s.node,seen=!!(a.online||a.last_seen),vpn=!!(s.planned&&s.planned.length)||!!n,
  // each step: done, now, or still to come (only the first step not done spins)
  steps=[[seen,'Connect to the server and install the agent'],[vpn?!!n:seen,vpn?'Install and start the VPN cores':'No VPN core chosen: agent only'],[vpn?!!(n&&(n.online||s.local)):srvUp(s),'Firewall and finish']],cur=steps.findIndex(function(x){return !x[0]});
 el.innerHTML=steps.map(function(x,i){return '<div class="'+(x[0]?'ok':i==cur?'now':'next')+'">'+(x[0]?ic('check',16):i==cur?'<span class="spin"></span>':'<i>'+N(i+1)+'</i>')+'<span>'+t(x[1])+'</span></div>'}).join('')+(cur<0?'<p class="okline">'+ic('check',16)+t('The server is ready')+'</p>':'');
 clearTimeout(SV.wt);if(cur>=0&&modalOn())SV.wt=setTimeout(function(){api('GET','/api/servers').then(function(d){SV.d=d;srvWait();if(S.page=='nodes')srvDraw()}).catch(function(e){console.warn(e);srvWait()})},4000)}
function srvCmd(key){api('GET','/api/servers/'+encodeURIComponent(key)+'/command').then(function(r){var s=srvFind(key)||{};srvShowCmd(s.name,r.command,s.planned,key)}).catch(fail)}
// the machine of a server died or its IP was filtered: the same server on a new machine. Its settings stay; the command
// makes the new machine this server again (tunnels, Xray, its VPN part and SSL come back)
function srvReplace(key){var s=srvFind(key)||{},a=s.agent||{};
 modal(mhead(t('Replace the machine'),s.name)+'<p class="kask">'+t('Run the new command on the new machine: this server comes back there with everything it had.')+'</p><div class="setf in">'+inField('sr_addr',t('New address (IP or domain) other servers dial'),{val:a.addr,ph:t('empty = the address it connects from'),wide:1})+'</div>'+
  '<ul class="klist">'+['A domain on this server: point it to the new IP first, so SSL can be taken again.','WireGuard and AmneziaWG get new keys: files imported by hand must be taken again.','Make sure the old machine is off: two machines with one identity take turns.'].map(function(x){return '<li>'+t(x)+'</li>'}).join('')+'</ul>'+mfoot('sr_go',t('Make the new command'),{warn:1}),'wide');
 $('#sr_go').onclick=function(){var me=this;me.disabled=true;api('POST','/api/servers/'+encodeURIComponent(a.id)+'/replace',{addr:$('#sr_addr').value.trim()}).then(function(r){srvShowCmd(s.name,r.command,null,s.key);return srvLoad(true)}).catch(function(e){me.disabled=false;fail(e)})}}
