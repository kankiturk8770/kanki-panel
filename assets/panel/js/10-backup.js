// ==================================================================== backup & move
// A copy now, putting one back, the daily copy to Telegram, and moving the whole panel to a new server.
function pBackup(){$('#pg').innerHTML='<div class="ku">'+kuHead('backup',t('Backup & move'),t('Full backup of users, credentials, certificates, VPN settings, nodes and panel state'))+'<div id="rs_box"></div>'+
 kPanel(t('Backup file'),'<div class="setf in">'+pwField('bk_p',t('Passphrase'),{ph:t('Empty = panel backup passphrase')})+'<div class="kbot"><button type="button" class="btn" id="bk_go">'+ic('dl',16)+'<span>'+t('Download backup')+'</span></button></div></div>',{sub:t('Encrypted archive. File name includes date and time.')})+
 kPanel(t('Daily backup to Telegram'),'<div id="tg_in">'+skel()+'</div>',{sub:t('Once a day, one encrypted copy by the report bot.'),id:'tgb'})+
 kPanel(t('Restore'),'<div class="setf in"><div><span class="f">'+t('Backup file')+'</span><label class="b2 kfile">'+ic('box',16)+'<span id="rs_n">'+t('Choose file')+'</span><input type="file" id="rs_f" class="hide"></label></div>'+pwField('rs_p',t('Passphrase'),{ph:t('Empty = panel backup passphrase')})+'</div>'+
  swField('rs_full',t('Also bring back the keys and configs of the server'),false,t('For moving to a new server, or the same server installed again.'))+
  '<div class="setf-a"><span class="muted" id="rs_st" aria-live="polite"></span><button type="button" class="btn bd" id="rs_go">'+t('Restore backup')+'</button></div>',{sub:t('Everything in the panel is replaced by what is in the file.'),cls:'danger'})+
 kPanel(t('Move the panel to a new server'),'<div id="mv_in">'+skel()+'</div>',{id:'bk_move',sub:t("Everything moves, with the same keys: users' configs keep working.")+' '+t("This panel is locked once the new server takes the backup, so nothing is lost.")})+
 kPanel(t('Clean database'),'<div class="setf-a"><small class="muted" id="db_inf"></small><button type="button" class="b2" id="db_cl">'+ic('clean',16)+'<span>'+t('Clean now')+'</span></button></div>',{sub:t('Removes old logs, sessions and unpaid orders. Users are not touched.')})+'</div>';
 $('#bk_go').onclick=function(){var p=$('#bk_p').value,me=this;me.disabled=true;api('POST','/api/backup',{passphrase:p},{blob:1}).then(dl).catch(fail).then(function(){me.disabled=false})};
 $('#rs_f').onchange=function(){$('#rs_n').textContent=this.files[0]?this.files[0].name:t('Choose file')};
 $('#rs_go').onclick=bkRestore;
 $('#db_cl').onclick=function(){var me=this;me.disabled=true;api('POST','/api/db/clean').then(function(r){var x=r.result||{};toast(t('Done')+' · '+bytes(x.before||0)+' → '+bytes(x.after||0));return tgLoad()}).catch(fail).then(function(){me.disabled=false})};
 if(S.toMove){S.toMove=0;$('#bk_move').scrollIntoView()}
 tgLoad();restoreBox();moveLoad();clearInterval(S.timer4);S.timer4=setInterval(function(){if(S.page=='backup'&&!uiBusy()&&!$('#mv_in').contains(document.activeElement))moveLoad()},5000)}
function bkRestore(){var f=$('#rs_f').files[0],me=$('#rs_go'),st=$('#rs_st');if(!f)return toast(t('No file chosen'),1);
 kAsk(t('Restore this backup? Everything in the panel is replaced by what is in the file.'),t('Restore backup'),t('Restore backup'),1,{html:'<p class="kask">'+kTech(f.name)+'</p>'}).then(function(ok){if(!ok)return;
  return askPass(function(pw){me.disabled=true;st.textContent=t('Restoring…');
   return api('POST','/api/restore',f,{headers:{'X-Passphrase':$('#rs_p').value,'X-Full':$('#rs_full').checked?'1':'0','X-Current-Password':btoa(unescape(encodeURIComponent(pw))),'Content-Type':'application/octet-stream'}}).then(function(){st.textContent=t('Restore done, panel is restarting…');toast(t('Restore done, panel is restarting…'));setTimeout(function(){location.reload()},4000)})})})
  .catch(function(e){me.disabled=false;st.textContent=t('Failed')+': '+t(e.message||'');fail(e)})}

