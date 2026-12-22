// ==================================================================== dashboard, users, bot, chat, traffic, ports, tunnels

// ---- built-in logo: a K made of one stem and two links that end in nodes
function kLogo(){return '<svg class="klogo" viewBox="0 0 64 64" aria-hidden="true"><rect x="2.5" y="2.5" width="59" height="59" rx="17" fill="url(#gLbg)" stroke="url(#gGold)" stroke-width="2.2"/>'+
 '<path d="M23 17v30M42 17.5L25.5 32.5 42.5 47" fill="none" stroke="url(#gGold)" stroke-width="6.5" stroke-linecap="round" stroke-linejoin="round"/>'+
 '<circle cx="43" cy="16.5" r="4.4" style="fill:var(--btn)"/><circle cx="43.5" cy="47.5" r="4.4" style="fill:var(--btn)"/></svg>'}


function editUser(id,tab){var u=findU(id);if(!u)return;if(tab=='edit')return userEditModal(id);var p=usage(u),st=ustate(u),
  tg=(u.protocols||'').split(',').filter(function(x){return x}).map(function(x){return '<span class="ptag" style="--pc:'+(PCOL[x]||'#999')+'">'+esc(pname(x))+'</span>'}).join(''),
  cls=st=='active'?'g':st=='finished'?'y':'r',lbl=t(st=='active'?'Active':st=='finished'?(u.status=='Limited'?'Limited':'Expired'):'Disabled'),cur='';
 // (3.79) the sticky head in two rows that never overlap: the dot, the whole name, the switch and ✕; then the status,
 // the tier and the time left
 modal('<div class="us-h"><div class="us-h1"><span class="dot '+((u.online_connections>0||liveOf(u).length)?'g':'')+'"></span><b class="ltr nm">'+esc(u.username)+'</b>'+
  '<label class="sw"><input type="checkbox" id="e_sw" '+(u.enabled?'checked':'')+' aria-label="'+t('Enable')+'"><span></span></label><button class="ib" onclick="closeModal()" aria-label="close">✕</button></div>'+
  '<div class="us-h2"><span class="u-st '+cls+'" id="e_badge">'+lbl+'</span>'+tierBadge(u.tier)+'<span class="us-exp">'+ic('clock',13)+'<span>'+(u.expires_ts?leftTxt(u.expires_ts):'∞')+'</span></span></div></div>'+
  '<div class="us-tags">'+(tg||'<span class="ptag none">—</span>')+'</div>'+
  (liveOf(u).length?'<div class="lvlist"><small class="muted" style="width:100%">'+t('Connected now')+'</small>'+liveOf(u).map(function(c){return '<span style="--pc:'+(PCOL[c.p]||'#888')+'"><b>'+esc(pname(c.p))+'</b>'+(c.cc?flagOf(c.cc)+' ':'')+esc(c.s)+(c.t?' · '+flagOf('IR')+' '+t('through Iran'):'')+'</span>'}).join('')+'</div>':'<div class="lvlist"><small class="muted">'+t('Not connected right now')+'</small></div>')+
  '<div class="us-st"><div><small>'+t('Used')+'</small><b class="ltr">'+exactB(u.used_bytes)+' / '+(u.traffic_limit_gb>0?N(gbtxt(u.traffic_limit_gb)):'∞')+'</b><div class="trk"><div class="fil '+(p>85?'hot':'')+'" style="width:'+(p<0?100:Math.max(2,p))+'%"></div></div></div>'+
  '<div><small>'+t('Expiry')+'</small><b>'+jdate(u.expires_ts)+'</b><small>'+leftTxt(u.expires_ts)+'</small></div>'+
  '<div><small>'+t('Connections')+'</small><b class="ltr">'+N(u.online_connections)+' / '+(u.max_connections?N(u.max_connections):'∞')+'</b><small>'+(u.last_seen_ts?ago(u.last_seen_ts)+'<br><span class="ltr">'+jdate(u.last_seen_ts,true)+'</span>':t('never'))+'</small></div></div>'+
  // (3.52) data moved after the account ran out, and where: a server or protocol that does not take an
  // ended account off shows here
  (function(){var al=u.after_limit||{},src=al.src||{},k=Object.keys(src);if(!k.length)return '';
   return '<div class="warnbox u-mt2"><b>'+t('Data used after the account ended')+'</b><br>'+k.map(function(x){return '<span class="ltr">'+esc(x)+'</span>: <b class="ltr">'+exactB(src[x])+'</b>'}).join('<br>')+'</div>'})()+
  // (3.40) what is only in the details: note, Telegram ID and the devices that opened the link
  // (3.79) the devices: the latest one in one compact row (app, how long ago, IP); up to 4 more behind «+N»
  (function(){var dv=(u.devices||[]).slice().sort(function(a,b){return (+b.last||0)-(+a.last||0)}),seen={},rows=[];
   dv=dv.filter(function(x){var k=(x.app||x.kind||'')+'|'+(x.kanki?1:0)+'|'+(x.ip||'');if(seen[k])return false;seen[k]=1;return true}).slice(0,5);
   var drow=function(x){return '<span class="us-dev"><b>'+esc(x.app||x.kind||'—')+(x.kanki?' · Kanki':'')+'</b><small>'+(x.last?ago(x.last):'')+'</small><small class="ltr">'+esc(x.ip||'')+'</small></span>'};
   if(u.notes)rows.push('<div><small>'+t('Note')+'</small><span>'+esc(u.notes)+'</span></div>');
   if(u.tg_id)rows.push('<div><small>'+t('Telegram ID')+'</small><span class="ltr">'+esc(String(u.tg_id))+'</span></div>');
   if(dv.length)rows.push('<div class="wide us-devs"><small>'+t('Devices')+' ('+N(dv.length)+')</small>'+drow(dv[0])+
    (dv.length>1?'<div class="us-dmore" id="us_dm" hidden>'+dv.slice(1).map(drow).join('')+'</div><button type="button" class="uf-more" id="us_dmb" data-n="'+(dv.length-1)+'" aria-expanded="false" aria-controls="us_dm"><bdi dir="ltr">+'+N(dv.length-1)+'</bdi> '+t('more devices')+' ▾</button>':'')+'</div>');
   return rows.length?'<div class="us-info">'+rows.join('')+'</div>':''})()+
  // (3.78) the admin raises a BASIC / PRO account in place: same account, code, volume and end date (a customer's
  // paid upgrade from the bot starts a fresh period instead)
  (function(){var k=tierKey(u.tier)||'vip',up=TIER_KEYS.slice(TIER_KEYS.indexOf(k)+1);
   return '<div class="us-upg"><span>'+tierBadge(k)+'<small>'+t(up.length?'Same account, code, volume and end date; the other cores are added.':'The highest tier')+'</small></span>'+
    up.map(function(x){return '<button type="button" class="btn sm" data-upg="'+x+'">⬆️ <bdi dir="auto">'+TIER_NAMES[x]+'</bdi></button>'}).join('')+'</div>'})()+
  '<div class="qb5 us-q" id="us_q"><button data-t="edit">'+ic('edit',18)+'<span>'+t('Edit')+'</span></button><button data-t="link">'+ic('link',18)+'<span>'+t('Link')+'</span></button><button data-t="qr">'+ic('qr',18)+'<span>QR</span></button>'+
  '<button data-t="reset">'+ic('reset',18)+'<span>'+t('Reset')+'</span></button><button data-t="del" class="x">'+ic('trash',18)+'<span>'+t('Delete')+'</span></button></div>'+
  '<div id="us_p"></div>','usheet');
 function show(k){var el=$('#us_p');cur=k;$$('#us_q [data-t]').forEach(function(b){b.classList.toggle('on',b.dataset.t==k)});
  if(!k){el.innerHTML='';return}
  if(k=='edit'){userEditModal(u.id);return}
  if(k=='link'){el.innerHTML='<small class="muted">'+t('Subscription link')+' · '+t('Created')+' '+(u.created_at?jdate(Date.parse(u.created_at)/1000):'—')+'</small><div class="lk">'+esc(u.link)+'</div>'+
    '<div class="g2" style="gap:8px"><button class="btn" id="s_cp">'+ic('copy',16)+' '+t('Copy link')+'</button><a class="b2" style="text-decoration:none;text-align:center" target="_blank" rel="noopener" href="'+esc(u.link)+'">'+ic('ext',16)+' '+t('Open page')+'</a></div>'+
    '<div class="us-cfg"><small class="muted">'+t('Configs')+'</small><div id="sx"></div></div>'+
    '<div class="us-cfg"><small class="muted">'+t('AmneziaVPN backup: every WireGuard and AmneziaWG server in one file (Restore from backup)')+'</small>'+
    '<div class="row" style="gap:8px;flex-wrap:wrap;margin-top:6px">'+[['i','iPhone'],['a','Android'],['w','Windows']].map(function(x){return '<button class="b2 sm" data-amz="'+x[0]+'">'+ic('dl',15)+' '+x[1]+'</button>'}).join('')+'</div></div>';
   $('#s_cp').onclick=function(){copy(u.link)};sheetCfg(u.id);
   $$('[data-amz]',el).forEach(function(b){b.onclick=function(){var me=this;me.disabled=true;
    api('GET','/api/users/'+u.id+'/amnezia/'+me.dataset.amz,undefined,{blob:1}).then(function(r){dl(r);me.disabled=false}).catch(function(e){me.disabled=false;fail(e)})}});return}
  if(k=='qr')qrInto(el,u.link)}
 $$('[data-upg]').forEach(function(ug){ug.onclick=function(){confirmDo(function(){ug.disabled=true;api('POST','/api/users/'+u.id+'/upgrade',{tier:ug.dataset.upg}).then(function(){toast(t('Done'));closeModal();loadUsers()}).catch(function(e){ug.disabled=false;fail(e)})})}});
 $('#us_q').onclick=function(e){var b=e.target.closest('[data-t]');if(!b)return;var k=b.dataset.t;
  if(k=='reset')return resetU(u.id);if(k=='del')return delU(u.id);show(cur==k?'':k)};
 var dmb=$('#us_dmb');if(dmb)dmb.onclick=function(){var m=$('#us_dm'),open=m.hidden;m.hidden=!open;dmb.setAttribute('aria-expanded',open);
  dmb.innerHTML=open?t('Fewer')+' ▴':'<bdi dir="ltr">+'+N(+dmb.dataset.n)+'</bdi> '+t('more devices')+' ▾'};
 $('#e_sw').onchange=function(){var cb=this;cb.disabled=true;api('POST','/api/users/'+u.id+'/toggle').then(function(r){cb.disabled=false;u.enabled=r.enabled;u.status=r.status;var s2=ustate(u),b=$('#e_badge');
   if(b){b.className='u-st '+(s2=='active'?'g':s2=='finished'?'y':'r');b.textContent=t(s2=='active'?'Active':s2=='finished'?(u.status=='Limited'?'Limited':'Expired'):'Disabled')}toast(t('Done'));loadUsers()}).catch(function(e){cb.checked=!cb.checked;cb.disabled=false;fail(e)})};
 if(tab)show(tab)}

