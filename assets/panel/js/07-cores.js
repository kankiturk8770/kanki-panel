// ==================================================================== cores: the overview
// Every server and every core in one table: what runs where, its port, and a switch to turn it on or off there. A core
// that is not on a server yet is installed by its switch, alone. Below it, the settings all cores share.
var CORE4=[['wg','WireGuard'],['awg','AmneziaWG'],['hy2','Hysteria2'],['xray','Xray']];
window.p_vpn=function(){
 $('#pg').innerHTML='<div class="ku">'+kuHead('cores',t('Cores'),t('What runs on each server. A switch installs a core that is not there yet, and stops one that is.'))+
  '<section class="pnl"><div id="cx">'+skel()+'</div></section>'+
  setForm('cs','Settings every core shares','',[['dns','text','DNS','DNS servers given to every user config, comma separated.','1.1.1.1, 8.8.8.8'],
   ['mtu_budget','num','Largest packet on mobile data','Bytes of the whole packet. Mobile networks in Iran pass about 1420; 1380 leaves a safe margin.','1380'],
   ['mtu','num','MTU when the automatic one is off','','1380'],
   ['mtu_auto','sw1','Automatic MTU','Each config gets the largest MTU that fits, counting the core and the tunnel on its way.'],
   ['conn_limit_on','sw1','Enforce the connection limit','A user cannot connect from more devices than their limit, on every core.']],function(){stMtu()})+
  '<details class="pnl"><summary>'+t('MTU of every config')+'</summary><div id="mtu_rep">'+skel()+'</div></details></div>';
 setFill(['cs']);stMtu();cxLoad();autoRefresh(cxLoad)};
function cxLoad(){return api('GET','/api/servers').then(function(d){SV.d=d;cxDraw()}).catch(function(e){if(!SV.d)fail(e)})}
function cxState(s,c){var sw=((s.switches||{}).cores||{})[c]||{},n=s.node,i=(n&&n.info)||{},key={wg:'wireguard',awg:'amneziawg',hy2:'hysteria2'}[c],
  svc=(i.services||[]).filter(function(x){return x.key==key})[0],su=sw.setup||{},port=(s.ports||{})[c]||i[c+'_port']||'';
 if(!sw.can&&!sw.on)return {off:1,why:sw.why};
 if(sw.on&&(su.state=='running'||(s.switches||{}).installing&&c!='xray'))return {on:1,c:'y',t:t('Installing…')};
 if(sw.on&&su.state=='failed')return {on:1,c:'r',t:t('Not installed'),tail:su.tail};
 if(!sw.on)return {on:0,c:'',t:t(c!='xray'&&sw.installed===false?'Not installed':'Off')};
 if(!srvUp(s))return {on:1,c:'r',t:t('No contact')};
 if(c=='xray')return {on:1,c:'g',t:N((s.jobs||{}).xray||0)+' '+t('inbounds')};
 return {on:1,c:svc&&!svc.active?'r':'g',t:svc&&!svc.active?t('Stopped'):port?N(port):t('Running')}}
function cxDraw(){var el=$('#cx');if(!el||!SV.d)return;var l=(SV.d.servers||[]).slice().sort(srvOrder);
 el.innerHTML='<table class="cx"><thead><tr><th>'+t('Server')+'</th>'+CORE4.map(function(c){return '<th><a href="#'+c[0]+(c[0]=='xray'?'/status':'')+'">'+c[1]+'</a></th>'}).join('')+'</tr></thead><tbody>'+l.map(function(s){
  var cell=CORE4.map(function(c){var x=cxState(s,c[0]);
   if(x.off)return '<td data-l="'+c[1]+'" class="no"><span title="'+esc(t(x.why||''))+'">—</span></td>';
   return '<td data-l="'+c[1]+'"><label class="cxs"><span class="sw"><input type="checkbox" data-cx="'+c[0]+'" data-key="'+esc(s.key)+'"'+(x.on?' checked':'')+' aria-label="'+esc(c[1]+' · '+s.name)+'"><span></span></span><small class="c-'+x.c+'"'+(x.tail?' title="'+esc(x.tail)+'"':'')+'>'+x.t+'</small></label></td>'}).join('');
  return '<tr><th scope="row"><button type="button" class="cx-n" onclick="goServer(\''+jsa(s.key)+'\')">'+(s.cc?flagOf(s.cc):'')+'<b dir="auto">'+esc(s.name)+'</b></button></th>'+(s.loc=='iran'?'<td colspan="4" class="cx-ir">'+t('Tunnels only: no core runs on a server inside Iran')+'</td>':cell)+'</tr>'}).join('')+'</tbody></table>';
 el.onchange=function(e){var i=e.target.closest('[data-cx]');if(i)coreSwitch(i.dataset.key,i.dataset.cx,i.checked,i)}}
// one core of one server on or off; the server follows within seconds (an install takes a few minutes)
window.coreSwitch=function(key,c,on,box){var s=((SV.d&&SV.d.servers)||[]).filter(function(x){return x.key==key})[0]||{},nm=(CORE4.filter(function(x){return x[0]==c})[0]||[])[1],st=((s.switches||{}).cores||{})[c]||{},
  msg=on?(st.installed===false||!s.node&&c!='xray'?'Install {c} on {s}? Only this core is installed; it takes a few minutes.':'Turn {c} on for {s}?'):'Turn {c} off on {s}? Its users there lose the connection and its port closes; its settings stay.';
 var win=!!$('#srvm'),back=function(){if(win)srvOpen(key)};
 kAsk(t(msg).replace('{c}',nm).replace('{s}',s.name||''),nm).then(function(ok){if(!ok){box.checked=!on;back();return}
  var b={};b[c]=on;box.disabled=true;api('POST','/api/servers/'+encodeURIComponent(key)+'/cores',b).then(function(){toast(t('Saved'));return srvLoad(true)}).then(function(){if(S.page=='vpn')cxDraw();if(window.svcReload)svcReload();back()}).catch(function(e){box.checked=!on;box.disabled=false;back();fail(e)})})};
