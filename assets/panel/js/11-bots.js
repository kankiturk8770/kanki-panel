// ==================================================================== the two bots (Settings › Bots)
// The panel only connects them: each one's token and who its admins are. What is sold (plans, prices, payments, codes,
// campaigns, the free trial) is managed in the sales bot itself. Both have the same card and the same buttons.
function pBots(){$('#pg').innerHTML='<div class="ku">'+kuHead('bot',t('Bots'),t('Only their connection is here; sales are managed inside the sales bot.'))+'<div class="bots" id="bt">'+skel()+'</div></div>';botLoad()}
function botLoad(){return api('GET','/api/bot').then(function(b){S.bot=b;botDraw()}).catch(function(e){var el=$('#bt');if(el&&!S.bot)el.innerHTML=kEmpty('warn',t('Could not load'),esc(t(e.message||'')));else fail(e)})}
// what each card shows and sends; q = which bot a call is for (without it the sales bot)
function botCards(){var b=S.bot||{},st=function(p,on){return p?['y','Stopped']:on?['g','Online']:['r','Offline']},no=t('It does not answer');return [
 {k:'sales',ic:'bot',q:'',name:t('Sales bot'),sub:t('Sells, renews and answers the customers.'),set:!!b.token_set,user:b.username,admins:b.admins||'',own:b.admins||'',mask:b.token_masked,paused:!!b.paused,st:st(b.paused,b.online),
  err:b.conflict?t('Another program uses this token. Stop it, or make a new token in @BotFather.'):!b.paused&&!b.online?b.error||no:'',
  stop:t('The bot stops answering and selling until you start it again. The token and every setting stay.'),
  off:t('The bot stops selling and its token is removed from the panel. To connect it again, the token has to be entered once more.')},
 {k:'mon',ic:'bell',q:'?bot=mon',name:t('Report bot'),sub:t('Only for you: faults of servers and tunnels, and the daily backup.'),set:!!b.mon_set,user:b.mon_username,admins:b.mon_admins||b.admins||'',own:b.mon_admins||'',mask:b.mon_masked,paused:!!b.mon_paused,st:st(b.mon_paused,b.mon_online),
  err:!b.mon_paused&&!b.mon_online?b.mon_error||no:'',
  stop:t('No alert, no report and no daily backup is sent until you start it again. The token stays.'),
  off:t('Alerts and the daily backup are no longer sent, and the token is removed from the panel. To connect it again, the token has to be entered once more.')}]}
function botOf(k){return botCards().filter(function(x){return x.k==k})[0]}
function botDraw(){var el=$('#bt');if(!el)return;
 el.innerHTML=botCards().map(function(x){var act=x.set?kBadge(t(x.st[1]),x.st[0]):kBadge(t('Not connected'));
  if(!x.set)return kPanel(ic(x.ic,18)+'<span>'+x.name+'</span>','<form id="bf_'+x.k+'" class="setf in" data-bot="'+x.k+'">'+botFields(x)+'<div class="setf-a wide"><button type="submit" class="btn">'+t('Connect')+'</button></div></form>',{sub:x.sub,act:act,cls:'bot'});
  var btn=function(a,icon,word,c){return '<button type="button" class="b2'+(c?' '+c:'')+'" data-b'+a+'="'+x.k+'">'+ic(icon,16)+'<span>'+t(word)+'</span></button>'};
  return kPanel(ic(x.ic,18)+'<span>'+x.name+'</span>',(x.err?'<div class="warnbox">'+esc(t(x.err))+'</div>':'')+
   '<dl class="kv"><div><dt>'+t('Bot')+'</dt><dd>'+(x.user?'<a class="klink" target="_blank" rel="noopener" href="https://t.me/'+encodeURIComponent(x.user)+'">'+kTech('@'+x.user)+ic('ext',14)+'</a>':'—')+'</dd></div>'+
    '<div><dt>'+t('Admins')+'</dt><dd>'+kTech(x.admins.split(',').join(', '))+'</dd></div><div><dt>'+t('Token')+'</dt><dd>'+kTech(x.mask)+'</dd></div></dl>'+
   '<div class="kbtns">'+btn('t','health','Test connection')+btn('e','edit','Edit')+(x.paused?btn('p','play','Start'):btn('p','pause','Stop','wn'))+btn('x','close','Disconnect','bd')+'</div>',{sub:x.sub,act:act,cls:'bot'})}).join('');
 var each=function(a,fn){$$('#bt [data-b'+a+']').forEach(function(b){b.onclick=function(){fn(botOf(b.dataset['b'+a]),b)}})};
 each('t',botTest);each('e',botEdit);each('p',botPause);each('x',botOff);$$('#bt form').forEach(botWire)}