// (3.64) the edit form of one user: a window of its own in the middle of the screen, never a form further down
function userEditModal(id){var u=findU(id);if(!u)return;
 modal(mhead(t('Edit user'),u.username)+ufForm(u)+'<button class="lnk" id="s_rg">'+ic('refresh',14)+' '+t('New link (the old one stops working)')+'</button>'+
  '<div class="uf-save"><button class="btn" id="f_save">'+t('Save changes')+'</button></div>','wide uedit');wireForm(u);
 $('#f_save').onclick=function(){var b=formBody();if(!b)return;var nm=$('#f_name').value.trim();if(nm&&nm!=u.username){if(!nameOk(nm))return toast(t(NAME_ERR),1);b.username=nm}var me=this;me.disabled=true;
  api('PUT','/api/users/'+u.id,b).then(function(){toast(t('Saved'));closeModal();loadUsers()}).catch(function(e){me.disabled=false;fail(e)})};
 $('#s_rg').onclick=function(){confirmDo(function(){api('POST','/api/users/'+u.id+'/regen').then(function(){toast(t('Done'));return loadUsers()}).then(function(){editUser(id,'link')}).catch(fail)})};
 var f=$('#f_name');if(f)try{f.focus({preventScroll:true})}catch(e){}}

// ---- Telegram sales bot page
function pBot(){$('#pg').innerHTML='<div class="ph"><div><h2>'+t('Telegram sales bot')+'</h2><p>'+t('Create and manage the sales bot')+'</p></div><div id="bt_top"></div></div><div id="bt">'+skel()+'</div>';botLoad()}
function botLoad(){return Promise.all([api('GET','/api/bot'),api('GET','/api/overview').catch(function(){return {}})]).then(function(r){S.bot=r[0];S.bov=r[1]||{};botDraw()}).catch(fail)}
function botDraw(){var b=S.bot||{},el=$('#bt');if(!el)return;var has=!!b.token_set;
 $('#bt_top').innerHTML='';
 // (3.40.1) the shop at a glance: sales, money in, active users, orders still open
 var o=S.bov||{},bst=kuStats([[t('Total sales'),N(o.sales||0)],[t('Revenue'),money(o.revenue)],[t('Active users'),N(o.active||0),'ok'],[t('Pending orders'),N(o.pending_orders||0),(o.pending_orders?'warn':'')]]);
 var st=b.paused?['y','Paused']:b.online?['g','Online']:['r','Offline'];
 var head=has?'<div class="card bcard"><div class="bh"><span class="bav">'+ic('bot',24)+'</span><div class="bn2"><b>'+esc(b.name||t('Sales bot'))+'</b>'+(b.username?'<a class="ltr" target="_blank" rel="noopener" href="https://t.me/'+encodeURIComponent(b.username)+'">@'+esc(b.username)+'</a>':'')+'</div>'+
   '<span class="badge '+st[0]+'"><span class="dot '+st[0]+'"></span> '+t(st[1])+'</span></div>'+
   (!b.paused&&!b.online&&b.error?'<div class="warnbox ltr" style="margin:10px 0">'+esc(b.error)+'</div>':'')+(b.conflict?'<div class="warnbox">'+t('Another program uses this bot token (an old panel still running?). Stop it, or make a new token in @BotFather.')+'</div>':'')+
   '<p class="muted" style="margin:10px 0">'+t('Plans, prices and payments can also be managed inside the bot (Admin panel button).')+'</p><div class="bmeta"><span>'+t('Bot admins')+': <b class="ltr">'+esc(b.admins||'—')+'</b></span><span>'+t('Token')+': <b class="ltr">'+esc(b.token_masked||'')+'</b></span></div>'+
   '<div class="g4b"><button class="b2" id="bt_test">'+ic('send',15)+' '+t('Test connection')+'</button><button class="b2" id="bt_pause">'+ic(b.paused?'play':'pause',15)+' '+t(b.paused?'Resume':'Pause')+'</button><button class="b2" id="bt_edit">'+ic('edit',15)+' '+t('Edit')+'</button><button class="b2 bd" id="bt_del">'+ic('trash',15)+' '+t('Delete bot')+'</button></div></div>'
  :'<div class="card bempty"><span class="bav big">'+ic('bot',30)+'</span><h3>'+t('No sales bot yet')+'</h3><ol class="steps"><li>'+t('In Telegram open @BotFather, send /newbot and copy the token it gives.')+'</li><li>'+t('Get your numeric Telegram ID from @userinfobot.')+'</li><li>'+t('Press Create bot and paste both.')+'</li></ol><button class="btn" id="bt_new2">+ '+t('Create bot')+'</button></div>';
 // (3.48) the web panel keeps only the bot itself (token, admins) and the report bot: sales, payments, plans, discount
 // codes, the channel, the app message and the app files are set in the bot's own admin mini app
 el.innerHTML=(has?bst:'')+head+(has?'<div class="card bmove"><h3>⚙️ '+t('Bot management is in the bot now')+'</h3><p class="sub">'+t('Sales, payments, plans, discount codes, invites, the free trial, the smart channel, the app message and the app files are set inside Telegram: open the bot › Admin panel › «Bot management». The panel keeps only the bot\'s token.')+'</p>'+(b.username?'<a class="btn" target="_blank" rel="noopener" href="https://t.me/'+encodeURIComponent(b.username)+'">'+ic('send',15)+' '+t('Open the bot')+'</a>':'')+'</div>':'')+botMon();
 var w=function(id,fn){var x=$(id);if(x)x.onclick=fn};
 w('#bt_new',function(){botModal(false)});w('#bt_new2',function(){botModal(false)});w('#bt_edit',function(){botModal(true)});
 w('#bt_test',function(){toast(t('Checking…'));api('POST','/api/bot/test').then(function(r){toast(r.ok?'✓ @'+(r.username||''):(r.error||t('Failed')),!r.ok)}).catch(fail)});
 w('#bt_pause',function(){api('POST','/api/bot/pause').then(function(){toast(t('Done'));botLoad()}).catch(fail)});
 w('#bt_del',function(){confirmDo(function(){api('DELETE','/api/bot').then(waitRestart).catch(fail)})});}
