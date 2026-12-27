// ==================================================================== the shell: menu, header, routes
// The menu (at the side or across the top), the header with the account menu, the band that says an update is ready, and
// which page an address opens.
(function(){
'use strict';
var V=V37;
function store(k,v){if(v===undefined)return lsGet(k);lsSet(k,v);return null}

// ---------------------------------------------------------------- the shell (3.41)
// One sidebar (or, if chosen, one menu across the top: never both), a 64px header in three parts
// (where you are · what needs you · language, day/night, account) and the page. The panel's name
// sits in the sidebar on a desktop and in the header on a phone; the version, the update and the
// logout live in the account menu only.
function groups(){var gs=[];V.SECS.forEach(function(s){var g=gs[gs.length-1];if(!g||g.l!=s[4])gs.push(g={l:s[4],s:[]});g.s.push(s)});return gs}
function href(f){return '#'+f[0]+(f[1]?'/'+f[1]:'')}
window.navSide=function(){
 return groups().map(function(g){
  return '<div class="ksn-g"><div class="ksn-gl">'+t(g.l)+'</div>'+g.s.map(function(s){var f=s[3][0];
   return '<a href="'+href(f)+'" data-p="'+f[0]+'" data-sec="'+s[0]+'" class="ksn-it" title="'+esc(t(s[1]))+'"><span class="ksn-ic">'+ic(s[2],18)+'</span><span class="ksn-l">'+t(s[1])+'</span></a>'}).join('')+'</div>'}).join('')};
function topNav(){return '<nav class="kst" id="kdtop" aria-label="'+esc(t('Top menu'))+'">'+groups().map(function(g){
  return '<span class="kst-g">'+t(g.l)+'</span>'+g.s.map(function(s){var f=s[3][0];return '<a href="'+href(f)+'" data-sec="'+s[0]+'" class="kst-it">'+ic(s[2],16)+'<span>'+t(s[1])+'</span></a>'}).join('')}).join('')+'</nav>'}
// drag a row sideways with the mouse (fingers scroll it by themselves); a drag is not a click
function dragRow(el){if(!el||el._kd)return;el._kd=1;var d=null,moved=false;
 el.addEventListener('pointerdown',function(e){if(e.pointerType!='mouse')return;d={x:e.clientX,l:el.scrollLeft};moved=false});
 el.addEventListener('pointermove',function(e){if(!d)return;var dx=e.clientX-d.x;if(Math.abs(dx)>5)moved=true;if(moved)el.scrollLeft=d.l-dx});
 var up=function(){d=null};el.addEventListener('pointerup',up);el.addEventListener('pointerleave',up);
 el.addEventListener('click',function(e){if(moved){e.preventDefault();e.stopPropagation();moved=false}},true)}
function look(){var top=store('kk_menu')=='top',mini=store('kk_mini')=='1';
 document.body.classList.toggle('ks-topm',top);document.body.classList.toggle('ks-mini',mini&&!top);
 $$('#kmenu [data-m]').forEach(function(b){b.setAttribute('aria-checked',(b.dataset.m=='top')==top)});
 var f=$('#kfold');if(f){f.setAttribute('aria-pressed',mini);f.title=t(mini?'Open the menu':'Fold the menu');f.setAttribute('aria-label',f.title)}}
window.kdMenu=function(m){store('kk_menu',m);look();markAll();if(window.kAcct)kAcct(0)};
window.kdMini=function(){store('kk_mini',store('kk_mini')=='1'?'0':'1');look()};
// the account menu: who is signed in, the version and its update, where the menu sits, logout
document.addEventListener('keydown',function(e){if(e.key=='Escape')kAcct(0)});
window.kAcct=function(on){var m=$('#kmenu'),b=$('#kacct');if(!m||!b)return;if(on===undefined)on=m.hidden;m.hidden=!on;b.setAttribute('aria-expanded',!!on);
 if(on){var f=m.querySelector('button');if(f)f.focus()}};
document.addEventListener('click',function(e){var m=$('#kmenu');if(m&&!m.hidden&&!e.target.closest('#kmenu,#kacct'))kAcct(0)});
function acctMenu(me){var it=function(href,icon,b,sub,id){return '<a role="menuitem" class="kam-it" href="'+href+'" onclick="kAcct(0)">'+ic(icon,17)+'<span><b>'+b+'</b>'+(sub?'<small'+(id?' id="'+id+'"':'')+'>'+sub+'</small>':'')+'</span></a>'};
 return '<div class="kam" id="kmenu" role="menu" hidden>'+
 '<div class="kam-who"><i>'+esc((me.user||'A').charAt(0).toUpperCase())+'</i><div><b class="ltr">'+esc(me.user||'')+'</b><small>'+t('Administrator')+'</small></div></div>'+
 it('#security/login','lock',t('Security and password'),t('Password, two-step login, sessions'))+
 '<div class="kam-sep kam-lang" role="none"><span>'+t('Language')+'</span><div class="segl" role="group"><button type="button" data-l="fa" class="'+(S.lang=='fa'?'on':'')+'">FA</button><button type="button" data-l="en" class="'+(S.lang=='en'?'on':'')+'">EN</button></div></div>'+
 '<div class="kam-sep kam-lay" role="group" aria-label="'+esc(t('Menu position'))+'"><span>'+t('Menu position')+'</span><div class="segl"><button type="button" role="menuitemradio" data-m="side" onclick="kdMenu(\'side\')">'+t('Side menu')+'</button><button type="button" role="menuitemradio" data-m="top" onclick="kdMenu(\'top\')">'+t('Top menu')+'</button></div></div>'+
 it('#settings/upd','refresh',kTech('v'+(me.version||''))+' <span id="updt"></span>',t('Update & version'))+
 '<button type="button" role="menuitem" class="kam-it kam-out" id="lo">'+ic('logout',17)+'<span>'+t('Logout')+'</span></button></div>'}
window.shell=function(){var me=S.me||{},nm=me.panel_name||'Kanki Panel',L=nm.charAt(0);
 $('#app').innerHTML='<a class="kskip" href="#pg">'+t('Skip to content')+'</a>'+
 '<aside class="kss" id="side" aria-label="'+esc(t('Main menu'))+'"><div class="kss-brand"><div class="'+logoCls()+'">'+logoInner(L)+'</div><div class="kss-bt"><b>'+esc(nm)+'</b><small>'+t('VPN management')+'</small></div></div>'+
  '<nav class="kss-nav">'+navSide()+'</nav>'+
  '<button type="button" class="kss-fold" id="kfold" onclick="kdMini()">'+ic('chev',16)+'<span>'+t('Fold the menu')+'</span></button></aside>'+
 '<header class="ksh-top top" id="khead"><div class="ksh-brand"><div class="'+logoCls()+'" id="mlogo">'+logoInner(L)+'</div><b>'+esc(nm)+'</b></div>'+
  '<nav class="ksh-id" aria-label="'+esc(t('You are here'))+'"><ol><li id="tbsec"></li><li id="tbt" aria-current="page"></li></ol></nav>'+
  '<div class="ksh-ctl"><div class="segl ksh-lang" role="group" aria-label="'+esc(t('Language'))+'"><button type="button" data-l="fa" class="'+(S.lang=='fa'?'on':'')+'">FA</button><button type="button" data-l="en" class="'+(S.lang=='en'?'on':'')+'">EN</button></div>'+
  '<button type="button" class="kib" id="thm" aria-label="theme">'+ic('moon',18)+'</button>'+
  '<div class="kacc"><button type="button" class="kacct" id="kacct" aria-haspopup="menu" aria-expanded="false" aria-controls="kmenu" onclick="kAcct()"><i>'+esc((me.user||'A').charAt(0).toUpperCase())+'</i><span class="ltr">'+esc(me.user||'')+'</span><span class="dot" id="updot"></span></button>'+acctMenu(me)+'</div></div></header>'+
 topNav()+navBar()+'<div class="updb" id="updb" role="status" hidden></div><main id="pg" tabindex="-1"></main>';
 $$('[data-l]').forEach(function(b){b.onclick=function(){var to=b.dataset.l;saveLeave(function(){setLang(to);shell();route()})}});
 $('#thm').onclick=function(){setTheme(S.theme=='light'?'dark':'light')};
 $('#lo').onclick=function(){logout()};
 // page headers get the page icon, whenever the page (only #pg) draws
 new MutationObserver(decoratePh).observe($('#pg'),{childList:true,subtree:true});
 updCheck();clearInterval(window._updT);window._updT=setInterval(function(){if(document.visibilityState=='visible'&&S.me)updCheck()},1800000);
 document.body.classList.add('ks');V.watchPg();V.drawLooks();dragRow($('#kdtop'));look()};
// (4.0) nothing updates by itself: the band under the header says what is new, and its button updates everything
window.updMsg=function(r){return r.available?t('Version {v} is ready').replace('{v}',r.latest):(r.servers||[]).length?t('{n} servers are on an older version').replace('{n}',N(r.servers.length)):''};
window.updCheck=function(now){return api('GET','/api/update/check'+(now?'':'?cached=1')).then(function(r){var b=$('#updb'),m=updMsg(r),u=$('#updt'),d1=$('#updot');S.upd=r;
 if(d1)d1.className=m?'dot y':'dot hide';if(u)u.innerHTML=kBadge(m?t('Update ready'):r.error?t('Could not ask GitHub'):t('Up to date'),m?'y':r.error?'':'g');
 if(b){b.hidden=!m;b.innerHTML=m?'<span><b>'+esc(m)+'</b>'+((r.servers||[]).length?'<small dir="auto">'+esc(r.servers.join('، '))+'</small>':'')+'</span><button type="button" class="btn sm" onclick="updateAll()">'+t('Update all')+'</button>':''}
 return r})};
// the bar of a section: the tab of the open page
function markTabs(){$$('#sectabs a').forEach(function(a){var on=a.getAttribute('href').split('/')[0]=='#'+S.page;a.classList.toggle('on',on);a.setAttribute('aria-selected',on);if(on)a.setAttribute('aria-current','page');else a.removeAttribute('aria-current')})}
function markAll(){var sk=V.secOf(S.page)[0];
 $$('#kdtop a[data-sec]').forEach(function(a){var on=a.dataset.sec==sk;a.classList.toggle('on',on);if(on)a.setAttribute('aria-current','page');else a.removeAttribute('aria-current')});
 var on=$('#kdtop a.on');if(on&&document.body.classList.contains('ks-topm')){var r=$('#kdtop'),rr=r.getBoundingClientRect(),ar=on.getBoundingClientRect();if(ar.left<rr.left||ar.right>rr.right)r.scrollLeft+=(ar.left+ar.width/2)-(rr.left+rr.width/2)}}
// the open section lit in every menu, the core bar on top of a core's page
window.navMark=function(p){var sk=V.secOf(p)[0];
 $$('#side a[data-sec],#mbar a[data-sec]').forEach(function(a){var on=a.dataset.sec==sk;a.classList.toggle('on',on);if(on)a.setAttribute('aria-current','page');else a.removeAttribute('aria-current')});
 V.drawSecTabs(p);markTabs();markAll();if(window.mbarShow)setTimeout(mbarShow,30)};

// ---------------------------------------------------------------- pages
window.route=function(){var hs=location.hash||'';S.navAt=Date.now();
 // old addresses: one name and one place for each thing
 if(hs=='#xray'){location.replace('#xray/status');return}
 // (3.71) the Anti-DPI page is gone: its inbound methods are the Xray inbound presets, its transports the Tunnels
 if(hs.slice(1).split('/')[0]=='antidpi'){location.replace('#xray/inbounds');return}
 if(hs.slice(1).split('/')[0]=='servers'){location.replace('#nodes');return}
 // (4.1) the logs are on the dashboard, the bots in Settings, the plans in the sales bot
 var moved={emergency:'#dash/logs',audit:'#dash/logs',logs:'#dash/logs',bot:'#bots',plans:'#bots'}[hs.slice(1).split('/')[0]];if(moved){location.replace(moved);return}
 if(hs.slice(1).split('/')[0]=='ports'){location.replace('#firewall');return}
 Object.keys(KAcc.open).forEach(function(k){KAcc.open[k]=''});
 var h=(hs||'#dash').slice(1).split('/'),p=h[0];S.sub=h[1]||'';if(!PAGES.some(function(x){return x[0]==p})){p='dash';S.sub=''}S.page=p;
 var sec=V.secOf(p),tb=$('#tbt');if(tb){var lbl=(sec[3].filter(function(x){return x[0]==p})[0]||[])[2]||pgOf(p)[1];
  $('#tbsec').textContent=sec[3].length>1?t(sec[1]):'';tb.textContent=sec[3].length>1?t(lbl):t(sec[1]);
  document.title=t(sec[3].length>1?lbl:sec[1])+' · '+((S.me&&S.me.panel_name)||'Kanki Panel')}
 S.at=location.hash;saveOff();navMark(p,S.sub);clearPageTimers();window.scrollTo(0,0);
 (({dash:pDash,users:pUsers,nodes:pNodes,tunnels:pTunnels,traffic:pTraffic,bots:pBots,backup:pBackup})[p]||window['p_'+p])();
 V.watchPg();V.drawSecTabs(S.page);
};

look();
})();