function botTest(x,b){b.disabled=true;api('POST','/api/bot/test'+x.q).then(function(r){if(r.ok)toast(t('The connection works')+' · \u2066@'+(r.username||x.user||'')+'\u2069');else toast(t('The connection failed')+': '+t(r.error||'It does not answer'),1)}).catch(fail).then(function(){b.disabled=false})}
function botPause(x){var go=function(){return api('POST','/api/bot/pause'+x.q).then(function(r){toast(t(r.paused?'The bot is stopped':'The bot is on'));return botLoad()}).catch(fail)};
 if(x.paused)go();else kAsk(x.stop,t('Stop the bot?')+' '+x.name,t('Stop'),0,{warn:1}).then(function(ok){if(ok)go()})}
function botOff(x){kAsk(x.off,t('Disconnect the bot?')+' '+x.name,t('Disconnect'),1).then(function(ok){if(!ok)return;
 return (x.k=='sales'?api('DELETE','/api/bot'):api('PUT','/api/bot',{mon_clear:true})).then(waitRestart)}).catch(fail)}
function botFields(x){return inField(x.k+'_tok',t('Bot token (from @BotFather)'),{wide:1,ph:x.set?t('Empty = keep the current token'):'123456789:AA…'})+
 inField(x.k+'_adm',t('Admins (numeric Telegram IDs)'),{wide:1,val:x.own,ph:x.k=='mon'?t('Empty = the sales bot admins'):'123456789, 987654321',hint:t('Separate the numeric IDs of the admins with a comma.')})}
function botEdit(x){modal(mhead(x.name,x.user?'@'+x.user:'',kBadge(t(x.st[1]),x.st[0]))+'<form id="bm_f" class="setf in" data-bot="'+x.k+'">'+botFields(x)+'</form><p class="hint">'+t('The panel restarts once after saving; the VPN of the users is not cut.')+'</p>'+mfoot('bm_go',t('Save changes'),{form:'bm_f'}));botWire($('#bm_f'))}
function botWire(f){f.onsubmit=function(ev){ev.preventDefault();var x=botOf(f.dataset.bot),mon=x.k=='mon',tok=$('#'+x.k+'_tok',f).value.trim(),ad=unN($('#'+x.k+'_adm',f).value).replace(/[،؛;\s]+/g,',').replace(/^,+|,+$/g,''),go=f.id=='bm_f'?$('#bm_go'):$('[type=submit]',f),b={};
 if(!x.set&&!tok)return toast(t('Token is required'),1);if(!mon&&!ad)return toast(t('Write at least one admin'),1);
 if(ad&&!/^\d+(,\d+)*$/.test(ad))return toast(t('Admin IDs are numbers, comma separated'),1);
 b[mon?'mon_admins':'admins']=ad;if(tok)b[mon?'mon_token':'token']=tok;go.disabled=true;
 api('PUT','/api/bot',b).then(function(r){closeModal();if(r.restarted)return waitRestart();toast(t('Nothing was changed'),'i');return botLoad()}).catch(function(e){go.disabled=false;fail(e)})}}
// is version a older than b
function verLt(a,b){var p=function(v){return String(v).replace(/^v/,'').split('.').map(function(x){return +x||0})},x=p(a),y=p(b),i;for(i=0;i<3;i++)if((x[i]||0)!=(y[i]||0))return (x[i]||0)<(y[i]||0);return false}
// the panel restarts to take the new token: the page asks until it answers again, one minute at most
function waitRestart(){toast(t('The panel is restarting…'),'i');var n=0,ask=function(){api('GET','/api/me').then(function(){toast(t('Done'));if(S.page=='bots')return botLoad()}).catch(function(e){console.warn(e);if(++n<24)setTimeout(ask,2500);else location.reload()})};setTimeout(ask,3000)}