function verLt(a,b){var p=function(v){return String(v).replace(/^v/,'').split('.').map(function(x){return +x||0})},x=p(a),y=p(b);for(var i=0;i<3;i++){if((x[i]||0)!=(y[i]||0))return (x[i]||0)<(y[i]||0)}return false}

function botModal(edit){var b=S.bot||{};modal(mhead(t(edit?'Edit bot':'Create bot'))+
 '<label class="f">'+t('Bot token (from @BotFather)')+'</label><input id="bm_t" class="ltr" autocomplete="off" placeholder="'+(edit?t('Empty = keep the current token'):'123456789:AA…')+'">'+
 '<label class="f">'+t('Admin numeric ID(s), comma separated')+'</label><input id="bm_a" class="ltr" value="'+esc(b.admins||'')+'" placeholder="123456789">'+
 '<p class="muted">'+t('The panel restarts for a few seconds after saving.')+'</p><button class="btn" style="width:100%" id="bm_go">'+t('Save')+'</button>');
 $('#bm_go').onclick=function(){var tok=$('#bm_t').value.trim(),ad=$('#bm_a').value.trim();if(!edit&&!tok)return toast(t('Token is required'),1);var me=this,body={admins:ad};if(tok)body.token=tok;me.disabled=true;
  api('PUT','/api/bot',body).then(function(){closeModal();waitRestart()}).catch(function(e){me.disabled=false;fail(e)})}}
