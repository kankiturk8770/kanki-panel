// ==================================================================== users: the window of one user
// Everything about one user at a glance; its foot has what is done most (edit, link, QR) and the rest behind «⋯». The tier
// is only shown here; it is changed in the edit form.
function editUser(id,tab){var u=findU(id);if(!u)return;var p=usage(u),st=ustateOf(u),lv=liveOf(u),al=(u.after_limit||{}).src||{},alk=Object.keys(al),info=function(k,v,wide){return '<div'+(wide?' class="wide"':'')+'><small>'+t(k)+'</small><div>'+v+'</div></div>'};
 modal('<div class="mh us-h"><span class="dot '+(isOn(u)?'g':'')+'"></span><b class="ltr nm">'+esc(u.username)+'</b><span id="e_badge">'+kBadge(st[1],st[0])+'</span><span class="sp"></span>'+
   '<label class="sw"><input type="checkbox" id="e_sw" '+(u.enabled?'checked':'')+' aria-label="'+esc(t('The account is active'))+'"><span></span></label>'+xBtn()+'</div>'+
  '<div class="us-live'+(lv.length?' on':'')+'">'+(lv.length?'<b>'+t('Connected now')+'</b>'+lv.map(function(c){return '<span>'+flagOf(c.cc)+'<bdi>'+esc(c.s)+'</bdi> · '+kTech(protoName(c.p))+(c.t?' · '+t('through Iran'):'')+'</span>'}).join(''):'<b>'+t('Not connected right now')+'</b>'+(u.last_seen_ts?'<span>'+t('Last online')+' '+ago(u.last_seen_ts)+'</span>':''))+'</div>'+
  '<div class="us-use"><div class="us-u1"><span><small>'+t('Used')+'</small><b class="tech">'+exactB(u.used_bytes)+'</b></span><span><small>'+t('Volume')+'</small><b class="'+(u.traffic_limit_gb>0?'tech':'')+'">'+limTxt(u)+'</b></span></div>'+
   (p<0?'':'<span class="uc-bar'+(p>=100?' full':p>=80?' warm':'')+'"><i style="width:'+Math.max(2,p)+'%"></i></span><small class="us-pc">'+kTech(N(p)+'%')+'</small>')+'</div>'+
  (alk.length?'<div class="warnbox"><b>'+t('Data used after the account ended')+'</b>'+alk.map(function(x){return '<br>'+kTech(x)+': '+kTech(exactB(al[x]))}).join('')+'</div>':'')+
  '<div id="us_p"></div>'+
  '<div class="us-info">'+info('Expiry',u.expires_ts?kTech(jdate(u.expires_ts,true))+' <span class="muted">'+daysTxt(u.expires_ts)+'</span>':t('Unlimited'))+
   info('Simultaneous connections',connTxt(u))+info('Subscription tier',tierBadge(u.tier))+
   info('Cores','<span class="us-tags">'+((u.protocols||'').split(',').filter(Boolean).map(function(x){return '<span class="ptag ltr" style="--pc:'+(PCOL[x]||'#999')+'">'+esc(protoName(x))+'</span>'}).join('')||'—')+'</span>')+
   (u.tg_id?info('Telegram ID',kCopy(String(u.tg_id))):'')+(u.created_at?info('Created',kTech(jdate(Date.parse(u.created_at)/1000))):'')+(u.notes?info('Note','<span dir="auto" class="us-note">'+esc(u.notes)+'</span>',1):'')+'</div>'+devList(u)+
  '<div class="mfoot us-f"><button type="button" class="btn" data-t="edit">'+ic('edit',16)+'<span>'+t('Edit')+'</span></button><button type="button" class="b2" data-t="copy">'+ic(u.link?'copy':'key',16)+'<span>'+t(u.link?'Copy link':'Copy the code')+'</span></button>'+
   '<button type="button" class="b2" data-t="link" aria-expanded="false" aria-controls="us_p">'+ic('qr',16)+'<span>'+t('QR code')+'</span></button><button type="button" class="b2 ico" data-t="more" aria-haspopup="menu" aria-label="'+esc(t('More'))+'">'+ic('dots',18)+'</button></div>','usheet');
 $('.us-f').onclick=function(e){var b=e.target.closest('[data-t]');if(!b)return;var k=b.dataset.t;
  if(k=='edit')userEditModal(u.id);else if(k=='copy')copy(u.link||u.code);else if(k=='link')userLink(u,!$('#us_p').firstChild);
  else kMenu(b,u.username,[[t('Reset the used volume'),function(){resetU(u.id)},'','reset']].concat(u.link?[[t('Open the subscription page'),function(){window.open(u.link,'_blank','noopener')},'','ext']]:[]).concat([[t('Delete the user'),function(){delU(u.id)},'danger','trash']]))};
 $('#e_sw').onchange=function(){var cb=this,go=function(){cb.disabled=true;api('POST','/api/users/'+u.id+'/toggle').then(function(r){cb.disabled=false;u.enabled=r.enabled;u.status=r.status;cb.checked=!!r.enabled;var s=ustateOf(u),b=$('#e_badge');if(b)b.innerHTML=kBadge(s[1],s[0]);toast(t('Done'));return loadUsers()}).catch(function(e){cb.checked=!cb.checked;cb.disabled=false;fail(e)})};
  if(cb.checked)return go();kAsk(t('{n} is cut off until you enable it again.').replace('{n}',u.username),t('Disable the user?'),t('Disable'),1).then(function(ok){if(ok)go();else cb.checked=true})};
 if(tab)userLink(u,true)}
