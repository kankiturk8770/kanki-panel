// ==================================================================== the parts every page is built from
// (CLAUDE.md, design rules): a page head, one row of tabs, a row of numbers, a group with one add button,
// an item row (status, flag, name, main action; tags under it; the address last), a switch with its words,
// and a sheet of the rarer actions behind "⋯" (deleting is last, apart from the rest).
function kuHead(icon,title,desc,acts){return '<header class="ku-head"><span class="ku-hi">'+ic(icon,22)+'</span><div class="ku-ht"><h2>'+title+'</h2>'+(desc?'<p>'+desc+'</p>':'')+'</div>'+(acts?'<div class="ku-ha">'+acts+'</div>':'')+'</header>'}
// tabs: [[key, label]]; cnt: {key: number}
function kuTabs(page,tabs,cur,cnt){cnt=cnt||{};return tabs.map(function(x){return '<a href="#'+page+'/'+x[0]+'" class="'+(cur==x[0]?'on':'')+'">'+t(x[1])+(cnt[x[0]]?'<em>'+N(cnt[x[0]])+'</em>':'')+'</a>'}).join('')}
// numbers: [[label, value, colour class g|y|r|'']]
function kuStats(items){return '<div class="ku-stats">'+items.map(function(x){return '<div><small>'+x[0]+'</small><b class="'+(x[2]?'c-'+x[2]:'')+'">'+x[1]+'</b></div>'}).join('')+'</div>'}
function kuGroup(title,count,add,body,id){return '<section class="ku-group"'+(id?' id="'+id+'"':'')+'><div class="ku-gh"><b>'+title+'</b>'+(count!=null?'<span class="ku-n">'+N(count)+'</span>':'')+'<span class="sp"></span>'+(add||'')+'</div><div class="ku-gb">'+body+'</div></section>'}
// a switch always has its words; the whole line is the switch
function kuSwitch(label,on,cb,sub){return '<label class="ku-sw"><span class="ku-swt"><b>'+label+'</b>'+(sub?'<small>'+sub+'</small>':'')+'</span><span class="sw"><input type="checkbox" '+(on?'checked':'')+' onchange="'+cb+'"><span></span></span></label>'}
// a line inside a group: words on one side, buttons on the other
function kuLine(words,btns){return '<div class="ku-line"><span class="ku-lt">'+words+'</span><span class="ku-lb">'+btns+'</span></div>'}
// an item row that does not open: dot, flag, name, tags (line 2), address (line 3), main action and ⋯.
// name, tags and addr are HTML: every caller passes user, server or inbound names through esc()
function kuItem(o){return '<div class="ku-item'+(o.off?' off':'')+(o.tags&&!o.addr&&!o.extra&&!o.act&&!o.menu?' one':'')+'"'+(o.click?' role="button" tabindex="0" onclick="'+o.click+'"':'')+'>'+
  '<div class="ku-i1"><span class="dot '+(o.dot||'')+'"></span>'+(o.flag||'')+'<b class="ku-nm">'+o.name+'</b><span class="sp"></span>'+(o.act||'')+
  (o.menu?'<button type="button" class="ib ku-more" aria-label="'+esc(t('More'))+'" onclick="event.stopPropagation();'+o.menu+'">⋯</button>':'')+'</div>'+
  (o.tags?'<div class="ku-i2">'+o.tags+'</div>':'')+(o.addr?'<div class="ku-i3 ltr">'+o.addr+'</div>':'')+(o.extra||'')+'</div>'}
function kuTag(text,c){return '<span class="ku-tag'+(c?' '+c:'')+'">'+text+'</span>'}
// the rarer actions of one thing: [[label, js, 'danger']]; the dangerous ones come last, apart
function kuMenu(title,sub,items){var safe=items.filter(function(x){return x[2]!='danger'}),bad=items.filter(function(x){return x[2]=='danger'});
 var b=function(x){return '<button type="button" class="ku-mi'+(x[2]=='danger'?' danger':'')+'" onclick="closeModal();'+x[1]+'">'+x[0]+'</button>'};
 modal(mhead(title,sub)+'<div class="ku-menu">'+safe.map(b).join('')+(bad.length?'<div class="ku-msep"></div>'+bad.map(b).join(''):'')+'</div>')}
// The Tunnel tab of a core: one table of every server, its direct address and the Iran address of its second
// config; «Edit» opens the same fields in a small window and saves them with the same call as before.
// rows: [{cc, name, direct, tun, note, st:[class,text], edit:js}]; on a phone each row is a small card.
function kuTunTable(rows){if(!rows.length)return '<p class="muted ku-empty">'+t('No server yet')+'</p>';
 var th='<thead><tr><th>'+t('Server')+'</th><th>'+t('Direct address')+'</th><th>'+t('Tunnel address in Iran')+'</th><th>'+t('Status')+'</th><th></th></tr></thead>';
 return '<div class="ku-tt-wrap"><table class="ku-tt">'+th+'<tbody>'+rows.map(function(r){
  return '<tr><td class="nm">'+flagOf(r.cc)+'<b>'+esc(r.name)+'</b></td>'+
   '<td data-l="'+esc(t('Direct address'))+'"><span class="ltr">'+(r.direct?esc(r.direct):'—')+'</span></td>'+
   '<td data-l="'+esc(t('Tunnel address in Iran'))+'">'+(r.tun?'<span class="ltr">'+esc(r.tun)+'</span>':'<span class="muted">'+t('No second config')+'</span>')+(r.note?'<small class="muted">'+r.note+'</small>':'')+'</td>'+
   '<td data-l="'+esc(t('Status'))+'"><span class="kxr-st '+(r.st[0]||'')+'">'+esc(r.st[1])+'</span></td>'+
   '<td class="ed">'+(r.edit?'<button type="button" class="b2 sm" onclick="'+r.edit+'">'+ic('edit',14)+' '+t('Edit')+'</button>':'')+'</td></tr>'}).join('')+'</tbody></table></div>'}