// (3.47) the report bot: a second bot with its own token, only for the panel's owners (servers, tunnels, paths, backups)
function botMon(){var b=S.bot||{},st=b.mon_set?(b.mon_online?['g','Online']:['r','Offline']):['y','Not set'];
 return '<div class="card"><h3>🛰 '+t('Report bot')+'</h3><p class="sub">'+t('A second bot, only for you: faults of servers and tunnels, and the daily backup. The sales bot never sends these; without this bot nothing is sent.')+'</p>'+
  '<p><span class="badge '+st[0]+'"><span class="dot '+st[0]+'"></span> '+t(st[1])+'</span>'+(b.mon_username?' <a class="ltr" target="_blank" rel="noopener" href="https://t.me/'+encodeURIComponent(b.mon_username)+'">@'+esc(b.mon_username)+'</a>':'')+'</p>'+
  (b.mon_set&&!b.mon_online&&b.mon_error?'<div class="warnbox ltr" style="margin:10px 0">'+esc(b.mon_error)+'</div>':'')+
  (b.mon_set?'<div class="bmeta"><span>'+t('Report admins')+': <b class="ltr">'+esc(b.mon_admins||b.admins||'—')+'</b></span><span>'+t('Token')+': <b class="ltr">'+esc(b.mon_masked||'')+'</b></span></div>':'<ol class="steps"><li>'+t('In @BotFather make a second bot (/newbot) and copy its token.')+'</li><li>'+t('Paste it here; open the new bot and press Start.')+'</li></ol>')+
  '<div class="g2f" style="margin-top:10px"><button class="btn" onclick="botMonModal()">'+ic('edit',15)+' '+t(b.mon_set?'Edit':'Set the report bot')+'</button>'+(b.mon_set?'<button class="b2 bd" onclick="botMonOff()">'+ic('trash',15)+' '+t('Turn off')+'</button>':'<div></div>')+'</div></div>'}
