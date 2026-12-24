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
  '<div class="qb5 us-q" id="us_q"><button data-t="edit">'+ic('edit',18)+'<span>'+t('Edit')+'</span></button><button data-t="link">'+ic(u.link?'link':'key',18)+'<span>'+t(u.link?'Link':'Code')+'</span></button><button data-t="qr">'+ic('qr',18)+'<span>QR</span></button>'+
  '<button data-t="reset">'+ic('reset',18)+'<span>'+t('Reset')+'</span></button><button data-t="del" class="x">'+ic('trash',18)+'<span>'+t('Delete')+'</span></button></div>'+
  '<div id="us_p"></div>','usheet');
 function show(k){var el=$('#us_p');cur=k;$$('#us_q [data-t]').forEach(function(b){b.classList.toggle('on',b.dataset.t==k)});
  if(!k){el.innerHTML='';return}
  if(k=='edit'){userEditModal(u.id);return}
  // (4.2) a Kanki VPN account has no subscription link: only the code that logs the app in
  if(k=='link'){el.innerHTML='<small class="muted">'+t(u.link?'Subscription link':'Login code of the Kanki app')+' · '+t('Created')+' '+(u.created_at?jdate(Date.parse(u.created_at)/1000):'—')+'</small><div class="lk">'+esc(u.link||u.code)+'</div>'+
    '<div class="g2" style="gap:8px"><button class="btn" id="s_cp">'+ic('copy',16)+' '+t(u.link?'Copy link':'Copy the login code')+'</button>'+(u.link?'<a class="b2" style="text-decoration:none;text-align:center" target="_blank" rel="noopener" href="'+esc(u.link)+'">'+ic('ext',16)+' '+t('Open page')+'</a>':'')+'</div>'+
    '<div class="us-cfg"><small class="muted">'+t('Configs')+'</small><div id="sx"></div></div>'+
    (!u.link?'':'<div class="us-cfg"><small class="muted">'+t('AmneziaVPN backup: every WireGuard and AmneziaWG server in one file (Restore from backup)')+'</small>'+
    '<div class="row" style="gap:8px;flex-wrap:wrap;margin-top:6px">'+[['i','iPhone'],['a','Android'],['w','Windows']].map(function(x){return '<button class="b2 sm" data-amz="'+x[0]+'">'+ic('dl',15)+' '+x[1]+'</button>'}).join('')+'</div></div>');
   $('#s_cp').onclick=function(){copy(u.link||u.code)};sheetCfg(u.id);
   $$('[data-amz]',el).forEach(function(b){b.onclick=function(){var me=this;me.disabled=true;
    api('GET','/api/users/'+u.id+'/amnezia/'+me.dataset.amz,undefined,{blob:1}).then(function(r){dl(r);me.disabled=false}).catch(function(e){me.disabled=false;fail(e)})}});return}
  if(k=='qr')qrInto(el,u.link||u.code)}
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

// ---------------------------------------------------------------- the two bots (Settings › Bots)
// (4.1) the panel only connects them: each one's token and who its admins are. What is sold (plans, prices, payments,
// codes, campaigns, the free trial) is managed in the sales bot itself.
function pBots(){$('#pg').innerHTML='<div class="ku">'+kuHead('bot',t('Bots'),t('Only their connection is here; sales are managed inside the sales bot.'))+'<div class="bots" id="bt">'+skel()+'</div></div>';botLoad()}
function botLoad(){return api('GET','/api/bot').then(function(b){S.bot=b;botDraw()}).catch(fail)}
// what each card shows and sends: the same card for both
function botCards(b){return [
 {k:'sales',ic:'bot',name:t('Sales bot'),sub:t('Sells, renews and answers the customers.'),set:!!b.token_set,user:b.username,admins:b.admins,mask:b.token_masked,
  st:b.paused?['y','Paused']:b.online?['g','Online']:['r','Offline'],err:b.conflict?t('Another program uses this token. Stop it, or make a new token in @BotFather.'):!b.paused&&!b.online?b.error||t('It does not answer'):''},
 {k:'mon',ic:'bell',name:t('Report bot'),sub:t('Only for you: faults of servers and tunnels, and the daily backup.'),set:!!b.mon_set,user:b.mon_username,admins:b.mon_admins||b.admins,mask:b.mon_masked,
  st:b.mon_online?['g','Online']:['r','Offline'],err:!b.mon_online?b.mon_error||t('It does not answer'):''}]}
