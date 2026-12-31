// ==================================================================== (3.77) free trials, apart from the customers
// From the bot and the Kanki app: never in «Users» or its counters; the time left, what was used, and removal (finished
// ones go by themselves after two days).
window.p_trials=function(){$('#pg').innerHTML='<div class="ku">'+kuHead('gift',t('Trials'),t('One trial per Telegram account; it goes by itself two days after its end.'),'<button type="button" class="kib" id="trl_rf" aria-label="'+esc(t('Refresh'))+'">'+ic('refresh',17)+'</button>')+'<div id="trl_l">'+skel()+'</div></div>';
 $('#trl_rf').onclick=trlLoad;$('#trl_l').onclick=function(e){var b=e.target.closest('[data-trd]');if(b)trlDel(+b.dataset.trd,b.dataset.n);if(e.target.closest('[data-again]'))trlLoad()};
 trlLoad();autoRefresh(trlLoad)};
function trlLeft(s){if(s<=0)return t('Ended');var h=Math.floor(s/3600),m=Math.floor(s%3600/60);return h>=48?N(Math.floor(h/24))+' '+t('days'):h?N(h)+' '+t('hours')+(m?' '+t('and')+' '+N(m)+' '+t('minutes'):''):N(Math.max(1,m))+' '+t('minutes')}
function trlLoad(){return api('GET','/api/trials').then(function(r){var el=$('#trl_l'),l=r&&r.trials||[];if(!el)return;
  el.innerHTML=l.length?'<div class="trls">'+l.map(trlCard).join('')+'</div>':kPanel(t('Active trials'),kEmpty('gift',t('There is no active trial user right now'),t('A trial is given once per Telegram account (sales bot or the Kanki app), with a short time and a small volume, and is removed by itself two days after its end.')),{open:1,act:kBadge(N(0))})})
 .catch(function(e){var el=$('#trl_l');if(el&&!$('.trls',el))el.innerHTML=kPanel(t('Active trials'),kEmpty('warn',t('The list of trials could not be read'),t(e.message||''),'<button type="button" class="b2" data-again>'+ic('refresh',15)+'<span>'+t('Try again')+'</span></button>'),{open:1});else fail(e)})}
function trlCard(x){var p=x.quota_mb>0?Math.min(100,Math.round(x.used_mb/x.quota_mb*100)):0;
 return '<article class="uc trl"><div class="uc-h"><span class="dot uc-on '+(x.online?'g':'')+'"></span><b class="nm ltr">'+esc(x.username)+'</b>'+tierBadge(x.tier)+kuTag(t(x.source=='bot'?'Bot':'App'))+'</div>'+
  '<div class="uc-m"><span>'+ic('clock',14)+t('Time left')+': <b>'+trlLeft(x.left_s)+'</b></span>'+(x.tg_id?'<span>'+ic('send',14)+kTech(x.tg_id)+'</span>':'')+'</div>'+
  '<span class="uc-bar'+(p>=100?' full':p>=80?' warm':'')+'"><i style="width:'+Math.max(2,p)+'%"></i></span><div class="trl-f">'+kTech(N(x.used_mb)+' / '+N(x.quota_mb)+' MB')+'<button type="button" class="b2 sm bd" data-trd="'+(+x.id)+'" data-n="'+esc(x.username)+'">'+ic('trash',14)+'<span>'+t('Delete')+'</span></button></div></article>'}
function trlDel(id,n){confirmDo(function(){api('DELETE','/api/trials/'+id).then(function(){toast(t('Done'));return trlLoad()}).catch(fail)},t('Delete the trial {n}? It is cut off at once.').replace('{n}',n||''))}