function botMonModal(){var b=S.bot||{};modal(mhead(t('Report bot'))+
 '<label class="f">'+t('Bot token (from @BotFather)')+'</label><input id="mm_t" class="ltr" autocomplete="off" placeholder="'+(b.mon_set?t('Empty = keep the current token'):'123456789:AA…')+'">'+
 '<label class="f">'+t('Who gets the reports (numeric IDs, comma separated; empty = the sales bot admins)')+'</label><input id="mm_a" class="ltr" value="'+esc(b.mon_admins||'')+'" placeholder="123456789">'+
 '<p class="muted">'+t('The panel restarts for a few seconds after saving.')+'</p><button class="btn" style="width:100%" id="mm_go">'+t('Save')+'</button>');
 $('#mm_go').onclick=function(){var tok=$('#mm_t').value.trim();if(!b.mon_set&&!tok)return toast(t('Token is required'),1);var me=this,body={mon_admins:$('#mm_a').value.trim()};if(tok)body.mon_token=tok;me.disabled=true;
  api('PUT','/api/bot',body).then(function(){closeModal();waitRestart()}).catch(function(e){me.disabled=false;fail(e)})}}
function botMonOff(){confirmDo(function(){api('PUT','/api/bot',{mon_clear:true}).then(waitRestart).catch(fail)})}
function waitRestart(){toast(t('Panel is restarting…'));var n=0;setTimeout(function(){var iv=setInterval(function(){n++;api('GET','/api/me').then(function(){clearInterval(iv);toast(t('Done'));if(S.page=='bot')botLoad()}).catch(function(){if(n>24){clearInterval(iv);location.reload()}})},2500)},3000)}