// the devices that opened the link: the app, the address and when
function devList(u){var seen={},l=(u.devices||[]).slice().sort(function(a,b){return (+b.last||0)-(+a.last||0)}).filter(function(x){var k=(x.app||x.kind||'')+'|'+(x.kanki?1:0)+'|'+(x.ip||'');if(seen[k])return false;return seen[k]=true});if(!l.length)return '';
 return kFold(t('Devices')+' ('+N(l.length)+')','<div class="ugrid2">'+l.map(function(x){return kRow('<bdi>'+esc(x.app||x.kind||'—')+(x.kanki?' · Kanki':'')+'</bdi>',x.ip?kTech(x.ip):'',x.last?'<small>'+ago(x.last)+'</small>':'')}).join('')+'</div>')}
// the QR and the link (a Kanki VPN account has no subscription link, only the code that logs the app in), with every config under it
function userLink(u,on){var el=$('#us_p'),b=$('.us-f [data-t=link]'),v=u.link||u.code;b.classList.toggle('on',on);b.setAttribute('aria-expanded',on);if(!on){el.innerHTML='';return}
 el.innerHTML='<div class="us-link"><div id="us_qr"></div><small>'+t(u.link?'Subscription link':'Login code of the Kanki app')+'</small>'+kCopy(v)+'</div>'+
  kFold(t('Configs'),'<div id="sx"></div>'+
  (!u.link?'':'<div class="krow"><span class="krow-t"><b>'+t('AmneziaVPN backup file')+'</b><small>'+t('Every WireGuard and AmneziaWG server in one file, for «Restore from backup»')+'</small></span></div><div class="row u-g2">'+[['i','iPhone'],['a','Android'],['w','Windows']].map(function(x){return '<button type="button" class="b2 sm" data-amz="'+x[0]+'">'+ic('dl',15)+'<span class="ltr">'+x[1]+'</span></button>'}).join('')+'</div>'));
 qrInto($('#us_qr'),v);userCfgs(u);
 $$('[data-amz]',el).forEach(function(b){b.onclick=function(){b.disabled=true;api('GET','/api/users/'+u.id+'/amnezia/'+b.dataset.amz,undefined,{blob:1}).then(dl).catch(fail).then(function(){b.disabled=false})}});
 el.scrollIntoView({block:'nearest'})}
function userCfgs(u){var un=u.nodes.split(',').filter(Boolean),pr=u.protocols.split(','),map={wg:['wireguard','WireGuard','wg_pub'],awg:['amneziawg','AmneziaWG','awg_pub'],hy2:['hysteria2','Hysteria2','hy2_port']},
  rows=S.nodes.filter(function(n){return un.length?un.indexOf(n.id)>=0:n.accept_all}).map(function(n){var inf=n.info||{},b=pr.filter(function(p){return map[p]&&inf[map[p][2]]}).map(function(p){
    return '<a class="cfgb" style="--pc:'+PCOL[p]+'"'+(p=='hy2'?' target="_blank" rel="noopener"':'')+' href="/api/config/'+u.id+'/'+map[p][0]+'?sub='+encodeURIComponent(u.code)+'&node='+encodeURIComponent(n.id)+'">'+ic('dl',14)+'<span class="ltr">'+map[p][1]+'</span></a>'}).join('');
   return b?'<div class="us-cfg">'+flagOf(n.cc)+'<b><bdi>'+esc(n.name)+'</bdi></b><span class="row">'+b+'</span></div>':''});
 // the full Xray client configs live with the user (one Users list for every core)
 if(hasP(u,'xray'))rows.push('<div class="us-cfg"><b>Xray</b><span class="row"><button type="button" class="cfgb" style="--pc:'+PCOL.xray+'" id="sx_x">'+ic('xray',14)+'<span>'+t('Full client config')+'</span></button></span></div>');
 $('#sx').innerHTML=rows.join('')||'<p class="muted">'+t('No configs: user has no nodes or protocols')+'</p>';
 var xb=$('#sx_x');if(xb)xb.onclick=function(){(XR.d?Promise.resolve(XR.d):api('GET','/api/xray').then(function(d){XR.d=d;return d})).then(function(){xrUserCfgs(u.id)}).catch(fail)}}