function botDraw(){var b=S.bot||{},el=$('#bt');if(!el)return;
 el.innerHTML=botCards(b).map(function(x){
  var head='<div class="bot-h"><span class="phi">'+ic(x.ic,18)+'</span><div><b>'+x.name+'</b><small>'+x.sub+'</small></div>'+(x.set?'<span class="badge '+x.st[0]+'"><span class="dot '+x.st[0]+'"></span> '+t(x.st[1])+'</span>':'')+'</div>';
  if(!x.set)return '<section class="pnl bot">'+head+botForm(x,true)+'</section>';
  return '<section class="pnl bot">'+head+(x.err?'<p class="redline">'+esc(x.err)+'</p>':'')+
   '<dl class="bot-d"><div><dt>'+t('Bot')+'</dt><dd>'+(x.user?'<a class="ltr" target="_blank" rel="noopener" href="https://t.me/'+encodeURIComponent(x.user)+'">@'+esc(x.user)+'</a>':'—')+'</dd></div><div><dt>'+t('Admins')+'</dt><dd class="ltr">'+esc(x.admins||'—')+'</dd></div><div><dt>'+t('Token')+'</dt><dd class="ltr">'+esc(x.mask||'')+'</dd></div></dl>'+
   '<div class="bot-a">'+(x.k=='sales'?'<button class="b2 sm" id="bt_test">'+t('Test connection')+'</button><button class="b2 sm" id="bt_pause">'+t(b.paused?'Resume':'Pause')+'</button>':'')+
   '<button class="b2 sm" data-be="'+x.k+'">'+ic('edit',13)+' '+t('Edit')+'</button><button class="b2 sm bd" data-bx="'+x.k+'">'+t('Disconnect')+'</button></div></section>'}).join('');
 var w=function(id,fn){var x=$(id);if(x)x.onclick=fn};
 w('#bt_test',function(){toast(t('Checking…'));api('POST','/api/bot/test').then(function(r){toast(r.ok?'✓ @'+(r.username||''):(r.error||t('Failed')),!r.ok)}).catch(fail)});
 w('#bt_pause',function(){api('POST','/api/bot/pause').then(function(){toast(t('Done'));botLoad()}).catch(fail)});
 $$('#bt [data-be]').forEach(function(e){e.onclick=function(){var x=botCards(S.bot||{}).filter(function(z){return z.k==e.dataset.be})[0];modal(mhead(x.name)+botForm(x,false));botWire($('#mbox'))}});
 $$('#bt [data-bx]').forEach(function(e){e.onclick=function(){confirmDo(function(){(e.dataset.bx=='sales'?api('DELETE','/api/bot'):api('PUT','/api/bot',{mon_clear:true})).then(waitRestart).catch(fail)})}});
 botWire(el)}
function botForm(x,first){return '<form class="bot-f" data-bot="'+x.k+'"><div><label class="f">'+t('Bot token (from @BotFather)')+'</label><input name="token" class="ltr" autocomplete="off" placeholder="'+esc(first?'123456789:AA…':t('Empty = keep the current token'))+'"></div>'+
 '<div><label class="f">'+t('Admins (numeric Telegram IDs)')+'</label><input name="admins" class="ltr" value="'+esc(first&&x.k=='mon'?'':x.k=='mon'?(S.bot||{}).mon_admins||'':x.admins||'')+'" placeholder="'+esc(x.k=='mon'?t('Empty = the sales bot admins'):'123456789')+'"></div>'+
 '<button type="submit" class="btn">'+t(first?'Connect':'Save')+'</button></form>'}
function botWire(root){$$('form[data-bot]',root).forEach(function(f){f.onsubmit=function(ev){ev.preventDefault();var mon=f.dataset.bot=='mon',set=mon?(S.bot||{}).mon_set:(S.bot||{}).token_set,
  tok=f.elements.token.value.trim(),ad=unN(f.elements.admins.value).trim(),body={},go=$('[type=submit]',f);
  if(!set&&!tok)return toast(t('Token is required'),1);if(!mon&&!ad)return toast(t('Write at least one admin'),1);
  body[mon?'mon_admins':'admins']=ad;if(tok)body[mon?'mon_token':'token']=tok;go.disabled=true;
  api('PUT','/api/bot',body).then(function(){closeModal();waitRestart()}).catch(function(e){go.disabled=false;fail(e)})}})}
function verLt(a,b){var p=function(v){return String(v).replace(/^v/,'').split('.').map(function(x){return +x||0})},x=p(a),y=p(b);for(var i=0;i<3;i++){if((x[i]||0)!=(y[i]||0))return (x[i]||0)<(y[i]||0)}return false}
function waitRestart(){toast(t('Panel is restarting…'));var n=0;setTimeout(function(){var iv=setInterval(function(){n++;api('GET','/api/me').then(function(){clearInterval(iv);toast(t('Done'));if(S.page=='bots')botLoad()}).catch(function(){if(n>24){clearInterval(iv);location.reload()}})},2500)},3000)}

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
  '</tbody></table></div><p class="muted ktr-note">'+t('Counted on each server\'s network card; traffic of a tunnel is on both its servers.')+'</p>';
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