// ---- traffic & stats page
var TR={h:{rx:[],tx:[]},last:null,max:40,q:'',all:false};
function pTraffic(){$('#pg').innerHTML='<div class="ph"><div><h2>'+t('Traffic & stats')+'</h2><p>'+t('Users usage and live network traffic')+'</p></div><div class="row"><button type="button" class="kib" id="tr_rf" title="'+t('Refresh')+'" aria-label="'+t('Refresh')+'">'+ic('refresh',17)+'</button></div></div><div id="tr"><div class="kskel"></div><div class="kskel"></div></div>';
 TR={h:{rx:[],tx:[]},last:null,max:40,q:'',all:false};if(DB.h&&DB.h.rx&&DB.h.rx.length>1){TR.h.rx=DB.h.rx.slice(-TR.max);TR.h.tx=(DB.h.tx||[]).slice(-TR.max)}$('#tr_rf').onclick=trLoad;trLoad();trTick();setTimeout(trTick,900);
 var n=0;clearInterval(S.timer3);S.timer3=setInterval(function(){if(S.page=='traffic'&&document.visibilityState=='visible'){trTick();if(++n%15==0)trSrvLoad()}},2000)}
function trLoad(){Promise.all([api('GET','/api/users'),api('GET','/api/nodes').catch(function(){return S.nodes||[]}),api('GET','/api/servers/traffic').catch(function(){return null})]).then(function(r){S.users=r[0];S.nodes=r[1];TR.srv=r[2];trDraw()}).catch(fail)}
// (3.45) what every server's network card moved: VPN users, tunnels in and out, everything. A user behind a
// tunnel crosses two servers, so their bytes are on both rows (both datacenters count them).
function trSrvLoad(){api('GET','/api/servers/traffic').then(function(d){TR.srv=d;trSrv()}).catch(function(){})}
function trPair(v){v=v||[0,0];return '<b class="ltr">'+N(bytes(v[0]+v[1]))+'</b><small class="muted ltr"><span>↓ '+N(bytes(v[0]))+'</span> <span>↑ '+N(bytes(v[1]))+'</span></small>'}
function trSrv(){var el=$('#tr_srv');if(!el)return;var d=TR.srv;
 if(!d){el.innerHTML='<p class="muted ku-empty">'+t('Could not load the traffic of the servers')+'</p>';return}
 var l=(d.servers||[]).slice().sort(function(a,b){return (b.none?-1:(b.d30||[0,0])[0]+(b.d30||[0,0])[1])-(a.none?-1:(a.d30||[0,0])[0]+(a.d30||[0,0])[1])}),sum={today:[0,0],d7:[0,0],d30:[0,0],total:[0,0]};
 if(!l.length){el.innerHTML='<p class="muted ku-empty">'+t('No server yet')+'</p>';return}
 l.forEach(function(r){if(r.none)return;['today','d7','d30','total'].forEach(function(k){sum[k][0]+=(r[k]||[0,0])[0];sum[k][1]+=(r[k]||[0,0])[1]})});
 var th='<thead><tr><th>'+t('Server')+'</th><th>'+t('Today')+'</th><th class="d7">'+t('Last 7 days')+'</th><th>'+t('Last 30 days')+'</th><th>'+t('Since counting began')+'</th><th>'+t('Now')+'</th></tr></thead>';
 var tr=function(r){var nm='<td class="nm"><span class="dot '+(r.online?'g':'r')+'"></span>'+flagOf(r.cc)+'<b>'+esc(r.name)+'</b>'+(r.none?'':'<small class="muted"><span class="ltr">'+esc(r.nic||'')+'</span> <span>'+t('since')+' '+jdate(r.since)+'</span></small><button type="button" class="b2 sm" data-sd="'+esc(r.key)+'">'+ic('traffic',14)+' '+t('Days')+'</button>')+'</td>';
  if(r.none)return '<tr>'+nm+'<td colspan="5" data-l="'+esc(t('Traffic'))+'"><span class="muted">'+t('Update this server to see its traffic')+'</span></td></tr>';
  var lv=r.live||[0,0];
  return '<tr>'+nm+'<td data-l="'+esc(t('Today'))+'">'+trPair(r.today)+'</td><td class="d7" data-l="'+esc(t('Last 7 days'))+'">'+trPair(r.d7)+'</td><td data-l="'+esc(t('Last 30 days'))+'">'+trPair(r.d30)+'</td>'+
   '<td data-l="'+esc(t('Since counting began'))+'">'+trPair(r.total)+'</td><td data-l="'+esc(t('Now'))+'"><b class="ltr">↓ '+N(rate(lv[0]))+'</b><small class="muted ltr"><span>↑ '+N(rate(lv[1]))+'</span></small></td></tr>'};
 el.innerHTML='<div class="ku-tt-wrap"><table class="ku-tt ktr-st">'+th+'<tbody>'+l.map(tr).join('')+
  '<tr class="sum"><td class="nm"><b>'+t('All servers')+'</b></td><td data-l="'+esc(t('Today'))+'">'+trPair(sum.today)+'</td><td class="d7" data-l="'+esc(t('Last 7 days'))+'">'+trPair(sum.d7)+'</td><td data-l="'+esc(t('Last 30 days'))+'">'+trPair(sum.d30)+'</td><td data-l="'+esc(t('Since counting began'))+'">'+trPair(sum.total)+'</td><td></td></tr>'+
  '</tbody></table></div><p class="muted ktr-note">'+t('Measured on each server\'s network card: users, tunnels and everything else. Traffic through a tunnel crosses two servers, so it is on both rows. Days are Tehran days.')+'</p>';
 el.onclick=function(e){var b=e.target.closest('[data-sd]');if(b)trDays(b.dataset.sd)}}