// ---------------------------------------------------------------- the daily copy: its switch and hour wait for «Save changes»
// 3.69: the passphrase never comes with the page: shown only after the password again (step-up)
var TG={d:{},pw:'',show:false};
function tgLoad(){return api('GET','/api/tgbackup').then(function(r){TG.d=r;tgDraw()}).catch(function(e){var el=$('#tg_in');if(el&&!$('#tg_on'))el.innerHTML='<p class="muted">'+t('Could not load')+'</p>';fail(e)})}
function tgDraw(){var el=$('#tg_in'),g=TG.d;if(!el)return;saveOff();
 el.innerHTML=(g.bot_on?'':'<div class="warnbox">'+t(g.bot_set?'The report bot is stopped, so nothing is sent.':'The report bot is not set, so nothing can be sent.')+' <a href="#bots">'+t(g.bot_set?'Open the bots':'Set the report bot')+'</a></div>')+
  swField('tg_on',t('Send a copy every day'),g.on)+'<div class="setf in">'+inField('tg_at',t('Hour (Iran time)'),{time:1,val:g.at||'09:00',hint:t('24-hour clock, for example 09:00')})+
  '<div><span class="f">'+t('Passphrase (needed to restore)')+'</span><div class="pwrow">'+kTech(TG.show&&TG.pw?TG.pw:'••••••••••')+'<span class="kbtns"><button type="button" class="b2 sm" id="tg_eye">'+ic(TG.show?'eyeoff':'eye',15)+'<span>'+t(TG.show?'Hide':'Show')+'</span></button><button type="button" class="b2 sm" id="tg_cp">'+ic('copy',15)+'<span>'+t('Copy')+'</span></button><button type="button" class="b2 sm" id="tg_pch">'+ic('edit',15)+'<span>'+t('Change')+'</span></button></span></div>'+
   (g.pass_weak?'<small class="ferr">'+t('shorter than 12 characters: choose a new one')+'</small>':'')+'</div></div>'+
  '<div class="setf-a"><small class="muted">'+(g.last?'<span class="dot '+(g.status=='ok'?'g':'r')+'"></span> '+t('Last')+': '+kTech(fmtDate(g.last,1))+(g.status=='ok'?'':' · '+esc(t(g.status))):t('None sent yet'))+'</small><button type="button" class="b2" id="tg_send"'+(g.bot_on?'':' disabled')+'>'+ic('send',15)+'<span>'+t('Send one now')+'</span></button></div>';
 $('#db_inf').innerHTML=t('Database size')+': '+kTech(bytes(g.db_size||0))+(g.cleaned?' · '+t('Last cleaned')+': '+agoS(g.cleaned):'');
 saveBar({read:function(){return {on:$('#tg_on').checked,at:$('#tg_at').value}},undo:tgDraw,save:function(){var v=this.read();if(!/^([01]\d|2[0-3]):[0-5]\d$/.test(v.at))throw new Error(t('Write the hour as HH:MM, for example 09:00'));
  return api('PUT','/api/tgbackup',v).then(function(){toast(t('Saved'));return tgLoad()})}});
 var reveal=function(cb){if(TG.pw)return cb(TG.pw);return askPass(function(pw){return api('POST','/api/tgbackup/reveal',{current:pw}).then(function(r){TG.pw=r.pass||'';cb(TG.pw)})}).catch(fail)};
 $('#tg_eye').onclick=function(){if(TG.show){TG.show=false;tgDraw()}else reveal(function(){TG.show=true;tgDraw()})};
 $('#tg_cp').onclick=function(){reveal(copy)};
 $('#tg_pch').onclick=function(){kPrompt(t('New backup passphrase'),{label:t('At least 12 characters'),type:'password',hint:t('Old backups still need the old one.'),check:function(v){return v.length<12?'At least 12 characters':''},ok:t('Change')}).then(function(p){if(!p)return;
  return askPass(function(pw){return api('PUT','/api/tgbackup',{pass:p,current:pw}).then(function(){TG.pw='';TG.show=false;toast(t('Saved'));return tgLoad()})})}).catch(fail)};
 $('#tg_send').onclick=function(){var b=this;b.disabled=true;toast(t('Sending…'),'i');api('POST','/api/tgbackup/send').then(function(){toast(t('Sent'))}).catch(fail).then(tgLoad)}}