// the address users reach a server on directly
function srvDirect(s){var n=(s&&s.node)||{};return n.effective_endpoint||n.endpoint||(window.srvIp?srvIp(s):'')||''}
window.CTS={};
// (3.61) the second config of a core: the Iran server of the tunnel that carries its port, found by itself; nothing to type
function coreTunRows(core,g,list){
 return kuTunTable(list.map(function(s){var tn=s.tunnel||{},x=(tn.ports||[]).filter(function(z){return z.core==core})[0];
  CTS[core+'|'+s.key]=s;
  // carried=false: tunnels end at this server but none brings this core's port, so users get no second config
  var lost=x&&x.carried===false,use=x&&!lost?x.host:'';
  return {cc:s.cc,name:s.name,direct:srvDirect(s),tun:use?use+':'+x.via:'',note:lost?t('No tunnel carries this port: users get only the direct config')+' ('+(x.tcp?'TCP':'UDP')+' '+x.port+')':(use?t('from the tunnel that carries this port'):t('Make a tunnel that carries this port: the second config comes by itself')),
   st:lost?['r',t('Port not in a tunnel')]:use?['g',t('Through a tunnel')]:['',t('No tunnel')],edit:''}}))}

// ---------------------------------------------------------------- a settings form of its own (a core's page, the cores' common part)
// spec: [key, kind, label, hint, placeholder] with kind num | text | sw (on by default: 'sw1') | sel (its choices in the
// place of the placeholder); ['','more','…'] folds the rest away. Only what changed is sent.
var SETF={};
function setField(id,x){var n=id+'_'+x[0],hint=x[3]?'<small class="hint">'+t(x[3])+'</small>':'';
 if(x[1]=='sw'||x[1]=='sw1')return '<label class="ku-sw wide" for="'+n+'"><span class="ku-swt"><b>'+t(x[2])+'</b>'+(x[3]?'<small>'+t(x[3])+'</small>':'')+'</span><span class="sw"><input type="checkbox" id="'+n+'" data-k="'+x[0]+'" disabled><span></span></span></label>';
 if(x[1]=='sel')return '<div><label class="f" for="'+n+'">'+t(x[2])+'</label><select id="'+n+'" data-k="'+x[0]+'" disabled>'+x[4].map(function(o){return '<option value="'+esc(o[0])+'">'+esc(t(o[1]))+'</option>'}).join('')+'</select>'+hint+'</div>';
 return '<div><label class="f" for="'+n+'">'+t(x[2])+'</label><input id="'+n+'" data-k="'+x[0]+'" class="ltr" disabled'+(x[1]=='num'?' inputmode="numeric"':'')+' placeholder="'+esc(x[4]||'')+'" autocomplete="off">'+hint+'</div>'}
function setForm(id,title,sub,spec,after){var m=spec.map(function(x){return x[1]}).indexOf('more'),all=spec.filter(function(x){return x[1]!='more'}),one=function(x){return setField(id,x)};SETF[id]={spec:all,after:after};
 return '<section class="pnl"><div class="pnl-h"><h3>'+t(title)+'</h3></div>'+(sub?'<p class="pnl-s">'+t(sub)+'</p>':'')+'<form class="setf" id="'+id+'" onsubmit="setSave(event,\''+id+'\')">'+
  (m<0?all:all.slice(0,m)).map(one).join('')+(m<0?'':'<details class="wide setf-m"><summary>'+t(spec[m][2])+'</summary><div class="setf">'+all.slice(m).map(one).join('')+'</div></details>')+
  '<div class="setf-a wide"><button type="submit" class="btn" disabled>'+t('Save')+'</button></div></form></section>'}
// fills every form on the page from one read of the settings
function setFill(ids){return api('GET','/api/settings').then(function(s){ids.forEach(function(id){var f=$('#'+id);if(!f)return;
  SETF[id].spec.forEach(function(x){var e=$('#'+id+'_'+x[0]),v=s[x[0]]==null?'':String(s[x[0]]);e.disabled=false;
   if(e.type=='checkbox')e.checked=x[1]=='sw1'?v!='0':v=='1';else e.value=v;e._was=e.type=='checkbox'?e.checked:e.value});
  $('[type=submit]',f).disabled=false})}).catch(fail)}
window.setSave=function(ev,id){ev.preventDefault();var b={},n=0,f=$('#'+id),go=$('[type=submit]',f);
 $$('[data-k]',f).forEach(function(e){var v=e.type=='checkbox'?e.checked:unN(e.value).trim();if(v!==e._was){b[e.dataset.k]=e.type=='checkbox'?(v?'1':'0'):v;n++}});
 if(!n)return toast(t('Nothing was changed'));go.disabled=true;
 api('PUT','/api/settings',b).then(function(){toast(t('Saved'));return setFill([id])}).then(function(){if(SETF[id].after)SETF[id].after()}).catch(function(e){go.disabled=false;fail(e)})};