function trDays(key){var r=((TR.srv||{}).servers||[]).filter(function(x){return x.key==key})[0];if(!r||r.none)return;
 var d0=Math.floor((r.since+12600)/86400),ds=(r.days||[]).filter(function(x){return x[0]>=d0}).reverse(),mx=1;ds.forEach(function(x){mx=Math.max(mx,x[1]+x[2])});
 modal(mhead(t('Traffic by day'),r.name)+'<div class="ktr-days">'+ds.map(function(x){var w=Math.round((x[1]+x[2])/mx*100);
  return '<div class="kbr"><span class="kbr-l ltr">'+jdate(x[0]*86400-12600+43200)+'</span><span class="trk"><span class="fil" style="width:'+(x[1]+x[2]>0?Math.max(1,w):0)+'%"></span></span><b class="kbr-v ltr" title="↓ '+N(bytes(x[1]))+' · ↑ '+N(bytes(x[2]))+'">'+N(bytes(x[1]+x[2]))+'</b></div>'}).join('')+'</div>'+
  '<p class="muted">↓ '+t('Received')+' · ↑ '+t('Sent')+' — '+t('since')+' '+jdate(r.since,1)+'</p>')}
function trTick(){api('GET','/api/live').then(function(l){var p=TR.last;TR.last=l;if(!p)return;var sec=Math.max(.5,(l.ts-p.ts)/1000),v={rx:Math.max(0,(l.net_rx-p.net_rx)/sec),tx:Math.max(0,(l.net_tx-p.net_tx)/sec)};
  ['rx','tx'].forEach(function(k){TR.h[k].push(v[k]);if(TR.h[k].length>TR.max)TR.h[k].shift()});
  var a=$('#tr_rx'),b=$('#tr_tx'),c=$('#tr_ch');if(a)a.textContent=N(rate(v.rx));if(b)b.textContent=N(rate(v.tx));if(c)c.innerHTML=areaChart([{v:TR.h.rx,c:'a'},{v:TR.h.tx,c:'b'}],{h:160,cap:TR.max})}).catch(function(){})}