// ---------------------------------------------------------------- the whole panel to a new server
function moveDraw(m){var el=$('#mv_in');if(!el)return;
 if(m.done>0){el.innerHTML='<p class="c-g">'+t('Moved: the panel runs on the new server. This one is stopping.')+'</p>';return}
 var steps='<ol class="ksteps"><li><b>'+t("Point the panel's domain to the new server's IP")+'</b><small>'+esc(t('In your DNS (Cloudflare or ArvanCloud), set the A record of {d} to the IP of the new server, without the CDN proxy. The old panel works until the move is done.')).replace('{d}',m.domain?kTech(m.domain):t('the panel'))+'</small></li>'+
  '<li><b>'+t('Run this on the new server (Ubuntu / Debian, as root)')+'</b><small>'+t('It takes everything from here and starts the panel there; then this panel stops.')+'</small></li></ol>';
 if(!m.active){el.innerHTML=steps+'<div class="setf in">'+inField('mv_ip',t("This server's IP (empty = found by itself)"),{val:m.ip,ph:'203.0.113.10'})+'<div class="kbot"><button type="button" class="btn" id="mv_go">'+ic('term',16)+'<span>'+t('Make the move command')+'</span></button></div></div><small class="hint">'+t('The backup above can be restored by hand on a new server too.')+'</small>';
  $('#mv_go').onclick=function(){var ip=$('#mv_ip').value.trim();askPass(function(pw){return api('POST','/api/migrate/start',{ip:ip,current:pw}).then(moveLoad)}).catch(fail)};return}
 el.innerHTML=steps+'<pre class="cmd ltr" id="mv_cmd">'+esc(m.command)+'</pre><small class="hint">'+t('Valid for 3 hours, one time. It holds the key of the backup: do not share it.')+'</small>'+
  (m.frozen?'<div class="warnbox">'+t("This panel is locked: it moved to the new server. If the move failed, cancel it to unlock.")+'</div>':'')+
  '<p>'+(m.fetched>0?kBadge(t('The new server downloaded the backup'),'g')+(m.new_ip?' '+kTech(m.new_ip):''):kBadge(t('Waiting for the new server…'),'y'))+'</p>'+
  '<div class="row"><button type="button" class="btn" id="mv_cp">'+ic('copy',16)+'<span>'+t('Copy the command')+'</span></button><button type="button" class="b2 bd" id="mv_x">'+t(m.frozen?'Cancel the move and unlock this panel':'Cancel the command')+'</button></div>';
 $('#mv_cp').onclick=function(){copy(m.command)};$('#mv_x').onclick=function(){confirmDo(function(){api('DELETE','/api/migrate').then(moveLoad).catch(fail)},t('The command stops working. The panel stays on this server.'))}}
function moveLoad(){return api('GET','/api/migrate').then(moveDraw).catch(function(e){var el=$('#mv_in');if(el)el.textContent=t(e.message||'Could not load')})}
// after a restore: which servers are back
function restoreBox(){return api('GET','/api/restore/check').then(function(r){var el=$('#rs_box');if(!el||(!r.restored_at||Date.now()/1000-r.restored_at>3*86400)&&!r.bot_conflict)return;
  var sv=r.servers||[],ok=function(x){return x.agent!==false&&!(x.vpn===false&&x.vpn_on)},bad=sv.some(function(x){return !ok(x)});
  el.innerHTML=kPanel(t('After restore'),(r.bot_conflict?'<div class="warnbox">'+t('The old server still runs this bot. Stop it there: systemctl disable --now kanki-panel')+'</div>':'')+
   (bad?sv.map(function(x){return kRow('<bdi>'+esc(x.name)+'</bdi>','',kBadge(t(ok(x)?'Connected':'Not connected yet'),ok(x)?'g':'y'))}).join(''):'<p class="c-g">'+t('Every server is connected')+'</p>'),{sub:t('Restored')+' '+ago(r.restored_at)+(r.moved_from?' · '+t('from')+' '+kTech(r.moved_from):'')})}).catch(fail)}