// (3.41) the totals, the live chart with its legend, who uses what (protocol and server), then every user
function trDraw(){var el=$('#tr');if(!el)return;var us=S.users||[],tot=0,lim=0,lu=0,pc={};
 us.forEach(function(u){var used=+u.traffic_used_gb||0;tot+=used;if(u.traffic_limit_gb>0){lim+=+u.traffic_limit_gb;lu+=Math.min(used,+u.traffic_limit_gb)}(u.protocols||'').split(',').forEach(function(p){pc[p]=(pc[p]||0)+1})});
 var pl=lim>0?Math.round(lu/lim*1000)/10:0,
  bar=function(lbl,v,col){var w=us.length?Math.max(0,Math.min(100,Math.round(v/us.length*100))):0;return '<div class="kbr"><span class="kbr-l">'+lbl+'</span><span class="trk"><span class="fil" style="width:'+w+'%'+(col?';background:'+col:'')+'"></span></span><b class="kbr-v">'+N(v)+'</b></div>'};
 el.innerHTML=kuStats([[t('Total recorded usage'),'<span class="ltr">'+N(gbtxt(tot))+'</span>'],[t('Quota of limited users')+' · '+N(pl)+'% '+t('of it used'),'<span class="ltr">'+N(gbtxt(lim))+'</span>'],
   ['↓ '+t('Download')+' · '+t('this server'),'<span class="ltr" id="tr_rx">—</span>'],['↑ '+t('Upload')+' · '+t('this server'),'<span class="ltr" id="tr_tx">—</span>']])+
  '<section class="card"><div class="kc-h"><div><h3>'+t('Live network traffic')+'</h3><small class="muted">'+t('Download and upload, every 2 seconds')+'</small></div>'+
   '<div class="klegend"><span class="a"><i></i>'+t('Download')+'</span><span class="b"><i></i>'+t('Upload')+'</span></div></div><div class="ch ktr-ch" id="tr_ch"></div></section>'+
  '<section class="card ktr-s"><div class="kc-h"><div><h3>'+t('Traffic of each server')+'</h3><small class="muted">'+t('Received and sent by the server itself, tunnels included')+'</small></div></div><div id="tr_srv"></div></section>'+
  '<div class="kgrid"><section class="card c6"><div class="kc-h"><div><h3>'+t('By protocol')+'</h3><small class="muted">'+t('Users')+'</small></div></div>'+PROTOS.map(function(p){return bar('<span class="ptag" style="--pc:'+PCOL[p[0]]+'">'+p[1]+'</span>',pc[p[0]]||0,PCOL[p[0]])}).join('')+'</section>'+
  '<section class="card c6"><div class="kc-h"><div><h3>'+t('By node')+'</h3><small class="muted">'+t('Users')+'</small></div></div>'+((S.nodes||[]).map(function(n){return bar('<span class="nmn">'+esc(n.name)+'</span>',n.users||0)}).join('')||'<span class="muted">—</span>')+'</section></div>'+
  '<section class="card ktr-u"><div class="kc-h"><div><h3>'+t('Users usage')+'</h3><small class="muted">'+t('Used volume, limit and percent')+'</small></div><label class="ktr-q"><span class="vh">'+t('Search')+'</span><input id="tr_q" type="search" autocomplete="off" placeholder="'+t('Search')+'"></label></div><div id="tr_ul" class="trul"></div></section>';
 $('#tr_q').value=TR.q;$('#tr_q').oninput=function(){TR.q=this.value.toLowerCase();trUsers()};trUsers();trSrv();if(TR.h.rx.length>1)$('#tr_ch').innerHTML=areaChart([{v:TR.h.rx,c:'a'},{v:TR.h.tx,c:'b'}],{h:160,cap:TR.max})}
function trUsers(){var el=$('#tr_ul');if(!el)return;var l=(S.users||[]).filter(function(u){return !TR.q||u.username.toLowerCase().indexOf(TR.q)>=0}).sort(function(a,b){return b.traffic_used_gb-a.traffic_used_gb}),max=TR.all?l.length:30;
 el.innerHTML=l.slice(0,max).map(function(u){var p=usage(u),st=ustate(u);return '<button class="urow" data-u="'+u.id+'"><span class="dot '+(st=='disabled'?'r':st=='finished'?'y':(u.online_connections>0||liveOf(u).length)?'g':'')+'"></span><b class="ltr nm">'+esc(u.username)+'</b>'+
  '<span class="uu ltr">'+N(gbtxt(u.traffic_used_gb))+' / '+(u.traffic_limit_gb>0?N(gbtxt(u.traffic_limit_gb)):'∞')+'</span><span class="ub"><span class="trk"><span class="fil '+(p>85?'hot':'')+'" style="width:'+(p<0?0:Math.max(1,p))+'%"></span></span></span><span class="up ltr">'+(p<0?'∞':N(p)+'%')+'</span></button>'}).join('')+
  (l.length>max?'<button class="b2" style="width:100%;margin-top:8px" id="tr_more">'+t('Show all')+' ('+N(l.length)+')</button>':'')+(l.length?'':'<span class="muted">'+t('No match')+'</span>');
 el.onclick=function(e){var b=e.target.closest('[data-u]');if(b){editUser(+b.dataset.u);return}if(e.target.closest('#tr_more')){TR.all=true;trUsers()}}}
